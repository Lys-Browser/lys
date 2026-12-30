//! WebView2 integration. Everything engine specific lives here.
//! Callbacks only post events. `App` handles them later, which avoids re-entrancy.
use crate::{
    app::{Action, Event, LinkPlace, post, post_for},
    blocker::{self, BLOCKER, Look, Verdict},
    extensions::{self, Extension},
    notifications::Message,
    store::{self, DownloadState, SavedDownload},
    webtools::{self, PageMenu},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND},
        Globalization::{ISpellCheckerFactory, SpellCheckerFactory},
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IEnumString, STATFLAG_NONAME, STATSTG,
            STREAM_SEEK_SET,
        },
        UI::{Input::KeyboardAndMouse::*, Shell::SHCreateMemStream},
    },
    core::{BOOL, HSTRING, Interface, PWSTR, Result, w},
};

/// Permissions that a site can ask for: the engine's kind, the name of its text and its icon.
pub const PERMISSIONS: &[(COREWEBVIEW2_PERMISSION_KIND, &str, &str)] = &[
    (COREWEBVIEW2_PERMISSION_KIND_CAMERA, "camera", "\u{E722}"),
    (COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, "microphone", "\u{E720}"),
    (COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION, "location", "\u{E81D}"),
    (COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, "notifications", "\u{EA8F}"),
    (COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ, "clipboard", "\u{E77F}"),
    (COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS, "many_downloads", "\u{E896}"),
    (COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE, "edit_files", "\u{E8B7}"),
    (COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS, "sensors", "\u{E957}"),
    (COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES, "midi", "\u{E8D6}"),
    (COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT, "screens", "\u{E7F4}"),
    (COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS, "fonts", "\u{E8D2}"),
];
/// Index in `PERMISSIONS`.
pub type Permission = usize;

/// A choice saved in the engine for one site.
pub struct SavedPermission {
    pub origin: String,
    pub kind: Permission,
    pub allowed: bool,
}

/// A page that waits for an answer. Dropping the request refuses it, without saving the choice.
pub struct PermissionRequest {
    pub origin: String,
    pub kind: Permission,
    args: ICoreWebView2PermissionRequestedEventArgs,
    deferral: Option<ICoreWebView2Deferral>,
}
impl PermissionRequest {
    fn new(args: ICoreWebView2PermissionRequestedEventArgs) -> Option<Self> {
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        unsafe { args.PermissionKind(&mut kind).ok()? };
        let kind = PERMISSIONS.iter().position(|p| p.0 == kind)?;
        let origin = read_string(|p| unsafe { args.Uri(p) });
        let deferral = unsafe { args.GetDeferral().ok()? };
        Some(PermissionRequest { origin, kind, args, deferral: Some(deferral) })
    }
    pub fn answer(mut self, allow: bool, remember: bool) {
        self.finish(allow, remember);
    }
    fn finish(&mut self, allow: bool, remember: bool) {
        let Some(d) = self.deferral.take() else { return };
        unsafe {
            if let Ok(a) = self.args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                let _ = a.SetSavesInProfile(remember);
            }
            let _ = self.args.SetState(permission_state(Some(allow)));
            let _ = d.Complete();
        }
    }
}
impl Drop for PermissionRequest {
    fn drop(&mut self) {
        self.finish(false, false);
    }
}
fn permission_state(allow: Option<bool>) -> COREWEBVIEW2_PERMISSION_STATE {
    match allow {
        Some(true) => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
        Some(false) => COREWEBVIEW2_PERMISSION_STATE_DENY,
        None => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
    }
}

/// Cookies, accounts and files that pages share.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Profile {
    #[default]
    Shared,
    /// Kept in memory, and deleted by the engine with the last of its pages.
    Private,
    Named(String),
}

thread_local!(
    /// Sites that belong to a space, with its id.
    pub static ROUTES: RefCell<Vec<(String, u64)>> = const { RefCell::new(vec![]) });
fn route(url: &str) -> Option<u64> {
    let host = store::host(url);
    let covers = |site: &str| host == site || host.strip_suffix(site).is_some_and(|x| x.ends_with('.'));
    ROUTES.with_borrow(|v| v.iter().find(|r| covers(&r.0)).map(|r| r.1))
}
/// What a page follows from the space of its tab.
#[derive(Default)]
struct Place {
    /// Zero when its sites do not go to other spaces.
    space: u64,
    /// Where its downloads go, empty for the folder of the profile.
    folder: String,
}

/// When it is on, pages without encryption are stopped before anything is sent.
#[derive(Default)]
pub struct HttpsOnly {
    pub enabled: bool,
    /// Sites that the user opened anyway, until Lys closes.
    pub allowed: HashSet<String>,
}
thread_local!(pub static HTTPS_ONLY: RefCell<HttpsOnly> = RefCell::default());
// Server of the account, whose shared links Lys opens itself like those of `account::SERVER`. Empty without an account.
thread_local!(pub static SHARE_SERVER: RefCell<String> = RefCell::default());
thread_local! {
    /// The user picks the place of each download.
    pub static ASK_DOWNLOAD: Cell<bool> = const { Cell::new(false) };
    /// When the engine was told to show its own dialog, whose file must not be asked for again.
    pub static SAVING: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// A download that waits for its place. The engine goes on once this is dropped.
pub struct AskedDownload {
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
    pub usual: PathBuf,
}
impl AskedDownload {
    /// Gives up the download without a path.
    pub fn answer(self, path: Option<&str>) -> Option<ICoreWebView2DownloadOperation> {
        unsafe {
            let Some(path) = path else {
                let _ = self.args.SetCancel(true);
                return None;
            };
            let _ = self.args.SetResultFilePath(&HSTRING::from(path));
            self.args.DownloadOperation().ok()
        }
    }
}
impl Drop for AskedDownload {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}

/// Sites without a dark theme that the engine darkens.
#[derive(Default)]
pub struct DarkSites {
    pub enabled: bool,
    /// Hosts left as they are.
    pub except: Vec<String>,
}
thread_local!(pub static DARK_SITES: RefCell<DarkSites> = RefCell::default());
fn darkens(url: &str) -> bool {
    url.starts_with("http") && DARK_SITES.with_borrow(|d| d.enabled && !d.except.iter().any(|h| h == store::host(url)))
}
fn darken(web: &ICoreWebView2, on: bool) {
    let on = HSTRING::from(format!("{{\"enabled\":{on}}}"));
    unsafe {
        let _ = web.CallDevToolsProtocolMethod(w!("Emulation.setAutoDarkModeOverride"), &on, None);
    }
}

/// What Lys changes in every page, for privacy.
#[derive(Default)]
pub struct Privacy {
    /// Sends the signal that asks not to sell or share data.
    pub gpc: bool,
    pub clean_links: bool,
    /// Runs before the scripts of every page.
    script: String,
    /// Grows with each change, so that pages know when they must replace the script.
    version: u32,
}
thread_local!(pub static PRIVACY: RefCell<Privacy> = RefCell::default());
impl Privacy {
    pub fn follow(&mut self, gpc: bool, clean_links: bool, fingerprint: bool) {
        (self.gpc, self.clean_links) = (gpc, clean_links);
        let mut script = String::new();
        if gpc {
            script += "Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{configurable:true,enumerable:true,get:()=>true});\n";
        }
        if fingerprint {
            // The same for the whole session, so that a site sees one steady computer.
            let seed = self.version_seed();
            script += &format!("({})({seed})", webtools::script(include_str!("../pages/fingerprint.js")));
        }
        if script != self.script || self.version == 0 {
            self.script = script;
            self.version += 1;
        }
    }
    fn version_seed(&self) -> u32 {
        use std::hash::{BuildHasher, RandomState};
        thread_local!(static SEED: u32 = RandomState::new().hash_one(0) as u32);
        SEED.with(|s| *s)
    }
}

/// Where the engine keeps the number of a script, which it gives later. Empty until then.
type ScriptId = Rc<RefCell<String>>;
/// A script that runs in each new page before those of the site, and in its frames.
///
/// `AddScriptToExecuteOnDocumentCreated` is too late for a page that has begun to load, but not for its frames.
/// The developer tools are in time for the page, but do not reach every frame.
struct PageScript {
    web: ICoreWebView2,
    in_page: ScriptId,
    in_frames: ScriptId,
}
impl PageScript {
    /// `name` tells the script from the others.
    fn new(web: &ICoreWebView2, name: &str, js: &str) -> Self {
        let s = PageScript { web: web.clone(), in_page: Rc::default(), in_frames: Rc::default() };
        let id = s.in_page.clone();
        let added = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, answer| {
            let answer: serde_json::Value = serde_json::from_str(&answer).unwrap_or_default();
            *id.borrow_mut() = answer["identifier"].as_str().unwrap_or_default().into();
            Ok(())
        }));
        let id = s.in_frames.clone();
        let added_in_frames = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, v| {
            *id.borrow_mut() = v;
            Ok(())
        }));
        let source = once(name, js);
        let source = serde_json::json!({ "source": source, "runImmediately": true }).to_string();
        unsafe {
            // Without it, the script is forgotten when the page changes process.
            let _ = web.CallDevToolsProtocolMethod(w!("Page.enable"), w!("{}"), None);
            let _ = web.CallDevToolsProtocolMethod(
                w!("Page.addScriptToEvaluateOnNewDocument"),
                &HSTRING::from(source),
                &added,
            );
            let _ = web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(once(name, js)), &added_in_frames);
        }
        s
    }
}
impl Drop for PageScript {
    fn drop(&mut self) {
        let (page, frames) = (self.in_page.borrow(), self.in_frames.borrow());
        unsafe {
            if !page.is_empty() {
                let id = serde_json::json!({ "identifier": *page }).to_string();
                let _ = self.web.CallDevToolsProtocolMethod(
                    w!("Page.removeScriptToEvaluateOnNewDocument"),
                    &HSTRING::from(id),
                    None,
                );
            }
            if !frames.is_empty() {
                let _ = self.web.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(frames.as_str()));
            }
        }
    }
}
/// A script can reach a page in two ways, so that one of them is in time. The mark on the page keeps the first.
fn once(name: &str, js: &str) -> String {
    format!(
        "(()=>{{const k=Symbol.for('lys'),d=document;\
         if(!d[k])Object.defineProperty(d,k,{{value:new Set}});\
         if(d[k].has('{name}'))return;d[k].add('{name}');\n{js}\n}})()"
    )
}
/// Takes the scripts of the pages back after a change of the settings or of the lists. They come again with the
/// next page: during the navigation, the old ones would still have run once.
pub fn forget_scripts() {
    GUARDS.with_borrow_mut(|v| {
        v.retain(|g| g.strong_count() > 0);
        for g in v.iter().filter_map(Weak::upgrade) {
            g.scripts.take();
            g.privacy.take();
        }
    });
}
thread_local!(static GUARDS: RefCell<Vec<Weak<Guard>>> = const { RefCell::new(vec![]) });

/// What the blocker and the privacy settings follow in one page.
#[derive(Default)]
struct Guard {
    url: RefCell<String>,
    blocked: Cell<u32>,
    /// `App` was told about the last count, and has not read it yet.
    told: Cell<bool>,
    /// Scripts by host, for the page and its frames.
    scripts: RefCell<Vec<(Rc<Look>, PageScript)>>,
    privacy: RefCell<Option<(u32, PageScript)>>,
    /// What `click.js` adds to its messages, because a site can send messages too. Without it, none is believed.
    key: Option<String>,
    /// The link that the user pressed last, or nothing if it was something else, and when.
    pressed: RefCell<Option<(String, Instant)>>,
    /// That link has opened its tab.
    opened: Cell<bool>,
    /// The last address that was cleaned. A site that adds its trackers again gets its way.
    cleaned: RefCell<Option<(String, Instant)>>,
}
/// How long a press counts. The engine also gives a page 5 seconds to open a tab after one.
const PRESS: Duration = Duration::from_secs(5);
impl Guard {
    fn with_key() -> Rc<Self> {
        let key = crate::crypto::random::<16>().map(|v| format!("{:032x}", u128::from_le_bytes(v)));
        Rc::new(Guard { key, ..Default::default() })
    }
    fn open(&self, web: &ICoreWebView2, url: &str) {
        *self.url.borrow_mut() = url.into();
        self.blocked.set(0);
        let look = BLOCKER.with_borrow_mut(|b| b.look(url));
        self.add(web, look);
        PRIVACY.with_borrow(|p| {
            let mut mine = self.privacy.borrow_mut();
            if mine.as_ref().map_or(0, |m| m.0) != p.version {
                *mine = None;
                *mine = Some((p.version, PageScript::new(web, &format!("p{}", p.version), &p.script)));
            }
        });
    }
    /// What a frame needs. The choices of the user are about the page, not about its frames.
    fn look_of_frame(&self, url: &str) -> Option<Rc<Look>> {
        BLOCKER.with_borrow_mut(|b| b.look(&self.url.borrow()).and_then(|_| b.look(url)))
    }
    fn add(&self, web: &ICoreWebView2, look: Option<Rc<Look>>) {
        let mut scripts = self.scripts.borrow_mut();
        if let Some(l) = look.filter(|l| !scripts.iter().any(|s| Rc::ptr_eq(l, &s.0))) {
            // The frames of the next page are often on the same sites.
            if scripts.len() > 8 {
                scripts.remove(0);
            }
            let script = PageScript::new(web, &l.number.to_string(), &l.script);
            scripts.push((l, script));
        }
    }
    /// The address without its trackers, when the page must go there instead.
    fn cleaner(&self, url: &str, args: &ICoreWebView2NavigationStartingEventArgs) -> Option<String> {
        if !PRIVACY.with_borrow(|p| p.clean_links) {
            return None;
        }
        let clean = crate::links::without_trackers(url)?;
        // What a form sends would be lost.
        let sends = unsafe { args.RequestHeaders().and_then(|h| h.GetHeader(w!("Content-Type"), &mut PWSTR::null())) };
        let mut last = self.cleaned.borrow_mut();
        let again = last.as_ref().is_some_and(|l| l.0 == clean && l.1.elapsed() < Duration::from_secs(20));
        if sends.is_ok() || again {
            return None;
        }
        *last = Some((clean.clone(), Instant::now()));
        Some(clean)
    }
    /// Reads a message of `click.js`. Returns whether it was about a press, even when it is not believed.
    fn hears_press(&self, message: &str) -> bool {
        let Some(m) = message.strip_prefix("nav-link") else { return false };
        // After the key, 1 starts a press and 0 goes on with it. The link comes next.
        match self.key.as_ref().and_then(|k| m.strip_prefix(k.as_str())).and_then(|m| m.split_at_checked(1)) {
            Some(("1", link)) => self.press(link),
            Some(("0", link)) => self.follow_press(link),
            _ => {}
        }
        true
    }
    /// The link may have changed since the press started. If it has already opened its tab, it does not open another.
    fn follow_press(&self, link: &str) {
        let goes_on = self.pressed.borrow().as_ref().is_some_and(|p| p.1.elapsed() < PRESS);
        let opened = goes_on && self.opened.get();
        self.press(link);
        self.opened.set(opened);
    }
    fn press(&self, link: &str) {
        *self.pressed.borrow_mut() = Some((link.into(), Instant::now()));
        self.opened.set(false);
    }
    /// The link that was just pressed, empty when it was something else or too long ago.
    fn pressed(&self) -> String {
        self.pressed.borrow().as_ref().filter(|p| p.1.elapsed() < PRESS).map_or(String::new(), |p| p.0.clone())
    }
    /// Whether this is the link that was just pressed, which then counts as opened.
    fn takes_press(&self, url: &str) -> bool {
        store::is_web(url) && self.pressed() == url && !self.opened.replace(true)
    }
    fn count(&self, id: u64) {
        self.blocked.set(self.blocked.get() + 1);
        if !self.told.replace(true) {
            post(Event::Blocked(id));
        }
    }
}
/// Address of a tab that a page wants, and the one of the frame that asks for it.
pub fn popup_addresses(g: &ICoreWebView2NewWindowRequestedEventArgs) -> (String, String) {
    let from = g.cast::<ICoreWebView2NewWindowRequestedEventArgs3>().and_then(|g| unsafe {
        let f = g.OriginalSourceFrameInfo()?;
        Ok(read_string(|p| f.Source(p)))
    });
    (read_string(|p| unsafe { g.Uri(p) }), from.unwrap_or_default())
}
/// Rules about the classes and ids that the script of `guard.js` found in a page or in one of its frames.
fn hide_names(url: &str, message: &str) -> Option<HSTRING> {
    let names = message.strip_prefix("nav-names").filter(|m| m.len() < 400_000)?;
    let names: Vec<String> = serde_json::from_str(names).ok()?;
    let css = BLOCKER.with_borrow_mut(|b| b.hide_names(url, &names))?;
    Some(HSTRING::from(format!("lys-hide{css}")))
}

/// Takes ownership of a string allocated by the system.
pub fn take_string(p: PWSTR) -> String {
    take_pwstr(p)
}
/// Posts the icon of the current page.
fn request_icon(w: &ICoreWebView2_15, id: u64) -> Result<()> {
    let url = read_string(|p| unsafe { w.Source(p) });
    // Without an address, the image is the globe that the engine uses by default.
    let default = read_string(|p| unsafe { w.FaviconUri(p) }).is_empty();
    let done = GetFaviconCompletedHandler::create(Box::new(move |_, f| {
        let Some(f) = f else { return Ok(()) };
        let mut v = vec![];
        loop {
            let (mut b, mut n) = ([0u8; 8192], 0);
            let read = unsafe { f.Read(b.as_mut_ptr().cast(), b.len() as u32, Some(&mut n)) };
            if read.is_err() || n == 0 || v.len() > 1 << 20 {
                break;
            }
            v.extend_from_slice(&b[..n as usize]);
        }
        if !v.is_empty() {
            post(if default { Event::DefaultIconReceived(v) } else { Event::IconReceived(id, url.clone(), v) });
        }
        Ok(())
    }));
    unsafe { w.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &done) }
}
pub fn read_string(f: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    match f(&mut p) {
        Ok(()) if !p.is_null() => take_pwstr(p),
        _ => String::new(),
    }
}
pub fn read_bool(f: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut b = BOOL(0);
    f(&mut b).is_ok() && b.as_bool()
}

/// Languages that Windows has a spelling dictionary for.
pub fn dictionaries() -> Vec<String> {
    let list = unsafe { spell_checkers().and_then(|f| f.SupportedLanguages()) };
    list.map(|v| texts(&v)).unwrap_or_default()
}
fn spell_checkers() -> Result<ISpellCheckerFactory> {
    unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }
}
fn texts(list: &IEnumString) -> Vec<String> {
    let mut v = vec![];
    loop {
        let (mut x, mut n) = ([PWSTR::null()], 0);
        unsafe {
            if list.Next(&mut x, Some(&mut n)).is_err() || n == 0 {
                return v;
            }
            v.push(x[0].to_string().unwrap_or_default());
            CoTaskMemFree(Some(x[0].0 as *const _));
        }
    }
}
/// What Windows proposes for a wrong word, the best of each language first. The engine keeps its own list to itself.
pub fn corrections(word: &str, languages: &[&str]) -> Vec<String> {
    let known = dictionaries();
    let short = |l: &str| l.split('-').next().unwrap_or_default().to_string();
    let mut lists = vec![];
    for l in languages.iter().filter(|l| !l.is_empty()) {
        let Some(l) = known.iter().find(|x| x == l).or_else(|| known.iter().find(|x| short(x) == short(l))) else {
            continue;
        };
        let found = unsafe {
            spell_checkers()
                .and_then(|f| f.CreateSpellChecker(&HSTRING::from(l.as_str())))
                .and_then(|c| c.Suggest(&HSTRING::from(word)))
        };
        lists.extend(found.map(|v| texts(&v)));
    }
    let mut v: Vec<String> = vec![];
    for i in 0..5 {
        for x in lists.iter().filter_map(|l| l.get(i)) {
            if v.len() < 5 && x != word && !v.contains(x) {
                v.push(x.clone());
            }
        }
    }
    v
}

thread_local! {
    /// Languages announced to the sites, when the engine would announce the one of the spell checker first.
    static ANNOUNCED: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
    /// Language of the menus and dialogs of the engine, which it only takes when it starts.
    static SPOKEN: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn speaks(language: &str) -> bool {
    SPOKEN.with_borrow(|s| s == language)
}
fn usual_order(language: &str) -> Vec<String> {
    let mut v = vec![language.to_string()];
    for l in [language.split('-').next().unwrap_or_default(), "en", "en-US"] {
        if !v.iter().any(|x| x == l) {
            v.push(l.to_string());
        }
    }
    v
}
/// The language changes while the engine runs. The pages have to follow with `Page::announce_languages`.
pub fn announce(language: &str, spelling: &str) {
    let same = speaks(language) && spelling.is_empty();
    ANNOUNCED.with_borrow_mut(|v| {
        // Once a page has been told something, it has to be told when it no longer holds.
        if !same || !v.is_empty() {
            *v = usual_order(language);
        }
    });
}

/// `spelling` is the second language of the spell checker. The engine has no setting for it: it checks its own
/// language and the first one that sites get. The pages then receive the real order again.
pub fn start(language: &str, spelling: &str, mut arguments: Vec<String>) -> Result<()> {
    SPOKEN.set(language.into());
    ANNOUNCED.take();
    let o = CoreWebView2EnvironmentOptions::default();
    let o: ICoreWebView2EnvironmentOptions = o.into();
    unsafe {
        o.SetLanguage(&HSTRING::from(language))?;
        // A missing dictionary would stop the checks in every language.
        if !spelling.is_empty() && dictionaries().iter().any(|l| l == spelling) {
            let v = usual_order(language);
            let others = v.iter().filter(|l| *l != spelling).cloned().collect::<Vec<_>>().join(",");
            arguments.push(format!("--accept-lang={spelling},{others}"));
            ANNOUNCED.set(v);
        }
        if !arguments.is_empty() {
            o.SetAdditionalBrowserArguments(&HSTRING::from(arguments.join(" ")))?;
        }
        if let Ok(o) = o.cast::<ICoreWebView2EnvironmentOptions6>() {
            o.SetAreBrowserExtensionsEnabled(true)?;
        }
        CreateCoreWebView2EnvironmentWithOptions(
            None,
            &HSTRING::from(store::profile_dir().join("engine").as_os_str()),
            &o,
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|_, e| {
                post(Event::EnvironmentReady(e));
                Ok(())
            })),
        )
    }
}

/// A loaded tab. Dropping it closes the page and frees its memory.
pub struct Page {
    pub ctl: ICoreWebView2Controller,
    pub web: ICoreWebView2,
    has_content: Cell<bool>,
    place: Rc<RefCell<Place>>,
    /// The engine darkens the page.
    darkened: Rc<Cell<bool>>,
    guard: Rc<Guard>,
    /// Number of the script that stops videos, while it is in use.
    autoplay: Rc<RefCell<Option<String>>>,
}
impl Drop for Page {
    fn drop(&mut self) {
        unsafe {
            let _ = self.ctl.Close();
        }
    }
}

pub fn create_controller(env: &ICoreWebView2Environment, parent: HWND, id: u64, profile: &Profile) -> Result<()> {
    let ready = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |_, c| {
        post(Event::ControllerReady(id, c));
        Ok(())
    }));
    unsafe {
        if *profile == Profile::Shared {
            return env.CreateCoreWebView2Controller(parent, &ready);
        }
        // No fallback: without this interface, the page would use the shared accounts.
        let env = env.cast::<ICoreWebView2Environment10>()?;
        let options = env.CreateCoreWebView2ControllerOptions()?;
        match profile {
            Profile::Named(name) => options.SetProfileName(&HSTRING::from(name))?,
            _ => options.SetIsInPrivateModeEnabled(true)?,
        }
        env.CreateCoreWebView2ControllerWithOptions(parent, &options, &ready)
    }
}

impl Page {
    pub fn new(
        ctl: ICoreWebView2Controller,
        env: &ICoreWebView2Environment,
        id: u64,
        is_internal: bool,
    ) -> Result<Self> {
        let web = unsafe { ctl.CoreWebView2()? };
        let p = Page {
            ctl,
            web,
            has_content: Cell::new(false),
            place: Rc::default(),
            darkened: Rc::default(),
            guard: Guard::with_key(),
            autoplay: Rc::default(),
        };
        GUARDS.with_borrow_mut(|v| v.push(Rc::downgrade(&p.guard)));
        p.connect_events(env, id, is_internal)?;
        p.follow_tools(id)?;
        if is_internal {
            p.map_icons();
        }
        Ok(p)
    }

    /// The window of an extension, which is not a tab. `script` runs before the scripts of its pages.
    pub fn for_extension(ctl: ICoreWebView2Controller, id: u64, extension: &str, script: &str) -> Result<Self> {
        let web = unsafe { ctl.CoreWebView2()? };
        let p = Page {
            ctl,
            web,
            has_content: Cell::new(false),
            place: Rc::default(),
            darkened: Rc::default(),
            guard: Rc::default(),
            autoplay: Rc::default(),
        };
        let (w, mut j, home) = (&p.web, 0i64, format!("chrome-extension://{extension}/"));
        unsafe {
            w.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(script),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            )?;
            let origin = home.clone();
            w.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, g| {
                    if let Some(g) = g.filter(|g| read_string(|p| g.Source(p)).starts_with(&origin)) {
                        post(Event::PanelMessage(id, read_string(|p| g.TryGetWebMessageAsString(p))));
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            w.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    post(Event::PanelMessage(id, "close".into()));
                    Ok(())
                })),
                &mut j,
            )?;
            // Links to a site open in a tab.
            w.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, g| {
                    let Some(g) = g else { return Ok(()) };
                    let url = read_string(|p| g.Uri(p));
                    if !url.starts_with(&home) {
                        g.SetCancel(true)?;
                        post(Event::PanelMessage(id, format!("open{url}")));
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            w.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, g| {
                    let Some(g) = g else { return Ok(()) };
                    g.SetHandled(true)?;
                    let d = g.GetDeferral()?;
                    post(Event::PopupRequested(id, g, d, false));
                    Ok(())
                })),
                &mut j,
            )?;
            p.web.Navigate(&HSTRING::from(format!("chrome-extension://{extension}/lys-open.html")))?;
        }
        Ok(p)
    }

    fn connect_events(&self, env: &ICoreWebView2Environment, id: u64, is_internal: bool) -> Result<()> {
        let (w, c, mut j) = (&self.web, &self.ctl, 0i64);
        let guard = &self.guard;
        unsafe {
            w.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |w, _| {
                    if let Some(w) = w {
                        post(Event::TitleChanged(id, read_string(|p| w.DocumentTitle(p))))
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            w.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |w, _| {
                    if let Some(w) = w {
                        post(Event::UrlChanged(id, read_string(|p| w.Source(p))))
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            let (a, place, darkened) = (guard.clone(), self.place.clone(), self.darkened.clone());
            w.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |w, g| {
                    if let Some(g) = g {
                        let url = read_string(|p| g.Uri(p));
                        let page = w.as_ref().map(|w| read_string(|p| w.Source(p))).unwrap_or_default();
                        let shared = crate::account::parse_share(&url).is_some_and(|(server, share, _)| {
                            let known = server == crate::account::SERVER || SHARE_SERVER.with_borrow(|s| *s == server);
                            known && crate::account::is_share_page(&page, &server, &share)
                        });
                        let mut asked = windows::core::BOOL::default();
                        g.IsUserInitiated(&mut asked)?;
                        // Only the button of the page of the link adds its tabs, and the user has to click it.
                        if shared && asked.as_bool() {
                            g.SetCancel(true)?;
                            post(Event::SharedLink(id, url));
                            return Ok(());
                        }
                        let space = place.borrow().space;
                        if let Some(other) = route(&url).filter(|s| space != 0 && *s != space) {
                            g.SetCancel(true)?;
                            post(Event::Routed(id, other, url));
                            return Ok(());
                        }
                        let insecure = !is_internal && url.starts_with("http:") && !store::is_local(&url);
                        if insecure && HTTPS_ONLY.with_borrow(|s| s.enabled && !s.allowed.contains(store::host(&url))) {
                            g.SetCancel(true)?;
                            post(Event::InsecurePage(id, url));
                            return Ok(());
                        }
                        if let Some(clean) = a.cleaner(&url, &g).filter(|_| !is_internal) {
                            g.SetCancel(true)?;
                            post(Event::LinkCleaned(id, clean));
                            return Ok(());
                        }
                        if let Some(w) = w {
                            if darkens(&url) != darkened.get() {
                                darkened.set(!darkened.get());
                                darken(&w, darkened.get());
                            }
                            if !is_internal {
                                a.open(&w, &url);
                            }
                        }
                    }
                    post(Event::LoadStarted(id));
                    Ok(())
                })),
                &mut j,
            )?;
            if !is_internal {
                let a = guard.clone();
                w.add_FrameNavigationStarting(
                    &NavigationStartingEventHandler::create(Box::new(move |w, g| {
                        if let (Some(w), Some(g)) = (w, g) {
                            a.add(&w, a.look_of_frame(&read_string(|p| g.Uri(p))));
                        }
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            w.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |w, g| {
                    let ok = g.as_ref().is_some_and(|g| read_bool(|p| g.IsSuccess(p)));
                    post(Event::LoadFinished(id, ok));
                    if let Some(why) = g.as_ref().filter(|_| !ok && !is_internal).and_then(webtools::failure) {
                        post(Event::SiteUnreachable(id, why));
                    }
                    // FaviconChanged is not raised when the engine already knows the icon.
                    if let Some(w) = w.and_then(|w| w.cast::<ICoreWebView2_15>().ok()).filter(|_| ok) {
                        let _ = request_icon(&w, id);
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            w.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    post(Event::Action(Action::CloseTab(id)));
                    Ok(())
                })),
                &mut j,
            )?;
            w.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, g| {
                    let mut k = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    if let Some(g) = g {
                        g.ProcessFailedKind(&mut k)?
                    }
                    match k {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => post(Event::EngineCrashed),
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => post(Event::PageCrashed(id)),
                        _ => {}
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            w.add_ContainsFullScreenElementChanged(
                &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |w, _| {
                    if let Some(w) = w {
                        post(Event::PageFullScreen(id, read_bool(|p| w.ContainsFullScreenElement(p))))
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            let a = guard.clone();
            w.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |w, g| {
                    if let Some(g) = g {
                        let m = read_string(|p| g.TryGetWebMessageAsString(p));
                        if is_internal {
                            return Ok(post(Event::PageMessage(id, m)));
                        }
                        if a.hears_press(&m) {
                            return Ok(());
                        }
                        if m.starts_with("nav-names") {
                            if let (Some(w), Some(css)) = (w, hide_names(&read_string(|p| g.Source(p)), &m)) {
                                w.PostWebMessageAsString(&css)?;
                            }
                            return Ok(());
                        }
                        match m.as_str() {
                            "nav-extension" if extensions::is_store(&read_string(|p| g.Source(p))) => {
                                post(Event::ExtensionWanted(id))
                            }
                            m if m.starts_with("nav-extension-remove")
                                && extensions::is_store(&read_string(|p| g.Source(p))) =>
                            {
                                post(Event::ExtensionUnwanted(id, m[20..].into()))
                            }
                            "nav-themes1" | "nav-themes0" if extensions::is_store(&read_string(|p| g.Source(p))) => {
                                post(Event::ThemesShown(id, m.ends_with('1')))
                            }
                            "nav-input" => post(Event::InputStarted(id)),
                            m if m.starts_with("nav-glance") || m.starts_with("nav-beside") => {
                                let place =
                                    if m.starts_with("nav-glance") { LinkPlace::Glance } else { LinkPlace::Split };
                                // A script can send this too, but it cannot hold the Alt key.
                                if is_alt_down() && m.len() < 8000 {
                                    post(Event::LinkOpened(id, m[10..].into(), place));
                                }
                            }
                            m if m.starts_with("nav-player") && m.len() < 4000 => {
                                post(Event::PlayerChanged(id, serde_json::from_str(&m[10..]).ok()));
                            }
                            "nav-login" => post(Event::LoginFocused(id)),
                            "nav-signed" => post(Event::SignedIn(id)),
                            m if m.starts_with("nav-sent") && m.len() < 4000 => {
                                if let Ok((user, password)) = serde_json::from_str(&m[8..]) {
                                    post(Event::LoginSent(id, user, password));
                                }
                            }
                            m if m.starts_with("nav-reader") && m.len() < 1000 => {
                                post(Event::ReaderChanged(id, m[10..].into()));
                            }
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
                            "nav-again" if read_string(|p| g.Source(p)) == "about:blank" => post(Event::LoadAgain(id)),
                            // Only the warning page written by Lys has this address.
                            "nav-http" | "nav-back" if read_string(|p| g.Source(p)) == "about:blank" => {
                                post(Event::InsecureAnswer(id, m == "nav-http"))
                            }
                            m => media_changed(id, 0, m),
                        }
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            if !is_internal {
                self.announce_languages();
                let key = self.guard.key.as_deref().unwrap_or_default();
                let click = format!("({})('{key}')", webtools::script(include_str!("../pages/click.js")));
                for script in [&click, include_str!("../pages/inject.js")] {
                    w.AddScriptToExecuteOnDocumentCreated(
                        &HSTRING::from(script),
                        &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
                    )?;
                }
            }
            w.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, g| {
                    if let Some(r) = g.and_then(PermissionRequest::new) {
                        post(Event::PermissionRequested(id, r));
                    }
                    Ok(())
                })),
                &mut j,
            )?;
            let a = guard.clone();
            if let Ok(w) = w.cast::<ICoreWebView2_4>() {
                w.add_FrameCreated(
                    &FrameCreatedEventHandler::create(Box::new(move |_, g| {
                        let Some(g) = g.filter(|_| !is_internal) else { return Ok(()) };
                        let _ = follow_presses(&g.Frame()?, &a);
                        follow_frame(id, &g.Frame()?, &a)
                    })),
                    &mut j,
                )?;
            }
            if let Ok(w) = w.cast::<ICoreWebView2_24>() {
                w.add_NotificationReceived(
                    &NotificationReceivedEventHandler::create(Box::new(move |_, g| {
                        let Some(g) = g else { return Ok(()) };
                        g.SetHandled(true)?;
                        let site = g.Notification()?;
                        let m = Message {
                            title: read_string(|p| site.Title(p)),
                            body: read_string(|p| site.Body(p)),
                            origin: read_string(|p| g.SenderOrigin(p)),
                            tag: read_string(|p| site.Tag(p)),
                            site,
                        };
                        post(Event::NotificationReceived(id, m));
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            if let Ok(w) = w.cast::<ICoreWebView2_14>() {
                w.add_ServerCertificateErrorDetected(
                    &ServerCertificateErrorDetectedEventHandler::create(Box::new(move |_, g| {
                        if let Some(g) = g {
                            post(Event::BadCertificate(id, read_string(|p| g.RequestUri(p))));
                        }
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            let a = guard.clone();
            w.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, g| {
                    let Some(g) = g else { return Ok(()) };
                    g.SetHandled(true)?;
                    // Block popups that were not opened by a user gesture. When an advertisement has already used the
                    // gesture, the link that the user pressed still opens, once.
                    let is_link = a.takes_press(&read_string(|p| g.Uri(p)));
                    if is_link || read_bool(|p| g.IsUserInitiated(p)) {
                        let background = GetKeyState(VK_CONTROL.0 as i32) < 0 && GetKeyState(VK_SHIFT.0 as i32) >= 0
                            || GetKeyState(VK_MBUTTON.0 as i32) < 0;
                        let d = g.GetDeferral()?;
                        post(Event::PopupRequested(id, g, d, background));
                    }
                    Ok(())
                })),
                &mut j,
            )?;

            // Filter requests from frames and workers too.
            match w.cast::<ICoreWebView2_22>() {
                Ok(w) => w.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &HSTRING::from("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?,
                Err(_) => {
                    w.AddWebResourceRequestedFilter(&HSTRING::from("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?
                }
            }
            let (a, responses) = (guard.clone(), env.clone());
            w.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, g| {
                    let Some(g) = g else { return Ok(()) };
                    let u = read_string(|p| g.Request()?.Uri(p));
                    let mut k = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                    g.ResourceContext(&mut k)?;
                    if !is_internal && u.starts_with("http") && PRIVACY.with_borrow(|p| p.gpc) {
                        g.Request()?.Headers()?.SetHeader(w!("Sec-GPC"), w!("1"))?;
                    }
                    let page = a.url.borrow();
                    if k == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && u == *page {
                        return Ok(());
                    }
                    let verdict = BLOCKER.with_borrow_mut(|b| b.check(&u, &page, blocker::resource_type(k)));
                    let (code, reason, headers, body) = match verdict {
                        Verdict::Allowed => return Ok(()),
                        Verdict::Blocked => (403, w!("Blocked"), String::new(), None),
                        Verdict::Replaced(kind, v) => {
                            let headers = format!("Content-Type: {kind}\nAccess-Control-Allow-Origin: *");
                            (200, w!("OK"), headers, SHCreateMemStream(Some(&v)))
                        }
                    };
                    a.count(id);
                    let r =
                        responses.CreateWebResourceResponse(body.as_ref(), code, reason, &HSTRING::from(headers))?;
                    g.SetResponse(&r)
                })),
                &mut j,
            )?;
            w.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                    post(Event::ContentLoading(id));
                    Ok(())
                })),
                &mut j,
            )?;

            if let Ok(w) = w.cast::<ICoreWebView2_4>() {
                let place = self.place.clone();
                w.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(move |w, g| {
                        let Some(g) = g else { return Ok(()) };
                        // The downloads button replaces the engine's own popup.
                        g.SetHandled(true)?;
                        let usual = read_string(|p| g.ResultFilePath(p));
                        // The store found another way to send the file to the engine, which cannot use it.
                        let page = w.as_ref().map_or(String::new(), |w| read_string(|p| w.Source(p)));
                        if usual.ends_with(".crx") && extensions::is_store(&page) {
                            g.SetCancel(true)?;
                            return Ok(post(Event::ExtensionWanted(id)));
                        }
                        let saving = SAVING.take().is_some_and(|at| at.elapsed() < Duration::from_secs(120));
                        let profile = w.and_then(|w| w.cast::<ICoreWebView2_13>().ok()?.Profile().ok());
                        let folder = profile.map_or(String::new(), |p| read_string(|s| p.DefaultDownloadFolderPath(s)));
                        let elsewhere = !folder.is_empty() && Path::new(&usual).parent() != Some(Path::new(&folder));
                        // Otherwise the dialog of the engine already gave the place.
                        if !saving && !elsewhere {
                            let path = path_in(&place.borrow().folder, &usual);
                            if ASK_DOWNLOAD.get() {
                                let usual = path.unwrap_or_else(|| usual.into());
                                let asked = AskedDownload { deferral: g.GetDeferral()?, args: g, usual };
                                post(Event::DownloadAsked(id, asked));
                                return Ok(());
                            }
                            if let Some(path) = path {
                                g.SetResultFilePath(&HSTRING::from(path.as_os_str()))?;
                            }
                        }
                        post(Event::DownloadStarted(id, g.DownloadOperation()?));
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            if let Ok(w) = w.cast::<ICoreWebView2_9>() {
                // The engine still opens its popup for downloads that start in a new tab.
                w.add_IsDefaultDownloadDialogOpenChanged(
                    &IsDefaultDownloadDialogOpenChangedEventHandler::create(Box::new(move |w, _| {
                        if let Some(w) = w.and_then(|w| w.cast::<ICoreWebView2_9>().ok()) {
                            if read_bool(|p| w.IsDefaultDownloadDialogOpen(p)) {
                                w.CloseDefaultDownloadDialog()?;
                            }
                        }
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            if let Ok(w) = w.cast::<ICoreWebView2_8>() {
                w.add_IsDocumentPlayingAudioChanged(
                    &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |w, _| {
                        if let Some(w) = w.and_then(|w| w.cast::<ICoreWebView2_8>().ok()) {
                            post(Event::AudioChanged(id, read_bool(|p| w.IsDocumentPlayingAudio(p))))
                        }
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            if let Ok(w) = w.cast::<ICoreWebView2_15>() {
                let a = w.clone();
                w.add_FaviconChanged(
                    &FaviconChangedEventHandler::create(Box::new(move |_, _| request_icon(&a, id))),
                    &mut j,
                )?;
            }
            if let Ok(w) = w.cast::<ICoreWebView2_11>() {
                w.add_ContextMenuRequested(
                    &ContextMenuRequestedEventHandler::create(Box::new(move |_, g| match g {
                        // Without this menu, the one of the engine opens.
                        Some(g) => PageMenu::read(&g).map(|m| post(Event::PageMenu(id, m))),
                        None => Ok(()),
                    })),
                    &mut j,
                )?;
            }
            c.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(move |_, _| {
                    post(Event::PageFocused(id));
                    Ok(())
                })),
                &mut j,
            )?;
            c.add_MoveFocusRequested(
                &MoveFocusRequestedEventHandler::create(Box::new(move |_, g| {
                    let Some(g) = g else { return Ok(()) };
                    let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON::default();
                    g.Reason(&mut reason)?;
                    g.SetHandled(true)?;
                    post(Event::PageLeft(id, reason != COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS));
                    Ok(())
                })),
                &mut j,
            )?;
            c.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, g| {
                    let Some(g) = g else { return Ok(()) };
                    let (mut t, mut k) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0);
                    g.KeyEventKind(&mut t)?;
                    g.VirtualKey(&mut k)?;
                    if t == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || t == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                        if let Some(a) = crate::shortcuts::pressed(k) {
                            g.SetHandled(true)?;
                            post_for(id, Event::Action(a));
                        }
                    }
                    Ok(())
                })),
                &mut j,
            )?;
        }
        Ok(())
    }

    /// Number of requests stopped since the page opened.
    pub fn blocked(&self) -> u32 {
        self.guard.told.set(false);
        self.guard.blocked.get()
    }
    /// Whether this page may not open this tab. Counted with what the blocker stops.
    pub fn stops_popup(&self, id: u64, url: &str, from: &str) -> bool {
        let (page, link) = (self.guard.url.borrow(), self.guard.pressed());
        let stops = BLOCKER.with_borrow(|b| b.stops_popup(url, &page, from, &link));
        if stops {
            self.guard.count(id);
        }
        stops
    }
    /// The user chose something about this link in the menu, maybe long after the press that opened it.
    pub fn press(&self, link: &str) {
        self.guard.press(link);
    }
    /// Follows the space of the tab.
    pub fn place(&self, space: u64, folder: &str) {
        let mut place = self.place.borrow_mut();
        place.space = space;
        if place.folder != folder {
            place.folder = folder.into();
        }
    }
    /// Address of the page on screen, if something was ever loaded.
    pub fn address(&self) -> Option<String> {
        self.has_content.get().then(|| read_string(|p| unsafe { self.web.Source(p) }))
    }
    pub fn navigate(&self, url: &str) {
        unsafe {
            let _ = self.web.Navigate(&HSTRING::from(url));
        }
    }
    pub fn html(&self, h: &str) {
        unsafe {
            let _ = self.web.NavigateToString(&HSTRING::from(h));
        }
    }
    /// Size of the text, for the pages of Lys.
    pub fn zoom(&self, v: f64) {
        unsafe {
            let _ = self.ctl.SetZoomFactor(v);
        }
    }
    /// Stops what would play before the user touches a page, from the next page on.
    /// Tells the sites which languages the user reads, when they are not those that the engine would tell.
    pub fn announce_languages(&self) {
        let v = ANNOUNCED.with_borrow(Clone::clone);
        if v.is_empty() {
            return;
        }
        let order = serde_json::json!({ "userAgent": "", "acceptLanguage": v.join(",") }).to_string();
        // The frames of other sites need the script. When there are several, the last one wins.
        let script = format!(
            "(()=>{{const v=Object.freeze({}),p=Navigator.prototype,set=(k,x)=>Object.defineProperty(p,k,{{...Object.getOwnPropertyDescriptor(p,k),get:()=>x}});set('languages',v);set('language',v[0])}})();",
            serde_json::json!(v)
        );
        unsafe {
            let _ =
                self.web.CallDevToolsProtocolMethod(w!("Emulation.setUserAgentOverride"), &HSTRING::from(order), None);
            let _ = self.web.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(script),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
        }
    }
    pub fn block_autoplay(&self, on: bool) {
        let known = self.autoplay.borrow().clone();
        match known {
            None if on => {
                let slot = self.autoplay.clone();
                // Empty until the engine gives the number.
                *slot.borrow_mut() = Some(String::new());
                self.add_script(include_str!("../pages/autoplay.js"), move |id| *slot.borrow_mut() = Some(id));
            }
            Some(id) if !on && !id.is_empty() => {
                self.remove_script(&id);
                *self.autoplay.borrow_mut() = None;
            }
            _ => {}
        }
    }
    /// Takes a picture of the page, then calls `done` with a JPEG file.
    pub fn capture(&self, done: impl FnOnce(Vec<u8>) + 'static) {
        let Some(stream) = (unsafe { SHCreateMemStream(None) }) else { return };
        let picture = stream.clone();
        let ready = CapturePreviewCompletedHandler::create(Box::new(move |r| {
            r?;
            let (mut v, mut size) = (vec![], STATSTG::default());
            unsafe {
                picture.Stat(&mut size, STATFLAG_NONAME)?;
                picture.Seek(0, STREAM_SEEK_SET, None)?;
                v.resize(size.cbSize.min(1 << 25) as usize, 0);
                picture.Read(v.as_mut_ptr().cast(), v.len() as u32, None).ok()?;
            }
            done(v);
            Ok(())
        }));
        unsafe {
            let _ = self.web.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, &stream, &ready);
        }
    }
    /// Sends data to an internal page.
    pub fn send(&self, json: &str) {
        unsafe {
            let _ = self.web.PostWebMessageAsJson(&HSTRING::from(json));
        }
    }
    /// A word for the script that Lys adds to every site.
    pub fn tell(&self, text: &str) {
        unsafe {
            let _ = self.web.PostWebMessageAsString(&HSTRING::from(text));
        }
    }
    pub fn visible(&self, v: bool) {
        unsafe {
            let _ = self.ctl.SetIsVisible(v);
        }
        if v {
            self.low_memory(false);
        }
    }
    /// Asks the engine to drop caches while scripts keep running.
    pub fn low_memory(&self, low: bool) {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        unsafe {
            if let Ok(w) = self.web.cast::<ICoreWebView2_19>() {
                let mut current = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL::default();
                if w.MemoryUsageTargetLevel(&mut current).is_ok() && current != level {
                    let _ = w.SetMemoryUsageTargetLevel(level);
                }
            }
        }
    }
    pub fn focus(&self) {
        unsafe {
            let _ = self.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }
    /// Comes into the page with the Tab key.
    pub fn enter(&self, forward: bool) {
        let reason =
            if forward { COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT } else { COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS };
        unsafe {
            let _ = self.ctl.MoveFocus(reason);
        }
    }
    pub fn suspend(&self, id: u64) -> Result<()> {
        unsafe {
            self.web.cast::<ICoreWebView2_3>()?.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(
                move |_, ok| {
                    post(Event::Suspended(id, ok));
                    Ok(())
                },
            )))
        }
    }
    pub fn mute(&self) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_8>() {
            let _ = unsafe { w.SetIsMuted(true) };
        }
    }
    /// Returns the new state.
    pub fn toggle_mute(&self) -> bool {
        let Ok(w) = self.web.cast::<ICoreWebView2_8>() else { return false };
        let muted = !read_bool(|p| unsafe { w.IsMuted(p) });
        unsafe { w.SetIsMuted(muted) }.is_ok() && muted
    }
    /// Pages without a background of their own expect a white one.
    pub fn content_loading(&self) {
        if !self.has_content.replace(true) {
            self.background(255);
        }
    }
    fn background(&self, v: u8) {
        if let Ok(c) = self.ctl.cast::<ICoreWebView2Controller2>() {
            unsafe {
                let _ = c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: v, G: v, B: v });
            }
        }
    }
    /// Sets the page color scheme, and a dark background until the first content to avoid a white flash.
    pub fn theme(&self, scheme: &str, dark: bool) {
        if !self.has_content.get() {
            self.background(if dark { 32 } else { 255 });
        }
        unsafe {
            let k = match scheme {
                "light" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
                "dark" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
                _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
            };
            let _ = self
                .web
                .cast::<ICoreWebView2_13>()
                .and_then(|w| w.Profile())
                .and_then(|p| p.SetPreferredColorScheme(k));
        }
    }
    /// Follows `DARK_SITES` without loading the page again.
    pub fn refresh_darkening(&self) {
        let on = self.address().is_some_and(|u| darkens(&u));
        if self.darkened.replace(on) != on {
            darken(&self.web, on);
        }
    }
    /// Lets app pages show the site icons saved in the profile.
    fn map_icons(&self) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_3>() {
            unsafe {
                let _ = w.SetVirtualHostNameToFolderMapping(
                    w!("icons.lys"),
                    &HSTRING::from(store::profile_dir().join("icons").as_os_str()),
                    COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
                );
            }
        }
    }
    fn profile<T: Interface>(&self) -> Result<T> {
        unsafe { self.web.cast::<ICoreWebView2_13>()?.Profile()?.cast() }
    }
    /// Lys keeps the passwords itself, because the engine would give no access to them.
    pub fn autofill(&self, forms: bool) {
        if let Ok(p) = self.profile::<ICoreWebView2Profile6>() {
            unsafe {
                let _ = p.SetIsPasswordAutosaveEnabled(false);
                let _ = p.SetIsGeneralAutofillEnabled(forms);
            }
        }
    }
    /// Turns SmartScreen on or off. It stays on as long as one page of the profile asks for it.
    pub fn smartscreen(&self, on: bool) {
        unsafe {
            if let Ok(s) = self.web.Settings().and_then(|s| s.cast::<ICoreWebView2Settings8>()) {
                let _ = s.SetIsReputationCheckingRequired(on);
            }
        }
    }
    /// Whether the engine stops the trackers it knows, and their cookies, inside other sites.
    pub fn stop_trackers(&self, on: bool) {
        let wanted = if on {
            COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED
        } else {
            COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE
        };
        let mut now = COREWEBVIEW2_TRACKING_PREVENTION_LEVEL::default();
        if let Ok(p) = self.profile::<ICoreWebView2Profile3>() {
            unsafe {
                if p.PreferredTrackingPreventionLevel(&mut now).is_ok() && now != wanted {
                    let _ = p.SetPreferredTrackingPreventionLevel(wanted);
                }
            }
        }
    }
    /// Number of the main frame, which tells the pages apart in the list of processes.
    pub fn frame(&self) -> Option<u32> {
        let mut id = 0;
        unsafe { self.web.cast::<ICoreWebView2_20>().ok()?.FrameId(&mut id).ok()? };
        Some(id)
    }
    /// Posts `PermissionsRead` with the choices of every site.
    pub fn read_permissions(&self, id: u64) {
        if let Ok(p) = self.profile::<ICoreWebView2Profile4>() {
            let _ = read_permissions(&p, id);
        }
    }
    /// `None` makes the site ask again. Posts `PermissionsRead` afterwards.
    pub fn set_permission(&self, id: u64, origin: &str, kind: Permission, allow: Option<bool>) {
        let (Ok(p), Some(kind)) = (self.profile::<ICoreWebView2Profile4>(), PERMISSIONS.get(kind)) else { return };
        let profile = p.clone();
        let done = SetPermissionStateCompletedHandler::create(Box::new(move |_| read_permissions(&profile, id)));
        unsafe {
            let _ = p.SetPermissionState(kind.0, &HSTRING::from(origin), permission_state(allow), &done);
        }
    }
    fn cookies(&self, url: &str, then: impl FnOnce(ICoreWebView2CookieManager, Vec<ICoreWebView2Cookie>) + 'static) {
        let manager = unsafe { self.web.cast::<ICoreWebView2_2>().and_then(|w| w.CookieManager()) };
        let Ok(manager) = manager else { return };
        let m = manager.clone();
        let done = GetCookiesCompletedHandler::create(Box::new(move |_, list| {
            let mut n = 0;
            if let Some(list) = list {
                unsafe {
                    list.Count(&mut n)?;
                    then(m, (0..n).filter_map(|i| list.GetValueAtIndex(i).ok()).collect());
                }
            }
            Ok(())
        }));
        unsafe {
            let _ = manager.GetCookies(&HSTRING::from(url), &done);
        }
    }
    /// Posts `CookiesCounted`.
    pub fn count_cookies(&self, id: u64, url: &str) {
        self.cookies(url, move |_, v| post(Event::CookiesCounted(id, v.len())));
    }
    /// Deletes the cookies, storage and cached files of one site. Posts `SiteCleared`.
    pub fn clear_site(&self, id: u64, url: &str) {
        let web = self.web.clone();
        let origin = serde_json::json!({ "origin": store::origin(url), "storageTypes": "all" }).to_string();
        self.cookies(url, move |manager, v| unsafe {
            for c in v {
                let _ = manager.DeleteCookie(&c);
            }
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
                post(Event::SiteCleared(id));
                Ok(())
            }));
            let _ = web.CallDevToolsProtocolMethod(w!("Storage.clearDataForOrigin"), &HSTRING::from(origin), &done);
        });
    }
    pub fn run_script(&self, js: &str) {
        let done = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
        unsafe {
            let _ = self.web.ExecuteScript(&HSTRING::from(js), &done);
        }
    }
    /// Deletes the passwords saved by the engine, once Lys has them.
    pub fn forget_passwords(&self) {
        let done = ClearBrowsingDataCompletedHandler::create(Box::new(|r| {
            if r.is_ok() {
                post(Event::PasswordsMoved);
            }
            Ok(())
        }));
        if let Ok(p) = self.profile::<ICoreWebView2Profile2>() {
            unsafe {
                let _ = p.ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_PASSWORD_AUTOSAVE, &done);
            }
        }
    }
    /// Goes back to the last page before this address, or posts `NothingBefore`.
    pub fn leave_site(&self, id: u64, url: &str) {
        let name = |u: &str| u.split_once("://").map_or("", |x| x.1).trim_end_matches('/').to_string();
        let (web, site) = (self.web.clone(), name(url));
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, json| {
            let j: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            let last = j["currentIndex"].as_u64().unwrap_or(0) as usize;
            // The failed attempts to open the site are in the history too.
            let is_before = |e: &&serde_json::Value| {
                let u = e["url"].as_str().unwrap_or("");
                u.starts_with("http") && name(u) != site
            };
            let entries = j["entries"].as_array().into_iter().flatten().take(last + 1).collect::<Vec<_>>();
            let Some(entry) = entries.into_iter().rev().find(is_before) else {
                post(Event::NothingBefore(id));
                return Ok(());
            };
            let entry = HSTRING::from(serde_json::json!({ "entryId": entry["id"] }).to_string());
            unsafe { web.CallDevToolsProtocolMethod(w!("Page.navigateToHistoryEntry"), &entry, None) }
        }));
        unsafe {
            let _ = self.web.CallDevToolsProtocolMethod(w!("Page.getNavigationHistory"), w!("{}"), &done);
        }
    }
    /// Posts `IconsListed` with the icons that the page and its manifest offer.
    pub fn list_icons(&self, id: u64) {
        let web = self.web.clone();
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, page| {
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, answer| {
                post(Event::IconsListed(id, page.clone(), answer));
                Ok(())
            }));
            unsafe { web.CallDevToolsProtocolMethod(w!("Page.getAppManifest"), w!("{}"), &done) }
        }));
        unsafe {
            let _ = self.web.ExecuteScript(&HSTRING::from(crate::sharing::LIST_ICONS), &done);
        }
    }
    /// Posts `PanelWindow` with the number that extensions know this page by.
    pub fn read_window(&self, panel: u64) {
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, json| {
            let j: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            post(Event::PanelWindow(panel, j["windowId"].as_i64().unwrap_or(0)));
            Ok(())
        }));
        unsafe {
            let _ = self.web.CallDevToolsProtocolMethod(w!("Browser.getWindowForTarget"), w!("{}"), &done);
        }
    }
    /// Posts `ExtensionsRead`.
    pub fn list_extensions(&self, id: u64) {
        if let Ok(p) = self.profile::<ICoreWebView2Profile7>() {
            let _ = list_extensions(&p, id, |_| Ok(false));
        }
    }
    pub fn add_extension(&self, id: u64, folder: &std::path::Path) {
        let Ok(p) = self.profile::<ICoreWebView2Profile7>() else { return };
        let profile = p.clone();
        let done = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, _| {
            if r.is_err() {
                post(Event::ExtensionFailed(id));
            }
            list_extensions(&profile, id, |_| Ok(false))
        }));
        unsafe {
            let _ = p.AddBrowserExtension(&HSTRING::from(folder.as_os_str()), &done);
        }
    }
    /// Gives this profile the extensions in `wanted`, and takes those in `gone` away.
    pub fn match_extensions(&self, wanted: Vec<Extension>, gone: Vec<String>) {
        let Ok(p) = self.profile::<ICoreWebView2Profile7>() else { return };
        let profile = p.clone();
        let done = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
            let Some(list) = list else { return Ok(()) };
            let (mut n, mut found) = (0, HashSet::new());
            unsafe {
                list.Count(&mut n)?;
                for i in 0..n {
                    let e = list.GetValueAtIndex(i)?;
                    let id = read_string(|p| e.Id(p));
                    if gone.contains(&id) {
                        e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(()))))?;
                        continue;
                    }
                    if let Some(x) = wanted.iter().find(|x| x.id == id) {
                        if x.enabled != read_bool(|p| e.IsEnabled(p)) {
                            let done = BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(())));
                            e.Enable(x.enabled, &done)?;
                        }
                    }
                    found.insert(id);
                }
                for x in wanted.iter().filter(|x| x.enabled && !found.contains(&x.id)) {
                    let done = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(|_, _| Ok(())));
                    profile.AddBrowserExtension(&HSTRING::from(extensions::folder(&x.id).as_os_str()), &done)?;
                }
            }
            Ok(())
        }));
        unsafe {
            let _ = p.GetBrowserExtensions(&done);
        }
    }
    /// Switches an extension on or off, or removes it.
    pub fn change_extension(&self, id: u64, extension: String, enable: Option<bool>) {
        let Ok(p) = self.profile::<ICoreWebView2Profile7>() else { return };
        let profile = p.clone();
        let change = move |e: &ICoreWebView2BrowserExtension| unsafe {
            if read_string(|p| e.Id(p)) != extension {
                return Ok(false);
            }
            let p = profile.clone();
            match enable {
                Some(on) => e.Enable(
                    on,
                    &BrowserExtensionEnableCompletedHandler::create(Box::new(move |_| {
                        list_extensions(&p, id, |_| Ok(false))
                    })),
                )?,
                None => {
                    let extension = extension.clone();
                    e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                        extensions::delete(&extension);
                        list_extensions(&p, id, |_| Ok(false))
                    })))?
                }
            }
            Ok(true)
        };
        let _ = list_extensions(&p, id, change);
    }
    /// Moves the page to another window.
    pub fn set_parent(&self, parent: HWND) {
        unsafe {
            let _ = self.ctl.SetParentWindow(parent);
            let _ = self.ctl.NotifyParentWindowPositionChanged();
        }
    }
    pub fn download_folder(&self) -> String {
        let Ok(p) = self.profile::<ICoreWebView2Profile>() else { return String::new() };
        read_string(|s| unsafe { p.DefaultDownloadFolderPath(s) })
    }
    /// The engine remembers the folder in its own profile.
    pub fn set_download_folder(&self, path: &str) {
        if let Ok(p) = self.profile::<ICoreWebView2Profile>() {
            unsafe {
                let _ = p.SetDefaultDownloadFolderPath(&HSTRING::from(path));
            }
        }
    }
    /// Clears what the engine keeps since the given time, zero meaning everything. Posts `DataCleared`.
    pub fn clear_data(&self, id: u64, since: u64, history: bool, cookies: bool, cache: bool) -> Result<()> {
        let mut kinds = 0;
        if history {
            kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY.0;
        }
        if cookies {
            kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE.0;
        }
        if cache {
            kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0;
        }
        let kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(kinds);
        let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |r| {
            if r.is_ok() {
                post(Event::DataCleared(id));
            }
            Ok(())
        }));
        let p = self.profile::<ICoreWebView2Profile2>()?;
        unsafe {
            if since == 0 {
                p.ClearBrowsingData(kinds, &done)
            } else {
                p.ClearBrowsingDataInTimeRange(kinds, since as f64, store::now() as f64 + 1.0, &done)
            }
        }
    }
    pub fn adopt(&self, g: &ICoreWebView2NewWindowRequestedEventArgs, d: &ICoreWebView2Deferral) -> Result<()> {
        unsafe {
            let r = g.SetNewWindow(&self.web);
            d.Complete()?;
            r.map_err(|_| E_FAIL.into())
        }
    }
}

/// A free name in this folder for a file that the engine wanted to put elsewhere.
fn path_in(folder: &str, usual: &str) -> Option<PathBuf> {
    let (folder, usual) = (Path::new(folder), Path::new(usual));
    if folder.as_os_str().is_empty() || !folder.is_dir() {
        return None;
    }
    let path = folder.join(usual.file_name()?);
    let (stem, end) = (usual.file_stem()?.to_string_lossy(), usual.extension());
    let end = end.map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    let others = (1..1000).map(|n| folder.join(format!("{stem} ({n}){end}")));
    std::iter::once(path).chain(others).find(|p| !p.exists())
}
fn is_alt_down() -> bool {
    // Tests cannot press a real key.
    #[cfg(debug_assertions)]
    if std::env::var_os("LYS_TEST_ALT").is_some() {
        return true;
    }
    unsafe { GetAsyncKeyState(VK_MENU.0 as i32) < 0 }
}
/// `nav-media` is followed by the sum of what the page uses.
fn media_changed(id: u64, frame: u32, message: &str) {
    if let Some(uses) = message.strip_prefix("nav-media").and_then(|x| x.parse().ok()) {
        post(Event::MediaChanged(id, frame, uses));
    }
}
/// Links are pressed in frames too, and in the frames inside them.
fn follow_presses(frame: &ICoreWebView2Frame, guard: &Rc<Guard>) -> Result<()> {
    let (a, inside, mut j) = (guard.clone(), guard.clone(), 0i64);
    unsafe {
        frame.cast::<ICoreWebView2Frame2>()?.add_WebMessageReceived(
            &FrameWebMessageReceivedEventHandler::create(Box::new(move |_, g| {
                let m = g.map_or(String::new(), |g| read_string(|p| g.TryGetWebMessageAsString(p)));
                a.hears_press(&m);
                Ok(())
            })),
            &mut j,
        )?;
        frame.cast::<ICoreWebView2Frame7>()?.add_FrameCreated(
            &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, g| {
                g.map_or(Ok(()), |g| follow_presses(&g.Frame()?, &inside))
            })),
            &mut j,
        )
    }
}
/// Calls often run in a frame of the page.
fn follow_frame(id: u64, frame: &ICoreWebView2Frame, guard: &Rc<Guard>) -> Result<()> {
    let (mut number, mut j) = (0, 0i64);
    let (a, url) = (guard.clone(), Rc::new(RefCell::new(String::new())));
    let seen = url.clone();
    unsafe {
        let f = frame.cast::<ICoreWebView2Frame2>()?;
        f.add_NavigationStarting(
            &FrameNavigationStartingEventHandler::create(Box::new(move |_, g| {
                *seen.borrow_mut() = g.map_or(String::new(), |g| read_string(|p| g.Uri(p)));
                Ok(())
            })),
            &mut j,
        )?;
        // The engine may have received the scripts too late for this frame.
        f.add_ContentLoading(
            &FrameContentLoadingEventHandler::create(Box::new(move |f, _| {
                let Some(f) = f.and_then(|f| f.cast::<ICoreWebView2Frame2>().ok()) else { return Ok(()) };
                if let Some(l) = a.look_of_frame(&url.borrow()) {
                    f.ExecuteScript(&HSTRING::from(once(&l.number.to_string(), &l.script)), None)?;
                }
                PRIVACY.with_borrow(|p| {
                    let script = once(&format!("p{}", p.version), &p.script);
                    if p.script.is_empty() { Ok(()) } else { f.ExecuteScript(&HSTRING::from(script), None) }
                })
            })),
            &mut j,
        )?;
        frame.cast::<ICoreWebView2Frame5>()?.FrameId(&mut number)?;
        frame.cast::<ICoreWebView2Frame2>()?.add_WebMessageReceived(
            &FrameWebMessageReceivedEventHandler::create(Box::new(move |f, g| {
                let Some(g) = g else { return Ok(()) };
                let m = read_string(|p| g.TryGetWebMessageAsString(p));
                if let Some(css) = hide_names(&read_string(|p| g.Source(p)), &m) {
                    return f.map_or(Ok(()), |f| f.cast::<ICoreWebView2Frame2>()?.PostWebMessageAsString(&css));
                }
                media_changed(id, number, &m);
                Ok(())
            })),
            &mut j,
        )?;
        frame.add_Destroyed(
            &FrameDestroyedEventHandler::create(Box::new(move |_, _| {
                post(Event::MediaChanged(id, number, 0));
                Ok(())
            })),
            &mut j,
        )
    }
}
fn read_permissions(p: &ICoreWebView2Profile4, id: u64) -> Result<()> {
    let done = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, list| {
        let Some(list) = list else { return Ok(()) };
        let (mut n, mut v) = (0, vec![]);
        unsafe {
            list.Count(&mut n)?;
            for i in 0..n {
                let s = list.GetValueAtIndex(i)?;
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                let mut state = COREWEBVIEW2_PERMISSION_STATE::default();
                s.PermissionKind(&mut kind)?;
                s.PermissionState(&mut state)?;
                let origin = read_string(|p| s.PermissionOrigin(p));
                if let Some(kind) = PERMISSIONS.iter().position(|p| p.0 == kind) {
                    let allowed = state == COREWEBVIEW2_PERMISSION_STATE_ALLOW;
                    v.push(SavedPermission { origin: origin.trim_end_matches('/').into(), kind, allowed });
                }
            }
        }
        post(Event::PermissionsRead(id, v));
        Ok(())
    }));
    unsafe { p.GetNonDefaultPermissionSettings(&done) }
}
/// Goes through the extensions. Unless `change` acted on one of them, posts `ExtensionsRead`.
fn list_extensions(
    p: &ICoreWebView2Profile7,
    id: u64,
    change: impl Fn(&ICoreWebView2BrowserExtension) -> Result<bool> + 'static,
) -> Result<()> {
    let done = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
        let Some(list) = list else { return Ok(()) };
        let (mut n, mut v) = (0, vec![]);
        unsafe {
            list.Count(&mut n)?;
            for i in 0..n {
                let e = list.GetValueAtIndex(i)?;
                if change(&e)? {
                    return Ok(());
                }
                let (extension, name) = (read_string(|p| e.Id(p)), read_string(|p| e.Name(p)));
                // The engine lists its own parts too, which have no folder in Lys.
                if extensions::is_installed(&extension) {
                    v.push(Extension { id: extension, name, enabled: read_bool(|p| e.IsEnabled(p)), pinned: false });
                }
            }
        }
        post(Event::ExtensionsRead(id, v));
        Ok(())
    }));
    unsafe { p.GetBrowserExtensions(&done) }
}

/// Posts `DownloadChanged` when the state changes, and a few times per second while data comes in.
pub fn watch_download(o: &ICoreWebView2DownloadOperation, id: u64) -> Result<()> {
    let mut j = 0;
    let last = Cell::new(Instant::now());
    unsafe {
        o.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |_, _| {
                post(Event::DownloadChanged(id));
                Ok(())
            })),
            &mut j,
        )?;
        o.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
                if last.get().elapsed() > Duration::from_millis(250) {
                    last.set(Instant::now());
                    post(Event::DownloadChanged(id));
                }
                Ok(())
            })),
            &mut j,
        )
    }
}
pub fn cancel_download(o: &ICoreWebView2DownloadOperation) {
    unsafe {
        let _ = o.Cancel();
    }
}
pub fn pause_download(o: &ICoreWebView2DownloadOperation, pause: bool) {
    unsafe {
        let _ = if pause { o.Pause() } else { o.Resume() };
    }
}
pub fn engine_version(env: &ICoreWebView2Environment) -> String {
    read_string(|p| unsafe { env.BrowserVersionString(p) })
}
/// Copies path, size and state from the engine.
pub fn read_download(o: &ICoreWebView2DownloadOperation, d: &mut SavedDownload) {
    let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
    let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
    unsafe {
        let _ = o.BytesReceived(&mut d.received);
        let _ = o.TotalBytesToReceive(&mut d.total);
        let _ = o.State(&mut state);
        let _ = o.InterruptReason(&mut reason);
    }
    d.path = read_string(|p| unsafe { o.ResultFilePath(p) });
    if d.url.is_empty() {
        let url = read_string(|p| unsafe { o.Uri(p) });
        if url.starts_with("http") {
            d.url = url;
        }
    }
    d.state = match state {
        COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS => DownloadState::Running,
        COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => DownloadState::Done,
        _ if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => DownloadState::Paused,
        _ => DownloadState::Stopped,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    const LINK: &str = "https://b.example/x";

    #[test]
    fn believes_only_its_own_script_about_presses() {
        let guard = Guard::with_key();
        let key = guard.key.clone().unwrap();
        assert_eq!(key.len(), 32);
        assert_ne!(Some(&key), Guard::with_key().key.as_ref());
        // What a script of the site can send. None of it is a press, nor any other message.
        for forged in [LINK.into(), format!("{}{LINK}", "0".repeat(32)), format!("{}{LINK}", &key[..31]), "".into()] {
            assert!(guard.hears_press(&format!("nav-link{forged}")));
            assert!(guard.pressed().is_empty() && !guard.takes_press(LINK), "{forged}");
        }
        assert!(!guard.hears_press("nav-login"));
        guard.hears_press(&format!("nav-link{key}"));
        guard.hears_press(&format!("nav-link{key}{LINK}"));
        assert!(guard.pressed().is_empty());
        assert!(guard.hears_press(&format!("nav-link{key}1{LINK}")));
        assert_eq!(guard.pressed(), LINK);
        // A forged message does not replace the real press either.
        guard.hears_press("nav-linkhttps://ad.example/");
        assert!(!guard.takes_press("https://ad.example/"));
        assert!(guard.takes_press(LINK) && !guard.takes_press(LINK));
        // Without a key, nothing is believed.
        let none = Guard::default();
        none.hears_press(&format!("nav-link1{LINK}"));
        assert!(!none.takes_press(LINK));
    }
    #[test]
    fn opens_a_link_once_for_each_press() {
        let guard = Guard::with_key();
        let key = guard.key.clone().unwrap();
        let hears = |starts: u8, link: &str| guard.hears_press(&format!("nav-link{key}{starts}{link}"));
        hears(1, LINK);
        hears(0, LINK);
        assert!(guard.takes_press(LINK));
        // The end of the same click, even if the site has changed the link.
        hears(0, LINK);
        assert!(!guard.takes_press(LINK));
        hears(0, "https://ad.example/");
        assert!(!guard.takes_press("https://ad.example/"));
        // A new press on the same link.
        hears(1, LINK);
        assert!(guard.takes_press(LINK));
        // A click that nothing announced, long after the last press.
        guard.pressed.borrow_mut().as_mut().unwrap().1 -= PRESS;
        hears(0, LINK);
        assert!(guard.takes_press(LINK));
    }
    #[test]
    fn forgets_a_press_after_a_while() {
        let guard = Guard::with_key();
        guard.press(LINK);
        let age = |by| guard.pressed.borrow_mut().as_mut().unwrap().1 -= by;
        age(PRESS / 2);
        assert_eq!(guard.pressed(), LINK);
        age(PRESS / 2);
        assert!(guard.pressed().is_empty() && !guard.takes_press(LINK));
    }
}
