//! What Chromium calls: each handler turns its news into events for the windows.
use super::*;
use crate::{
    app::{Action, LinkPlace, post_for},
    blocker::{self, Verdict},
    extensions,
    webtools::PageMenu,
};
use std::os::raw::c_int;

// Profiles. All of this runs on the main thread of Chromium.
thread_local! {
    /// The profiles that are open, and how many pages use each.
    static CONTEXTS: RefCell<HashMap<Profile, (RequestContext, usize)>> = RefCell::default();
    /// Keeps `Tools` listening to each page.
    static WATCHES: RefCell<Vec<(i32, Registration)>> = const { RefCell::new(vec![]) };
}
pub(super) fn context(p: &Profile) -> Option<RequestContext> {
    if *p == Profile::Shared {
        return request_context_get_global_context();
    }
    CONTEXTS.with_borrow(|v| v.get(p).map(|c| c.0.clone()))
}
fn use_context(p: &Profile) -> Option<RequestContext> {
    if *p == Profile::Shared {
        return request_context_get_global_context();
    }
    if context(p).is_none() {
        let mut settings = RequestContextSettings { persist_session_cookies: 1, ..Default::default() };
        if let Profile::Named(name) = p {
            let folder = store::profile_dir().join("engine").join(format!("space-{name}"));
            settings.cache_path = text(&folder.to_string_lossy());
        }
        let c = request_context_create_context(Some(&settings), Some(&mut Ready::new()))?;
        CONTEXTS.with_borrow_mut(|v| v.insert(p.clone(), (c, 0)));
    }
    CONTEXTS.with_borrow_mut(|v| {
        let c = v.get_mut(p)?;
        c.1 += 1;
        Some(c.0.clone())
    })
}
/// The last page of a private profile takes everything away with it.
fn leave_context(p: &Profile) {
    let unused = CONTEXTS.with_borrow_mut(|v| {
        let c = v.get_mut(p)?;
        c.1 = c.1.saturating_sub(1);
        if c.1 == 0 { v.remove(p) } else { None }
    });
    drop(unused);
}
pub(super) fn set_preference(c: &RequestContext, name: &str, v: &Value) {
    let v = parse_json(Some(&text(&v.to_string())), Default::default());
    if let Some(mut v) = v {
        if c.can_set_preference(Some(&text(name))) != 0 {
            c.set_preference(Some(&text(name)), Some(&mut v), None);
        }
    }
}
fn read_preference(c: &RequestContext, name: &str) -> Value {
    let v = c.preference(Some(&text(name)));
    let json = v.map(|mut v| taken(write_json(Some(&mut v), Default::default())));
    json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}
/// Runs once for each profile, before its pages.
fn set_up(c: &RequestContext) {
    let (http, lys) = (text("https"), text(serve::SCHEME));
    c.register_scheme_handler_factory(Some(&lys), None, Some(&mut serve::Pages::new()));
    for host in serve::HOSTS {
        c.register_scheme_handler_factory(Some(&http), Some(&text(host)), Some(&mut serve::Files::new()));
    }
    for (name, v) in [
        // Lys has its own passwords, translation and suggestions.
        ("credentials_enable_service", false.into()),
        ("credentials_enable_autosignin", false.into()),
        ("translate.enabled", false.into()),
        ("search.suggest_enabled", false.into()),
        ("alternate_error_pages.enabled", false.into()),
        ("signin.allowed", false.into()),
        ("browser.enable_spellchecking", true.into()),
        ("download.prompt_for_download", false.into()),
        ("download_bubble.partial_view_enabled", false.into()),
        ("extensions.ui.developer_mode", Value::from(true)),
    ] {
        set_preference(c, name, &v);
    }
    follow_wishes(c);
    c.set_chrome_color_scheme(variant(DARK.load(Ordering::Relaxed)), 0);
}
fn follow_wishes(c: &RequestContext) {
    let w = WISHES.with_borrow(Clone::clone);
    set_preference(c, "intl.accept_languages", &w.languages.into());
    set_preference(c, "spellcheck.dictionaries", &json!(w.spelling));
    set_preference(c, "profile.cookie_controls_mode", &(w.own_cookies as i32).into());
}
pub(super) fn apply_wishes() {
    let all: Vec<_> = CONTEXTS.with_borrow(|v| v.values().map(|c| c.0.clone()).collect());
    request_context_get_global_context().iter().chain(&all).for_each(follow_wishes);
}
fn variant(dark: bool) -> ColorVariant {
    if dark { ColorVariant::DARK } else { ColorVariant::LIGHT }
}
pub(super) fn set_theme(p: &Profile, dark: bool) {
    if let Some(c) = context(p) {
        c.set_chrome_color_scheme(variant(dark), 0);
    }
}
wrap_request_context_handler! {
    struct Ready;

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, request_context: Option<&mut RequestContext>) {
            request_context.into_iter().for_each(|c| set_up(c));
        }
    }
}

// Permissions and cookies
pub(super) fn read_permissions(p: &Profile, id: u64) {
    let mut v = vec![];
    for (kind, x) in PERMISSIONS.iter().enumerate() {
        let Some(c) = context(p) else { break };
        let all = read_preference(&c, &format!("profile.content_settings.exceptions.{}", x.3));
        for (pattern, entry) in all.as_object().into_iter().flatten() {
            let allowed = match entry["setting"].as_i64() {
                Some(1) => true,
                Some(2) => false,
                _ => continue,
            };
            // The site, then the page that shows it: `https://example.com:443,*`.
            let site = pattern.split(',').next().unwrap_or_default();
            let origin = site.trim_end_matches('/').to_string();
            let origin = origin.strip_suffix(":443").map(String::from).unwrap_or(origin);
            if origin.contains("://") {
                v.push(SavedPermission { origin, kind, allowed });
            }
        }
    }
    post(Event::PermissionsRead(id, v));
}
pub(super) fn set_permission(p: &Profile, origin: &str, kind: Permission, allow: Option<bool>) {
    let (Some(c), Some(kind)) = (context(p), PERMISSIONS.get(kind)) else { return };
    let (url, value) = (
        text(origin),
        match allow {
            Some(true) => ContentSettingValues::ALLOW,
            Some(false) => ContentSettingValues::BLOCK,
            None => ContentSettingValues::DEFAULT,
        },
    );
    c.set_content_setting(Some(&url), Some(&url), kind.0, value);
}
/// Takes back the choices that were only for the page that is left.
fn forget_borrowed(tab: &Tab, now: &str) {
    let gone: Vec<_> = {
        let mut s = tab.lock();
        let (stay, gone) =
            std::mem::take(&mut s.borrowed).into_iter().partition(|b| store::origin(now) == store::origin(&b.0));
        s.borrowed = stay;
        gone
    };
    for (origin, kinds) in gone {
        kinds.into_iter().for_each(|k| set_permission(&tab.profile, &origin, k, None));
    }
}
/// Says how many there were once Chromium lets go of it, since it never calls when there are none.
struct Counted {
    id: u64,
    number: AtomicU64,
}
impl Drop for Counted {
    fn drop(&mut self) {
        post(Event::CookiesCounted(self.id, self.number.load(Ordering::Relaxed) as usize));
    }
}
wrap_cookie_visitor! {
    struct Count {
        all: Arc<Counted>,
    }

    impl CookieVisitor {
        fn visit(
            &self,
            _cookie: Option<&Cookie>,
            _count: c_int,
            total: c_int,
            _delete_cookie: Option<&mut c_int>,
        ) -> c_int {
            self.all.number.store(total as u64, Ordering::Relaxed);
            0
        }
    }
}
pub(super) fn count_cookies(p: &Profile, id: u64, url: &str) {
    let mut count = Count::new(Arc::new(Counted { id, number: AtomicU64::new(0) }));
    if let Some(m) = context(p).and_then(|c| c.cookie_manager(None)) {
        m.visit_url_cookies(Some(&text(url)), 1, Some(&mut count));
    }
}
pub(super) fn delete_cookies(p: &Profile, url: &str) {
    if let Some(m) = context(p).and_then(|c| c.cookie_manager(None)) {
        m.delete_cookies(Some(&text(url)), None, None);
    }
}

// Pages
pub(super) fn show(b: &Browser, on: bool) {
    if let Some(h) = b.host() {
        // A page that slept starts again.
        if on {
            devtools(b, "Page.setWebLifecycleState", &json!({ "state": "active" }), |_| ());
        }
        x11::tell_shown(h.window_handle() as u32, on);
    }
}
pub(super) fn darken(b: &Browser, on: bool) {
    devtools(b, "Emulation.setAutoDarkModeOverride", &json!({ "enabled": on }), |_| ());
}
/// The part of `inject.js` for the Chrome Web Store needs services that CEF adds just after this script. So it starts
/// with the first piece of the page, before any script of the store.
const STORE_PART: &str = "/* The button of the Chrome Web Store";
const STORE_CHECK: &str = "if(!host||!store||self!==top)return;";
fn wait_for_store(script: &str) -> String {
    const WAIT: &str = "if(host&&store===undefined&&self===top)new MutationObserver((_,o)=>{\
        if(window.chrome.webstorePrivate){o.disconnect();start()}}).observe(document,{childList:true,subtree:true});";
    let (before, part) = script.split_at(script.find(STORE_PART).unwrap_or(script.len()));
    let part = part.replacen("(()=>{", "(function start(){", 1);
    before.to_owned() + &part.replacen(STORE_CHECK, &format!("{WAIT}{STORE_CHECK}"), 1)
}
/// Chromium adds the functions of extensions to a page just after this script, and before those of the page.
fn wait_for_extension(script: &str) -> String {
    format!(
        "(()=>{{const start=()=>{{{script}\n}};if(location.protocol!=='chrome-extension:'||window.chrome?.tabs)return start();\
         new MutationObserver((_,o)=>{{if(window.chrome?.tabs){{o.disconnect();start()}}}})\
         .observe(document,{{childList:true,subtree:true}})}})()"
    )
}
/// What the pages of this tab run before anything else.
fn first_script(tab: &Tab) -> String {
    match &tab.lock().kind {
        Kind::Site => {
            const FACTS: &str = concat!(include_str!("../../../pages/inject.js"), "\n", include_str!("inject.js"));
            let note = WISHES.with_borrow(|w| w.video_note.clone());
            format!("{}\n{}({note});", wait_for_store(FACTS), include_str!("videos.js").trim_end())
        }
        Kind::Panel(_, script) => wait_for_extension(script),
        _ => String::new(),
    }
}
fn extra(tab: &Tab) -> Option<DictionaryValue> {
    let v = dictionary_value_create()?;
    v.set_string(Some(&text(render::SCRIPT)), Some(&text(&first_script(tab))));
    Some(v)
}
pub(super) fn create(tab: &Arc<Tab>, url: &str, (width, height): (i32, i32)) {
    let info = window_info(tab.host, width, height);
    let mut client = LysClient::new(tab.clone());
    // Lys shows the size of the page in its own bar.
    let settings = BrowserSettings { chrome_zoom_bubble: cef::State::DISABLED, ..Default::default() };
    let mut context = use_context(&tab.profile);
    let ok = browser_host_create_browser(
        Some(&info),
        Some(&mut client),
        Some(&text(url)),
        Some(&settings),
        extra(tab).as_mut(),
        context.as_mut(),
    );
    if ok == 0 {
        post(Event::PageCrashed(tab.id));
    }
}
fn window_info(host: Handle, width: i32, height: i32) -> WindowInfo {
    WindowInfo {
        parent_window: host.0 as _,
        bounds: cef::Rect { x: 0, y: 0, width: width.max(1), height: height.max(1) },
        runtime_style: RuntimeStyle::CHROME,
        ..Default::default()
    }
}

wrap_app! {
    pub(super) struct Lys {
        arguments: Vec<String>,
    }

    impl App {
        fn on_before_command_line_processing(&self, _process: Option<&CefString>, line: Option<&mut CommandLine>) {
            let Some(line) = line else { return };
            // Child windows only exist on X11. Wayland desktops run it through XWayland.
            line.append_switch_with_value(Some(&text("ozone-platform")), Some(&text("x11")));
            line.append_switch(Some(&text("hide-crash-restore-bubble")));
            line.append_switch(Some(&text("no-default-browser-check")));
            // The voices of the system.
            line.append_switch(Some(&text("enable-speech-dispatcher")));
            for a in &self.arguments {
                match a.trim_start_matches("--").split_once('=') {
                    Some((name, v)) => line.append_switch_with_value(Some(&text(name)), Some(&text(v))),
                    None => line.append_switch(Some(&text(a.trim_start_matches("--")))),
                }
            }
        }
        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            const STANDARD: i32 = 1;
            const SECURE: i32 = 8;
            const CORS: i32 = 16;
            const FETCH: i32 = 64;
            if let Some(r) = registrar {
                r.add_custom_scheme(Some(&text(serve::SCHEME)), STANDARD | SECURE | CORS | FETCH);
            }
        }
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(Started::new())
        }
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(render::Renderer::new())
        }
    }
}
/// Protected videos need a module that only Google hands out. The engine knows how to install and update it,
/// but does not do it by itself.
const WIDEVINE: &str = "oimompecagnajdejgnnjijobebaeigek";
fn has_widevine(u: &ComponentUpdater) -> bool {
    let version = u.component_by_id(Some(&text(WIDEVINE))).map(|c| CefString::from(&c.version()).to_string());
    version.is_some_and(|v| !v.is_empty() && v != "0.0.0.0")
}
fn fetch_widevine(tries: u32) {
    let Some(u) = component_updater_get() else { return };
    // Asked in the background, the server may answer that there is nothing new, even for the first time.
    let priority =
        if has_widevine(&u) { ComponentUpdatePriority::BACKGROUND } else { ComponentUpdatePriority::FOREGROUND };
    u.update(Some(&text(WIDEVINE)), priority, Some(&mut Fetched::new(tries)));
}
wrap_component_update_callback! {
    struct Fetched {
        tries: u32,
    }

    impl ComponentUpdateCallback {
        fn on_complete(&self, _component_id: Option<&CefString>, _error: ComponentUpdateError) {
            let tries = self.tries;
            if tries > 1 && !component_updater_get().is_some_and(|u| has_widevine(&u)) {
                on_chromium_in(20_000, move || fetch_widevine(tries - 1));
            }
        }
    }
}
wrap_browser_process_handler! {
    struct Started;

    impl BrowserProcessHandler {
        /// For the windows that Chromium makes by itself, as when an extension opens a page.
        fn default_client(&self) -> Option<Client> {
            Some(Stray::new())
        }
        fn on_context_initialized(&self) {
            request_context_get_global_context().iter().for_each(set_up);
            // The engine needs a moment to know its components.
            on_chromium_in(5000, || fetch_widevine(5));
        }
        fn on_already_running_app_relaunch(
            &self,
            command_line: Option<&mut CommandLine>,
            _current_directory: Option<&CefString>,
        ) -> c_int {
            let mut list = CefStringList::new();
            if let Some(c) = command_line {
                c.argv(Some(&mut list));
            }
            // The first one is the program.
            window::opened_again(list.into_iter().skip(1).collect());
            1
        }
    }
}

wrap_client! {
    struct Plain;

    impl Client {}
}
// A window of Chromium itself. Its address goes to a tab of Lys, and the window closes before anyone sees it.
wrap_client! {
    struct Stray;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(StrayLife::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(StrayRequests::new())
        }
    }
}
wrap_life_span_handler! {
    struct StrayLife;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(h) = browser.and_then(|b| b.host()) {
                x11::tell_shown(h.window_handle() as u32, false);
            }
        }
    }
}
wrap_request_handler! {
    struct StrayRequests;

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: c_int,
            _is_redirect: c_int,
        ) -> c_int {
            let url = request.map(|r| taken(r.url())).unwrap_or_default();
            if store::is_web(&url) || url.starts_with("chrome-extension://") {
                post(Event::PageWanted(url));
            } else if url.starts_with("chrome://newtab") {
                post(Event::Action(Action::NewTab));
            }
            if let Some(b) = browser.cloned() {
                on_chromium(move || b.host().into_iter().for_each(|h| h.close_browser(1)));
            }
            1
        }
    }
}
wrap_client! {
    pub(super) struct LysClient {
        tab: Arc<Tab>,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Display::new(self.tab.clone()))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.tab.clone()))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Load::new(self.tab.clone()))
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.tab.clone()))
        }
        fn command_handler(&self) -> Option<CommandHandler> {
            Some(Commands::new())
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(Menus::new(self.tab.clone()))
        }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(Keyboard::new(self.tab.id))
        }
        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(Focus::new(self.tab.clone()))
        }
        fn find_handler(&self) -> Option<FindHandler> {
            Some(Finds::new(self.tab.clone()))
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Permissions::new(self.tab.clone()))
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(Downloads::new(self.tab.clone()))
        }
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(Dialogs::new(self.tab.clone()))
        }
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> c_int {
            let list = message.and_then(|m| m.argument_list());
            if let (Some(f), Some(v)) = (frame, list) {
                heard(&self.tab, f, &taken(v.string(0)));
            }
            1
        }
    }
}
/// A message of a page, whose first letter tells a text from JSON.
fn heard(tab: &Arc<Tab>, frame: &Frame, message: &str) {
    let (id, kind) = (tab.id, tab.lock().kind.clone());
    let (m, source) = (message.get(1..).unwrap_or_default(), shown_address(&taken(frame.url())));
    if message.starts_with('p') {
        let mut state = tab.lock();
        if frame.is_main() != 0 {
            state.processes.clear();
        }
        return state.processes.extend(m.parse::<u32>().ok());
    }
    let plain = message.starts_with('s');
    match kind {
        Kind::Worker(f) => {
            let v = if plain { m.into() } else { serde_json::from_str(m).unwrap_or_default() };
            return f(tab, v);
        }
        Kind::Internal => return post(Event::PageMessage(id, m.into())),
        Kind::Panel(home, _) if source.starts_with(&home) => return post(Event::PanelMessage(id, m.into())),
        Kind::Panel(..) | Kind::Tool(_) => return,
        Kind::Site => {}
    }
    if !plain {
        return;
    }
    if m.starts_with("nav-names") {
        if let Some(css) = hide_names(&source, m) {
            hear_in(frame, &css, false);
        }
        return;
    }
    if frame.is_main() == 0 {
        return media_changed(id, number_of(tab, frame), m);
    }
    let in_store = extensions::is_store(&source);
    match m {
        "nav-extension" if in_store => post(Event::ExtensionWanted(id)),
        m if m.starts_with("nav-extension-remove") && in_store => post(Event::ExtensionUnwanted(id, m[20..].into())),
        "nav-themes1" | "nav-themes0" if in_store => post(Event::ThemesShown(id, m.ends_with('1'))),
        "nav-input" => post(Event::InputStarted(id)),
        "nav-notify" => post(Event::Notified(id)),
        m if m.starts_with("nav-glance") || m.starts_with("nav-beside") => {
            let place = if m.starts_with("nav-glance") { LinkPlace::Glance } else { LinkPlace::Split };
            // A script can send this too, but it cannot hold the Alt key.
            if m.len() < 8000 && x11::is_alt_held() {
                post(Event::LinkOpened(id, m[10..].into(), place));
            }
        }
        m if m.starts_with("nav-player") && m.len() < 4000 => {
            post(Event::PlayerChanged(id, serde_json::from_str(&m[10..]).ok()));
        }
        "nav-sound1" | "nav-sound0" => post(Event::AudioChanged(id, m.ends_with('1'))),
        "nav-zoom" => read_zoom(tab),
        "nav-login" => post(Event::LoginFocused(id)),
        "nav-signed" => post(Event::SignedIn(id)),
        m if m.starts_with("nav-sent") && m.len() < 4000 => {
            if let Ok((user, password)) = serde_json::from_str(&m[8..]) {
                post(Event::LoginSent(id, user, password));
            }
        }
        m if m.starts_with("nav-reader") && m.len() < 1000 => post(Event::ReaderChanged(id, m[10..].into())),
        m if m.starts_with("nav-translate") && m.len() < 300_000 => {
            if let Ok(v) = serde_json::from_str(&m[13..]) {
                post(Event::TextsToTranslate(id, v));
            }
        }
        m if m.starts_with("nav-hide") && m.len() < 2000 => {
            post(Event::ElementPicked(id, serde_json::from_str(&m[8..]).ok()));
        }
        m if m.starts_with("nav-area") && m.len() < 200 => {
            if let Ok(area) = serde_json::from_str(&m[8..]) {
                post(Event::AreaChosen(id, area));
            }
        }
        // Only the pages written by Lys have this address.
        "nav-again" if source == BLANK => post(Event::LoadAgain(id)),
        "nav-http" | "nav-back" if source == BLANK => post(Event::InsecureAnswer(id, m == "nav-http")),
        m => media_changed(id, 0, m),
    }
}
/// `nav-media` is followed by the sum of what the page uses.
fn media_changed(id: u64, frame: u32, message: &str) {
    if let Some(uses) = message.strip_prefix("nav-media").and_then(|x| x.parse().ok()) {
        post(Event::MediaChanged(id, frame, uses));
    }
}
/// The main frame is zero.
fn number_of(tab: &Tab, frame: &Frame) -> u32 {
    let (name, mut s) = (taken(frame.identifier()), tab.lock());
    let at = s.frames.iter().position(|f| *f == name).unwrap_or_else(|| {
        s.frames.push(name);
        s.frames.len() - 1
    });
    at as u32 + 1
}
/// The size of a page can change by itself, with the wheel of the mouse.
fn read_zoom(tab: &Tab) {
    let host = tab.lock().browser.as_ref().and_then(|b| b.host());
    let Some(v) = host.map(|h| 1.2f64.powf(h.zoom_level())) else { return };
    let before = std::mem::replace(&mut tab.lock().zoom, v);
    if (before - v).abs() > 0.004 {
        post(Event::ZoomChanged(tab.id, v));
    }
}
const BLANK: &str = "about:blank";
/// The pages that Lys writes have no address of their own.
fn shown_address(url: &str) -> String {
    if serve::is_ours(url) { BLANK.into() } else { url.into() }
}

/// Whether a command of Chromium has its place in Lys. Many of them open the windows, the pages or the
/// services of Chromium itself. The numbers come from `cef_command_ids.h`.
fn is_allowed(command: i32) -> bool {
    match command {
        // Move, reload, save or print the page.
        33000..=33009 | 35003 | 35004 => true,
        // Edit, zoom, tools for developers.
        36000..=36999 | 38001..=38003 | 40004 | 40005 | 40023 | 40237 => true,
        // Spelling, then what pages and extensions add to the menu.
        41000..=41110 | 47000..=49999 => true,
        33010..=46999 => false,
        // Links in other windows, profiles and lists.
        50101 | 50102 | 50108 | 50109 | 50111..=50113 => false,
        // Services of Google, and reading mode.
        50124 | 50127 | 50128 | 50134 | 50135 | 50161 | 50169 | 50174..=50176 | 50178 | 50179 | 50181 => false,
        50191..=50195 | 50232..=50240 | 54034 => false,
        50164 | 50168 | 50183 | 51034..=51046 | 52300..=52309 | 52410..=52414 | 52990..=53003 => false,
        57309 | 57313..=57316 | 57329 | 57337 => false,
        _ => true,
    }
}
/// The names that the menus of Lys know, which are those of WebView2.
fn name_of(command: i32) -> &'static str {
    match command {
        33000 => "back",
        33001 => "forward",
        33002 | 50180 => "reload",
        35003 => "print",
        35004 => "saveAs",
        41000..=41005 => "spellcheck",
        50100 => "openLinkInNewTab",
        50103 => "saveLinkAs",
        50104 => "copyLinkLocation",
        50120 | 50130 => "saveImageAs",
        50121 | 50132 => "copyImageLocation",
        50122 | 50133 => "copyImage",
        50123 | 50136 => "openImageInNewTab",
        50131 => "saveMediaAs",
        50137 => "pictureInPicture",
        36001 | 50150 => "copy",
        36000 | 50151 => "cut",
        36003 | 50152 => "paste",
        50154 => "undo",
        50155 => "redo",
        50156 => "selectAll",
        50157 => "pasteAndMatchStyle",
        50158 | 50159 => "copyLinkToHighlight",
        50162 => "inspectElement",
        50220 => "emoji",
        _ => "",
    }
}
fn read_lines(model: &MenuModel) -> Vec<webtools::MenuLine> {
    let mut v = vec![];
    for i in 0..model.count() {
        let (command, kind) = (model.command_id_at(i), model.type_at(i));
        let separator = kind == MenuItemType::SEPARATOR;
        let useful = is_allowed(command) && model.is_enabled_at(i) != 0 && model.is_visible_at(i) != 0;
        if !separator && !useful {
            continue;
        }
        let inside = model.sub_menu_at(i).map(|m| read_lines(&m)).unwrap_or_default();
        if kind == MenuItemType::SUBMENU && inside.iter().all(|x| x.separator) {
            continue;
        }
        v.push(webtools::MenuLine {
            // The corrections have an entry of their own in Lys.
            name: name_of(command).into(),
            label: webtools::plain_label(&taken(model.label_at(i))),
            keys: keys_at(model, i),
            command,
            checked: model.is_checked_at(i) != 0,
            separator,
            inside,
        });
    }
    v.retain(|x| x.name != "spellcheck");
    v
}
fn keys_at(model: &MenuModel, i: usize) -> String {
    let (mut key, mut shift, mut ctrl, mut alt) = (0, 0, 0, 0);
    if model.accelerator_at(i, Some(&mut key), Some(&mut shift), Some(&mut ctrl), Some(&mut alt)) == 0 {
        return String::new();
    }
    crate::shortcuts::write(ctrl != 0, alt != 0, shift != 0, key as u32).unwrap_or_default()
}
wrap_command_handler! {
    struct Commands;

    impl CommandHandler {
        fn on_chrome_command(
            &self,
            _browser: Option<&mut Browser>,
            command_id: c_int,
            _disposition: WindowOpenDisposition,
        ) -> c_int {
            !is_allowed(command_id) as _
        }
    }
}
wrap_context_menu_handler! {
    struct Menus {
        tab: Arc<Tab>,
    }

    impl ContextMenuHandler {
        fn run_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> c_int {
            let (Some(p), Some(m), Some(callback)) = (params, model, callback) else { return 0 };
            let word = taken(p.misspelled_word());
            if !word.is_empty() {
                let mut list = CefStringList::new();
                p.dictionary_suggestions(Some(&mut list));
                *PROPOSED.lock().unwrap() = (word.clone(), list.into_iter().collect());
            }
            let scale = x11::scale();
            let selection = taken(p.selection_text());
            let menu = PageMenu {
                lines: read_lines(m),
                link: taken(p.link_url()),
                link_text: String::new(),
                source: taken(p.source_url()),
                is_misspelled: !word.is_empty(),
                selection: if word.is_empty() { selection } else { word },
                is_editable: p.is_editable() != 0,
                is_video: p.media_type() == ContextMenuMediaType::VIDEO,
                at: ((p.xcoord() as f32 * scale) as i32, (p.ycoord() as f32 * scale) as i32),
                callback: Some(callback.clone()),
            };
            let id = self.tab.id;
            // Chromium does not tell the text of the link.
            let (true, Some(b)) = (menu.link.starts_with("http"), browser) else {
                post(Event::PageMenu(id, menu));
                return 1;
            };
            let js = format!(
                "[...document.querySelectorAll('a:hover')].filter(a=>a.href==={}).pop()?.innerText.slice(0,300)??''",
                json!(menu.link)
            );
            let menu = RefCell::new(Some(menu));
            evaluate(b, &js, move |v| {
                if let Some(mut m) = menu.take() {
                    m.link_text = v.and_then(|v| Some(v.as_str()?.to_string())).unwrap_or_default();
                    post(Event::PageMenu(id, m));
                }
            });
            1
        }
    }
}
wrap_display_handler! {
    struct Display {
        tab: Arc<Tab>,
    }

    impl DisplayHandler {
        fn on_address_change(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                let url = shown_address(&string(url));
                self.tab.lock().address.clone_from(&url);
                post(Event::UrlChanged(self.tab.id, url));
            }
        }
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            // The first news of a page, long before the end of its loading.
            browser.into_iter().for_each(|b| ask_backdrop(b));
            let title = string(title);
            // Without a title, Chromium gives the address.
            let title = if serve::is_ours(&title) || title.starts_with("lys/") { String::new() } else { title };
            post(Event::TitleChanged(self.tab.id, title));
        }
        fn on_favicon_urlchange(&self, browser: Option<&mut Browser>, icon_urls: Option<&mut CefStringList>) {
            let first = icon_urls.and_then(|v| std::mem::take(v).into_iter().next());
            let page = self.tab.lock().address.clone();
            if let (Some(url), Some(host)) = (first, browser.and_then(|b| b.host())) {
                host.download_image(Some(&text(&url)), 1, 64, 0, Some(&mut Icon::new(self.tab.id, page)));
            }
        }
        fn on_fullscreen_mode_change(&self, _browser: Option<&mut Browser>, fullscreen: c_int) {
            post(Event::PageFullScreen(self.tab.id, fullscreen != 0));
        }
    }
}
wrap_download_image_callback! {
    struct Icon {
        tab: u64,
        page: String,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _image_url: Option<&CefString>,
            _http_status_code: c_int,
            image: Option<&mut Image>,
        ) {
            let Some(png) = image.and_then(|i| i.as_png(2.0, 1, Some(&mut 0), Some(&mut 0))) else { return };
            let mut data = vec![0; png.size()];
            png.data(Some(&mut data), 0);
            post(Event::IconReceived(self.tab, self.page.clone(), data));
        }
    }
}

/// Why a page did not open, as written in the names of its texts.
fn failure(error: i32) -> Option<&'static str> {
    Some(match error {
        // Given up, or replaced by another page.
        -3 | -103 => return None,
        -106 | -21 => "offline",
        -105 | -137 => "unknown",
        -118 | -7 => "slow",
        -102 | -101 | -109 | -100 | -104 => "refused",
        // The page of the engine explains the others better, such as a refused certificate.
        _ => "",
    })
}
wrap_load_handler! {
    struct Load {
        tab: Arc<Tab>,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: c_int,
            can_go_back: c_int,
            can_go_forward: c_int,
        ) {
            let after = {
                let mut s = self.tab.lock();
                (s.back, s.forward) = (can_go_back != 0, can_go_forward != 0);
                if is_loading == 0 {
                    s.ready = true;
                    std::mem::take(&mut s.after_load)
                } else {
                    vec![]
                }
            };
            let Some(b) = browser.filter(|_| is_loading == 0) else { return };
            ask_backdrop(b);
            after.into_iter().for_each(|f| f(b));
            read_zoom(&self.tab);
            post(Event::LoadFinished(self.tab.id, true));
        }
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _type: TransitionType) {
            let (Some(b), Some(f)) = (browser, frame) else { return };
            if f.is_main() != 0 {
                ask_backdrop(b);
                self.tab.lock().has_content = true;
                return post(Event::ContentLoading(self.tab.id));
            }
            if !self.tab.is_site() {
                return;
            }
            // Chromium keeps the frames of other sites in processes that did not get the scripts.
            let url = taken(f.url());
            let mut all: Vec<_> = {
                let s = self.tab.lock();
                s.always.iter().map(|a| (format!("a{}", a.number), a.js.clone())).collect()
            };
            all.extend(self.tab.look_of_frame(&url).map(|l| (l.number.to_string(), l.script.clone())));
            let (version, script) = PRIVACY.with_borrow(|p| (p.version, p.script.clone()));
            if !script.is_empty() {
                all.push((format!("p{version}"), script));
            }
            for (name, js) in all {
                f.execute_java_script(Some(&text(&once(&name, &js))), None, 0);
            }
        }
        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            _error_text: Option<&CefString>,
            _failed_url: Option<&CefString>,
        ) {
            if frame.is_none_or(|f| f.is_main() == 0) || !self.tab.is_site() {
                return;
            }
            let code = sys::cef_errorcode_t::from(error_code) as i32;
            if let Some(why) = failure(code) {
                post(Event::LoadFinished(self.tab.id, false));
                post(Event::SiteUnreachable(self.tab.id, why));
            }
        }
    }
}
wrap_life_span_handler! {
    struct Life {
        tab: Arc<Tab>,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            // Pages only open tabs when somebody clicks.
            let url = string(target_url);
            if user_gesture == 0 || serve::is_ours(&url) || matches!(self.tab.lock().kind, Kind::Tool(_)) {
                return 1;
            }
            let (answer, made) = mpsc::channel();
            let behind = target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB;
            post(Event::PopupRequested(self.tab.id, Popup { url, answer: Some(answer) }, behind));
            // The windows never wait for this thread, so the tab comes at once.
            let Ok(tab) = made.recv_timeout(Duration::from_millis(1500)) else { return 1 };
            // Both pages share a profile.
            if tab.profile != Profile::Shared {
                drop(use_context(&tab.profile));
            }
            if let (Some(w), Some(c), Some(e)) = (window_info, client, extra_info) {
                *w = self::window_info(tab.host, 800, 600);
                *e = extra(&tab);
                *c = Some(LysClient::new(tab));
            }
            0
        }
        fn on_before_dev_tools_popup(
            &self,
            _browser: Option<&mut Browser>,
            _window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            use_default_window: Option<&mut c_int>,
        ) {
            // The tools are not a tab, so nothing follows them. Without a client of their own, they get the one of the tab.
            if let (Some(c), Some(d)) = (client, use_default_window) {
                (*c, *d) = (Some(Plain::new()), 1);
            }
        }
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            let Some(b) = browser.cloned() else { return };
            let id = b.identifier();
            let watch = b.host().and_then(|h| h.add_dev_tools_message_observer(Some(&mut Tools::new())));
            WATCHES.with_borrow_mut(|w| w.extend(watch.map(|r| (id, r))));
            TABS.lock().unwrap().push((id, self.tab.clone()));
            let (closed, waiting) = {
                let mut s = self.tab.lock();
                (s.browser, s.opened) = (Some(b.clone()), true);
                (s.closed, std::mem::take(&mut s.waiting))
            };
            if closed {
                return b.host().into_iter().for_each(|h| h.close_browser(1));
            }
            mail(Mail::Made(self.tab.host));
            waiting.into_iter().for_each(|f| f(&b));
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let Some(id) = browser.map(|b| b.identifier()) else { return };
            TABS.lock().unwrap().retain(|t| t.0 != id);
            WATCHES.with_borrow_mut(|w| w.retain(|t| t.0 != id));
            forget_replies(id);
            forget_borrowed(&self.tab, "");
            let (closed, kind) = {
                let mut s = self.tab.lock();
                s.browser = None;
                (std::mem::replace(&mut s.closed, true), s.kind.clone())
            };
            leave_context(&self.tab.profile);
            // The process that draws may still wait for the last picture of this page. Without its window, the X server
            // never answers, and every page stays frozen until Chromium starts that process again.
            let host = self.tab.host;
            on_chromium_in(500, move || mail(Mail::Gone(host)));
            // Nobody asked for it, so the page closed itself.
            match kind {
                _ if closed => {}
                Kind::Panel(..) => post(Event::PanelMessage(self.tab.id, "close".into())),
                Kind::Worker(_) | Kind::Tool(_) => {}
                _ => post(Event::Action(Action::CloseTab(self.tab.id))),
            }
        }
    }
}
/// CEF never paints the background of a page: when the page has no color, what is behind shows, and that is dark
/// with the dark theme, where black text cannot be read. So we ask each page what it is made for, and put the right
/// color behind.
pub(super) fn ask_backdrop(browser: &Browser) {
    const ASK: &str = r#"(() => {
        const scheme = getComputedStyle(document.documentElement).colorScheme;
        const meta = document.querySelector('meta[name="color-scheme" i]');
        return scheme === "normal" ? meta?.content ?? "" : scheme;
    })()"#;
    let b = browser.clone();
    let v = json!({ "expression": ASK, "returnByValue": true });
    devtools(browser, "Runtime.evaluate", &v, move |r| {
        let mut b = b;
        if let (Some(r), Some(view)) = (r, browser_view_get_for_browser(Some(&mut b))) {
            let schemes = r["result"]["value"].as_str().unwrap_or_default();
            let color = backdrop(schemes, DARK.load(Ordering::Relaxed));
            view.set_background_color(color);
            if let Some(t) = tab_of(&b) {
                t.lock().backdrop = Some(color);
            }
        }
    });
}
/// What a browser puts behind a page made for `schemes`, the value of `color-scheme`.
fn backdrop(schemes: &str, dark: bool) -> u32 {
    let has = |name: &str| schemes.split_whitespace().any(|s| s.eq_ignore_ascii_case(name));
    if has("dark") && (dark || !has("light")) { 0xff12_1212 } else { 0xffff_ffff }
}
wrap_dev_tools_message_observer! {
    struct Tools;

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            browser: Option<&mut Browser>,
            message_id: c_int,
            success: c_int,
            result: Option<&[u8]>,
        ) {
            let Some(b) = browser else { return };
            let empty: &[u8] = b"{}";
            let v = serde_json::from_slice(result.filter(|r| !r.is_empty()).unwrap_or(empty)).ok();
            reply((b.identifier(), message_id), v.filter(|_| success != 0));
        }
    }
}

wrap_request_handler! {
    struct Requests {
        tab: Arc<Tab>,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            user_gesture: c_int,
            _is_redirect: c_int,
        ) -> c_int {
            let (Some(b), Some(f), Some(r)) = (browser, frame, request) else { return 0 };
            before_browse(&self.tab, b, f, r, user_gesture != 0) as _
        }
        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
        ) -> c_int {
            let url = string(target_url);
            // Pages of the web cannot open those of Lys.
            if user_gesture != 0 && store::is_web(&url) {
                let behind = target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB;
                post(Event::PopupRequested(self.tab.id, Popup { url, answer: None }, behind));
            }
            1
        }
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _is_navigation: c_int,
            _is_download: c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            let url = taken(request?.url());
            (self.tab.is_site() && url.starts_with("http")).then(|| Filter::new(self.tab.clone()))
        }
        fn on_certificate_error(
            &self,
            _browser: Option<&mut Browser>,
            _cert_error: Errorcode,
            request_url: Option<&CefString>,
            _ssl_info: Option<&mut Sslinfo>,
            _callback: Option<&mut Callback>,
        ) -> c_int {
            post(Event::BadCertificate(self.tab.id, string(request_url)));
            // The page of Chromium explains it, and lets the user go on.
            0
        }
        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: c_int,
            _error_string: Option<&CefString>,
        ) {
            post(Event::PageCrashed(self.tab.id));
        }
    }
}
/// Returns whether the page must not open this address.
fn before_browse(tab: &Arc<Tab>, b: &mut Browser, f: &mut Frame, r: &mut Request, by_user: bool) -> bool {
    let (id, url, kind) = (tab.id, taken(r.url()), tab.lock().kind.clone());
    let is_main = f.is_main() != 0;
    if serve::is_ours(&url) {
        // Only what Lys has just written for this tab.
        let s = tab.lock();
        return !is_main || !serve::is_address_of(&url, tab.id, s.page);
    }
    match kind {
        Kind::Panel(home, _) => {
            // Links to a site open in a tab.
            let leaves = is_main && !url.starts_with(&home);
            if leaves {
                post(Event::PanelMessage(id, format!("open{url}")));
            }
            return leaves;
        }
        Kind::Internal if is_main => {
            post(Event::LoadStarted(id));
            return false;
        }
        Kind::Site => {}
        _ => return false,
    }
    if !is_main {
        let look = tab.look_of_frame(&url);
        tab.add_look(b, look);
        return false;
    }
    let shared = crate::account::parse_share(&url).is_some_and(|(server, share, _)| {
        let known = server == crate::account::SERVER || SHARE_SERVER.with_borrow(|s| *s == server);
        known && crate::account::is_share_page(&taken(f.url()), &server, &share)
    });
    // Only the button of the page of the link adds its tabs, and the user has to click it.
    if shared && by_user {
        post(Event::SharedLink(id, url));
        return true;
    }
    let space = tab.lock().place.space;
    if let Some(other) = route(&url).filter(|s| space != 0 && *s != space) {
        post(Event::Routed(id, other, url));
        return true;
    }
    let insecure = url.starts_with("http:") && !store::is_local(&url);
    if insecure && HTTPS_ONLY.with_borrow(|s| s.enabled && !s.allowed.contains(store::host(&url))) {
        post(Event::InsecurePage(id, url));
        return true;
    }
    if let Some(clean) = tab.cleaner(&url, taken(r.method()) == "POST") {
        post(Event::LinkCleaned(id, clean));
        return true;
    }
    let dark = darkens(&url);
    if std::mem::replace(&mut tab.lock().darkened, dark) != dark {
        darken(b, dark);
    }
    forget_borrowed(tab, &url);
    tab.lock().frames.clear();
    tab.guard(b, &url);
    post(Event::LoadStarted(id));
    false
}
wrap_resource_request_handler! {
    struct Filter {
        tab: Arc<Tab>,
    }

    impl ResourceRequestHandler {
        fn cookie_access_filter(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
        ) -> Option<CookieAccessFilter> {
            let is_page = request?.resource_type() == ResourceType::MAIN_FRAME;
            (!is_page && WISHES.with_borrow(|w| w.own_cookies)).then(|| OwnCookies::new(self.tab.clone()))
        }
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(r) = request else { return ReturnValue::CONTINUE };
            if PRIVACY.with_borrow(|p| p.gpc) {
                r.set_header_by_name(Some(&text("Sec-GPC")), Some(&text("1")), 1);
            }
            if r.resource_type() == ResourceType::MAIN_FRAME {
                return ReturnValue::CONTINUE;
            }
            let (url, page) = (taken(r.url()), self.tab.lock().url.clone());
            match BLOCKER.with_borrow_mut(|b| b.check(&url, &page, blocker::resource_type(r.resource_type()))) {
                Verdict::Allowed => return ReturnValue::CONTINUE,
                Verdict::Blocked => {
                    self.tab.count();
                    return ReturnValue::CANCEL;
                }
                Verdict::Replaced(kind, v) => drop(self.tab.lock().replaced.insert(r.identifier(), (kind, v))),
            }
            self.tab.count();
            ReturnValue::CONTINUE
        }
        fn resource_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let (kind, v) = self.tab.lock().replaced.remove(&request?.identifier())?;
            Some(serve::answer(v, &kind))
        }
        /// Addresses for another program, such as those of a mail. The user has to click.
        fn on_protocol_execution(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            allow_os_execution: Option<&mut c_int>,
        ) {
            if let Some(a) = allow_os_execution {
                *a = 0;
            }
        }
    }
}

// CEF adds the cookies to the requests by itself, without the setting of Chromium that refuses those of other sites.
wrap_cookie_access_filter! {
    struct OwnCookies {
        tab: Arc<Tab>,
    }

    impl CookieAccessFilter {
        fn can_send_cookie(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _cookie: Option<&Cookie>,
        ) -> c_int {
            belongs_to_page(&self.tab, request) as _
        }
        fn can_save_cookie(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _response: Option<&mut Response>,
            _cookie: Option<&Cookie>,
        ) -> c_int {
            belongs_to_page(&self.tab, request) as _
        }
    }
}
fn belongs_to_page(tab: &Tab, request: Option<&mut Request>) -> bool {
    let page = tab.lock().url.clone();
    request.is_some_and(|r| !blocker::is_from_elsewhere(&taken(r.url()), &page))
}

// Keyboard
fn pressed(event: Option<&KeyEvent>) -> Option<(bool, bool, bool, i32)> {
    let e = event.filter(|e| e.type_ == KeyEventType::RAWKEYDOWN)?;
    let on = |bit: u32| e.modifiers & bit != 0;
    Some((on(4), on(8), on(2), e.windows_key_code))
}
/// Shortcuts of Chromium that act on the page itself.
fn is_for_the_page((ctrl, alt, shift, code): (bool, bool, bool, i32)) -> bool {
    const ESCAPE: i32 = 0x1b;
    const F1: i32 = 0x70;
    const F5: i32 = 0x74;
    const F12: i32 = 0x7b;
    // Plus, minus and zero, on both sides of the keyboard.
    const ZOOM: [i32; 6] = [0x30, 0xbb, 0xbd, 0x60, 0x6b, 0x6d];
    let letter = u8::try_from(code).unwrap_or(0) as char;
    match (ctrl, alt) {
        (true, false) if shift => "IJCRVZ".contains(letter) || ZOOM.contains(&code),
        (true, false) => "ACPRSVXYZ".contains(letter) || ZOOM.contains(&code),
        (_, true) => false,
        _ if code == ESCAPE => !shift,
        _ => !(F1..F12).contains(&code) || code == F5,
    }
}
wrap_keyboard_handler! {
    struct Keyboard {
        tab: u64,
    }

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut sys::XEvent>,
            _is_keyboard_shortcut: Option<&mut c_int>,
        ) -> c_int {
            let Some(k) = pressed(event) else { return 0 };
            if let Some(a) = crate::shortcuts::pressed(k.0, k.1, k.2, k.3 as u32) {
                post_for(self.tab, Event::Action(a));
                return 1;
            }
            // Those that Chromium does not even show to the page.
            (k.0 && (k.3 == 'N' as i32 || k.2 && k.3 == 'W' as i32)) as _
        }
        /// Keys that the page did not use. The others would open parts of Chromium.
        fn on_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut sys::XEvent>,
        ) -> c_int {
            pressed(event).is_some_and(|k| !is_for_the_page(k)) as _
        }
    }
}
wrap_focus_handler! {
    struct Focus {
        tab: Arc<Tab>,
    }

    impl FocusHandler {
        fn on_got_focus(&self, _browser: Option<&mut Browser>) {
            post(Event::PageFocused(self.tab.id));
        }
        fn on_take_focus(&self, _browser: Option<&mut Browser>, next: c_int) {
            post(Event::PageLeft(self.tab.id, next != 0));
        }
        /// A page that loads must not take the keyboard from the address bar.
        fn on_set_focus(&self, _browser: Option<&mut Browser>, source: FocusSource) -> c_int {
            (source == FocusSource::NAVIGATION) as _
        }
    }
}
wrap_find_handler! {
    struct Finds {
        tab: Arc<Tab>,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            _identifier: c_int,
            count: c_int,
            _selection_rect: Option<&cef::Rect>,
            active_match_ordinal: c_int,
            final_update: c_int,
        ) {
            // The place may come before the count, and the other way around.
            let first = {
                let mut s = self.tab.lock();
                let at = if active_match_ordinal > 0 || count == 0 { active_match_ordinal } else { s.found.0 };
                s.found = (at.max(0), count);
                // Chromium only counts at first, so it is asked to go to the first place too.
                let counted = final_update != 0 && count > 0 && at <= 0;
                (counted && !std::mem::replace(&mut s.sought, counted)).then(|| s.words.clone())
            };
            if let (Some(words), Some(h)) = (first, browser.and_then(|b| b.host())) {
                return h.find(Some(&text(&words)), 1, 0, 1);
            }
            post(Event::Found(self.tab.id));
        }
    }
}

// Permissions
wrap_permission_handler! {
    struct Permissions {
        tab: Arc<Tab>,
    }

    impl PermissionHandler {
        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            use PermissionRequestTypes as Asked;
            const KINDS: [(Asked, &str); 12] = [
                (Asked::CAMERA_STREAM, "camera"),
                (Asked::CAMERA_PAN_TILT_ZOOM, "camera"),
                (Asked::MIC_STREAM, "microphone"),
                (Asked::GEOLOCATION, "location"),
                (Asked::NOTIFICATIONS, "notifications"),
                (Asked::CLIPBOARD, "clipboard"),
                (Asked::MULTIPLE_DOWNLOADS, "many_downloads"),
                (Asked::FILE_SYSTEM_ACCESS, "edit_files"),
                (Asked::SENSORS, "sensors"),
                (Asked::MIDI_SYSEX, "midi"),
                (Asked::WINDOW_MANAGEMENT, "screens"),
                (Asked::LOCAL_FONTS, "fonts"),
            ];
            let Some(callback) = callback else { return 0 };
            let bit = |k: Asked| sys::cef_permission_request_types_t::from(k) as u32;
            let asked = KINDS.iter().filter(|k| requested_permissions & bit(k.0) != 0);
            let mut all: Vec<_> = asked.filter_map(|k| PERMISSIONS.iter().position(|p| p.1 == k.1)).collect();
            all.dedup();
            let Some(kind) = all.first().copied().filter(|_| self.tab.is_site()) else {
                // Lys has no question for the others.
                callback.cont(PermissionRequestResult::DISMISS);
                return 1;
            };
            let origin = string(requesting_origin);
            let (tab, callback) = (self.tab.clone(), Some(callback.clone()));
            post(Event::PermissionRequested(tab.id, PermissionRequest { origin, kind, all, tab, callback }));
            1
        }
    }
}

// Downloads
wrap_download_handler! {
    struct Downloads {
        tab: Arc<Tab>,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> c_int {
            1
        }
        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> c_int {
            let (Some(item), Some(callback)) = (download_item, callback) else { return 0 };
            // Chromium empties the item once this returns.
            let transfer = Transfer::default();
            {
                let mut p = transfer.lock();
                (p.total, p.url, p.path) = (item.total_bytes(), taken(item.url()), taken(item.full_path()));
            }
            TRANSFERS.lock().unwrap().push((item.id(), transfer.clone()));
            let (tab, name, callback) = (self.tab.clone(), string(suggested_name), callback.clone());
            extend::quiet(&self.tab, move || before_download(&tab, transfer, &name, &callback));
            1
        }
        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            if let (Some(item), Some(callback)) = (download_item, callback) {
                download_updated(item, callback);
            }
        }
    }
}
fn before_download(tab: &Arc<Tab>, transfer: Transfer, name: &str, callback: &BeforeDownloadCallback) {
    let id = tab.id;
    let (general, own) = (FOLDER.with_borrow(Clone::clone), tab.lock().place.folder.clone());
    let general = if Path::new(&general).is_dir() { general } else { window::downloads_folder() };
    let name = if name.is_empty() { "download" } else { name };
    let path =
        path_in(&own, name).or_else(|| path_in(&general, name)).unwrap_or_else(|| Path::new(&general).join(name));
    let known = std::mem::replace(&mut transfer.lock().path, path.to_string_lossy().into());
    // The store found another way to send the file to the engine, which cannot use it.
    let page = tab.lock().address.clone();
    if name.ends_with(".crx") && extensions::is_store(&page) {
        transfer.lock().refused = true;
        return post(Event::ExtensionWanted(id));
    }
    if SAVING.take().is_some_and(|at| at.elapsed() < Duration::from_secs(120)) {
        // The user asked where to save it. Chromium may already know.
        let path = if known.is_empty() { path } else { known.into() };
        callback.cont(Some(&text(&path.to_string_lossy())), 1);
    } else if ASK_DOWNLOAD.get() {
        let asked = AskedDownload { usual: path, transfer, callback: Some(callback.clone()) };
        return post(Event::DownloadAsked(id, asked));
    } else {
        callback.cont(Some(&text(&path.to_string_lossy())), 0);
    }
    post(Event::DownloadStarted(id, transfer));
}
fn download_updated(item: &DownloadItem, callback: &DownloadItemCallback) {
    let number = item.id();
    let known = TRANSFERS.lock().unwrap().iter().find(|t| t.0 == number).map(|t| t.1.clone());
    let Some(t) = known else { return };
    let ended = item.is_complete() != 0 || item.is_canceled() != 0;
    let state = if item.is_complete() != 0 {
        DownloadState::Done
    } else if item.is_canceled() != 0 || item.is_interrupted() != 0 {
        DownloadState::Stopped
    } else if item.is_paused() != 0 {
        DownloadState::Paused
    } else {
        DownloadState::Running
    };
    let (refused, news) = {
        let mut p = t.lock();
        (p.received, p.total) = (item.received_bytes(), item.total_bytes());
        let path = taken(item.full_path());
        if !path.is_empty() {
            p.path = path;
        }
        p.callback = (!ended).then(|| callback.clone());
        let due = p.last.is_none_or(|l| l.elapsed() > Duration::from_millis(250));
        let changed = p.state.replace(state) != Some(state);
        if due {
            p.last = Some(Instant::now());
        }
        (p.refused, p.watcher.filter(|_| changed || due))
    };
    if ended {
        TRANSFERS.lock().unwrap().retain(|t| t.0 != number);
    } else if refused {
        callback.cancel();
    }
    if let Some(id) = news {
        post(Event::DownloadChanged(id));
    }
}
wrap_dialog_handler! {
    struct Dialogs {
        tab: Arc<Tab>,
    }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> c_int {
            // Only the hidden pages know the answer already.
            let Kind::Tool(folders) = &self.tab.lock().kind else { return 0 };
            let Some(callback) = callback else { return 0 };
            let next = {
                let mut v = folders.lock().unwrap();
                (!v.is_empty()).then(|| v.remove(0))
            };
            match next {
                Some(folder) => {
                    let mut list = CefStringList::new();
                    list.append(&folder);
                    callback.cont(Some(&mut list));
                }
                None => callback.cancel(),
            }
            1
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Fails when the shared script changes without `wait_for_store`.
    #[test]
    fn the_store_waits_for_its_services() {
        let script = wait_for_store(include_str!("../../../pages/inject.js"));
        assert!(script.contains("itself. */\n(function start(){\n  const host="));
        assert!(script.contains("subtree:true});if(!host||!store||self!==top)return;"));
    }
    #[test]
    fn pages_get_the_color_they_are_made_for() {
        let (white, black) = (0xffff_ffff, 0xff12_1212);
        for (schemes, light_theme, dark_theme) in [
            ("", white, white),
            ("light", white, white),
            ("only light", white, white),
            ("light dark", white, black),
            ("dark", black, black),
        ] {
            assert_eq!((backdrop(schemes, false), backdrop(schemes, true)), (light_theme, dark_theme), "{schemes}");
        }
    }
    #[test]
    fn chromium_keeps_its_own_windows_closed() {
        let key = |ctrl, shift, alt, code: i32| is_for_the_page((ctrl, alt, shift, code));
        for c in ['C', 'P', 'S', 'V'] {
            assert!(key(true, false, false, c as i32), "{c}");
        }
        for c in ['J', 'O', 'D', 'N', 'F'] {
            assert!(!key(true, false, false, c as i32), "{c}");
        }
        // A plain letter, Enter and F12, then F11 and Shift+Escape.
        assert!([65, 13, 0x7b].iter().all(|c| key(false, false, false, *c)));
        assert!(!key(false, false, false, 0x7a) && !key(false, true, false, 0x1b));
        assert!(!is_allowed(34000) && !is_allowed(50101) && is_allowed(50100) && is_allowed(49001));
    }
}
