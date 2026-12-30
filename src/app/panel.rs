//! Extensions: their buttons, the window that a button opens, and adding one from the Chrome Web Store.
use super::popups::{Item, Target};
use super::*;
use crate::{extensions, import};

/// Sizes that other browsers allow.
const MAX_PANEL: (f32, f32) = (800.0, 600.0);
const MIN_PANEL: f32 = 25.0;

/// The window of an extension. It has a page of its own, closed with it.
pub(super) struct Panel {
    /// Stands for a tab id in the events of the page.
    pub id: u64,
    pub extension: String,
    page: Option<Page>,
    controller: Option<ICoreWebView2Controller>,
    /// What the extension calls the window of the active tab, zero for none.
    window: Option<i64>,
    /// The same tab, described for the scripts of the page.
    tab: String,
    shown: bool,
    /// Tab that the page is opening. The page must stay until the engine has created it.
    opening: Option<u64>,
    renewal: Renewal,
}

/// The engine keeps the worker that an extension had in an earlier version of Lys until it loads the extension again.
#[derive(Clone, Copy, PartialEq)]
enum Renewal {
    None,
    Running,
    Done,
}

/// An extension of the Chrome Web Store that the user wants.
pub(super) enum Install {
    Loading(String),
    Ready(Pending),
    Failed(&'static str),
}

impl App {
    /// First page of a window that is not private: the profile of the engine can be read from here.
    pub(super) fn first_page(&mut self, id: u64) {
        let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) else { return };
        if std::mem::take(&mut self.data.engine_passwords_read) {
            p.forget_passwords();
        }
        if !std::mem::replace(&mut self.data.extensions_listed, true) && extensions::any() {
            p.list_extensions(id);
        }
    }

    // Window of an extension
    pub(super) fn open_extension(&mut self, i: usize) {
        let Some(extension) = self.data.extensions.get(i).map(|x| x.id.clone()) else { return };
        // Pressing the button already closed the window, which must not open again on release.
        let closed = self.panel_closed.take();
        if closed.is_some_and(|(x, at)| x == extension && at.elapsed() < Duration::from_millis(300)) {
            return;
        }
        self.close_panel();
        if let Some(id) = self.side_of(&extension) {
            return self.end_panel_page(id);
        }
        if !extensions::has_button(&extension) {
            return self.open_options(i);
        }
        let Some(env) = self.data.env.clone() else { return };
        let profile = self.active_tab().map_or(Profile::Shared, |o| self.profile_of(o));
        let id = self.data.next_id;
        self.data.next_id += 1;
        if engine::create_controller(&env, self.panel_hwnd, id, &profile).is_err() {
            return;
        }
        let page = self.active_tab().and_then(Tab::page);
        if let Some(p) = page {
            p.read_window(id);
        }
        let window = page.is_none().then_some(0);
        self.panel = Some(Panel {
            id,
            extension,
            page: None,
            controller: None,
            window,
            tab: String::new(),
            shown: false,
            opening: None,
            renewal: Renewal::None,
        });
    }
    pub(super) fn open_options(&mut self, i: usize) {
        match self.data.extensions.get(i).and_then(|x| extensions::options(&x.id)) {
            Some(url) => self.open_tab(&url),
            None => self.open_settings("extensions"),
        }
    }
    pub(super) fn panel_ready(&mut self, c: Option<ICoreWebView2Controller>) {
        match (&mut self.panel, c) {
            (Some(p), Some(c)) => p.controller = Some(c),
            _ => self.panel = None,
        }
        self.start_panel();
    }
    pub(super) fn panel_window(&mut self, id: u64, window: i64) {
        if let Some(p) = self.panel.as_mut().filter(|p| p.id == id) {
            p.window = Some(window);
        }
        self.start_panel();
    }
    /// Loads the page, once the engine is ready and the active tab is known.
    fn start_panel(&mut self) {
        let (url, title) = self
            .active_tab()
            .map_or(Default::default(), |o| (if o.is_site() { o.url.clone() } else { String::new() }, o.name()));
        let (scheme, dark, k) = (self.color_scheme(), self.dark(), self.dpi / 96.0);
        let Some(p) = &mut self.panel else { return };
        let Some(window) = p.window else { return };
        let Some(c) = p.controller.take() else { return };
        let tab = serde_json::json!({ "window": window, "url": url, "title": title });
        p.tab = tab.to_string();
        let url = extensions::open_page(&p.extension);
        let script = extensions::panel_script(&p.tab);
        match Page::for_extension(c, p.id, &p.extension, &script, &url) {
            Ok(page) => {
                page.theme(&scheme, dark);
                let bounds = RECT { left: 0, top: 0, right: (320.0 * k) as i32, bottom: (200.0 * k) as i32 };
                unsafe {
                    let _ = page.ctl.SetBounds(bounds);
                }
                page.visible(true);
                p.page = Some(page);
            }
            Err(_) => self.panel = None,
        }
    }
    pub(super) fn panel_message(&mut self, id: u64, m: &str) {
        if self.is_in_panel(id) {
            return self.side_message(id, m);
        }
        if !self.panel.as_ref().is_some_and(|p| p.id == id && p.opening.is_none()) {
            return;
        }
        if self.panel.as_ref().is_some_and(|p| p.renewal == Renewal::Running) {
            if m == "renewed" {
                self.open_renewed();
            }
        } else if m == "again" {
            self.renew_panel();
        } else if m == "close" {
            self.close_panel();
        } else if let Some(page) = m.strip_prefix("side") {
            self.panel_to_side(page);
        } else if let Some(url) = m.strip_prefix("open") {
            self.close_panel();
            if url.starts_with("http") {
                self.open_tab(url);
            }
        } else if let Some(url) = m.strip_prefix("show") {
            self.close_panel();
            if let Some(id) = self.tabs.iter().find(|o| o.url == url).map(|o| o.id) {
                self.select(id);
            }
        } else if let Some((w, h)) = m.strip_prefix("size").and_then(|x| x.split_once('x')) {
            if let (Ok(w), Ok(h)) = (w.parse(), h.parse()) {
                self.size_panel(w, h);
            }
        }
    }
    fn renew_panel(&mut self) {
        match self.panel.as_mut().filter(|p| p.renewal == Renewal::None) {
            Some(Panel { id, extension, page: Some(page), renewal, .. }) => {
                *renewal = Renewal::Running;
                page.renew_extension(*id, extension);
            }
            _ => self.close_panel(),
        }
    }
    fn open_renewed(&mut self) {
        let Some(extension) = self.panel.as_ref().map(|p| p.extension.clone()) else { return };
        self.close_panel();
        self.panel_closed = None;
        if let Some(i) = self.data.extensions.iter().position(|x| x.id == extension) {
            self.open_extension(i);
        }
        if let Some(p) = &mut self.panel {
            p.renewal = Renewal::Done;
        }
    }
    /// The extension wants its side panel rather than a window.
    fn panel_to_side(&mut self, page: &str) {
        let Some((extension, tab)) = self.panel.as_ref().map(|p| (p.extension.clone(), p.tab.clone())) else { return };
        self.close_panel();
        if page == "none" {
            return self.say("\u{E774}", "extension_needs_site", vec![]);
        }
        let Some((own, url)) = extensions::side_page(&extension, page) else { return };
        let name = self.data.extensions.iter().find(|x| x.id == extension).map_or(String::new(), |x| x.name.clone());
        let script = extensions::side_script(if own { &tab } else { "null" });
        let tab = Some(self.active).filter(|_| own);
        self.open_side(url, name, Side { extension, script, tab, waits: false });
    }
    fn size_panel(&mut self, w: f32, h: f32) {
        let (w, h) = (w.clamp(MIN_PANEL, MAX_PANEL.0), h.clamp(MIN_PANEL, MAX_PANEL.1));
        let Some((extension, shown)) = self.panel.as_ref().map(|p| (&p.extension, p.shown)) else { return };
        let button = self.data.extensions.iter().position(|x| x.id == *extension).map(Zone::Extension);
        let Some(a) = button.and_then(|z| self.zone_rect(z)).or_else(|| self.zone_rect(Zone::MoreExtensions)) else {
            return self.close_panel();
        };
        let size = window::place_panel(self, r((a.right - w).max(8.0), a.bottom + 4.0, w, h));
        let Some(p) = &mut self.panel else { return };
        p.shown = true;
        if let Some(page) = &p.page {
            unsafe {
                let _ = page.ctl.SetBounds(RECT { left: 0, top: 0, right: size.0, bottom: size.1 });
            }
            if !shown {
                window::show_panel(self.panel_hwnd);
                page.focus();
            }
        }
    }
    pub(super) fn is_panel_of(&self, i: usize) -> bool {
        let Some(x) = self.data.extensions.get(i) else { return false };
        let open = self.panel.as_ref().filter(|p| p.opening.is_none());
        open.is_some_and(|p| p.extension == x.id) || self.side_of(&x.id).is_some()
    }
    pub(super) fn close_panel(&mut self) {
        let Some(p) = self.panel.take() else { return };
        window::hide(self.panel_hwnd);
        self.panel_closed = Some((p.extension.clone(), Instant::now()));
        if p.opening.is_some() {
            self.panel = Some(p);
        }
    }
    /// The page of an extension opens a tab.
    pub(super) fn panel_opens(&mut self, opener: u64, tab: u64) {
        if let Some(p) = self.panel.as_mut().filter(|p| p.id == opener) {
            p.opening = Some(tab);
            self.close_panel();
        }
    }
    pub(super) fn panel_replaced(&mut self, tab: u64) {
        if self.panel.as_ref().is_some_and(|p| p.opening == Some(tab)) {
            self.panel = None;
        }
    }

    // List
    pub(super) fn extensions_read(&mut self, mut v: Vec<Extension>) {
        for x in &mut v {
            x.pinned = self.data.extensions.iter().any(|y| y.id == x.id && y.pinned);
        }
        // Buttons keep their place.
        v.sort_by_key(|x| self.data.extensions.iter().position(|y| y.id == x.id).unwrap_or(usize::MAX));
        if v != self.data.extensions {
            extensions::save(&v);
            let before = std::mem::replace(&mut self.data.extensions, v);
            let gone = |x: &Extension| !self.data.extensions.iter().any(|y| y.id == x.id);
            let gone: Vec<_> = before.into_iter().filter(gone).map(|x| x.id).collect();
            self.data.matched.clear();
            self.match_extensions(&gone);
            self.icon_cache.clear();
            self.data.changed.extensions = true;
        }
        let on: HashSet<_> = self.data.extensions.iter().filter(|x| x.enabled).map(|x| x.id.clone()).collect();
        self.drop_sides(|s| !on.contains(&s.extension));
        self.send_extensions();
        if let Some((tab, extension)) = self.removed.take() {
            let gone = !self.data.extensions.iter().any(|x| x.id == extension);
            self.tell_tab(tab, if gone { "nav-extension-gone" } else { "nav-extension-kept" });
        }
        if std::mem::take(&mut self.just_added) && self.zone_rect(Zone::MoreExtensions).is_some() {
            self.open_popover(PopoverKind::Extensions);
        }
    }
    pub(super) fn pin_extension(&mut self, i: usize) {
        let Some(x) = self.data.extensions.get_mut(i) else { return };
        x.pinned = !x.pinned;
        extensions::save(&self.data.extensions);
        self.data.changed.extensions = true;
        self.send_extensions();
        self.layout();
    }
    pub(super) fn tell_tab(&self, tab: u64, text: &str) {
        if let Some(p) = self.index_of(tab).and_then(|i| self.tabs[i].page()) {
            p.tell(text);
        }
    }
    pub(super) fn send_extensions(&self) {
        let describe = |x: &Extension| {
            serde_json::json!({
                "id": x.id, "name": x.name, "enabled": x.enabled, "pinned": x.pinned, "page": extensions::options(&x.id).is_some(),
                "version": extensions::version(&x.id), "source": extensions::source(&x.id), "asks": extensions::new_access(&x.id).map(|v| access_texts(&v)),
            })
        };
        for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
            self.send(o.id, "extensions", self.data.extensions.iter().map(describe).collect());
        }
    }
    pub(super) fn extension_failed(&mut self, id: u64) {
        self.just_added = false;
        if let Some((tab, _)) = self.removed.take() {
            self.tell_tab(tab, "nav-extension-kept");
        }
        if self.index_of(id).is_some_and(|i| self.tabs[i].url == SETTINGS_URL) {
            self.send(id, "extension_failed", true.into());
        } else {
            self.show_install(Install::Failed("extension_failed"));
        }
    }
    /// Messages of the extensions section of the settings. Returns whether it was one of them.
    pub(super) fn extension_message(&mut self, id: u64, key: &str, v: &serde_json::Value) -> bool {
        let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) else { return false };
        let extension = v["id"].as_str().unwrap_or("").to_string();
        let language = i18n::engine_tag(&self.data.settings.language);
        let found = || {
            let sources = import::sources();
            extensions::found(sources.iter().map(|s| (s.browser, s.dir.as_path())), &language)
        };
        match key {
            "extensions" => p.list_extensions(id),
            "extension_store" => self.open_tab(extensions::STORE_URL),
            "find_extensions" => self.send(id, "found_extensions", serde_json::json!(found())),
            "add_extension" => match found().iter().find(|f| f.id == extension).and_then(extensions::copy) {
                Some(folder) => p.add_extension(id, &folder),
                None => self.send(id, "extension_failed", true.into()),
            },
            "pin_extension" => {
                if let Some(i) = self.data.extensions.iter().position(|x| x.id == extension) {
                    self.pin_extension(i);
                }
            }
            "enable_extension" => p.change_extension(id, extension, v["on"].as_bool()),
            "remove_extension" => p.change_extension(id, extension, None),
            "allow_update" => {
                extensions::allow_update(&extension);
                self.send_extensions();
            }
            "load_extension" => window::pick_extension(self.hwnd),
            "reload_extension" => {
                if let Some(folder) = extensions::source(&extension) {
                    self.load_extension(id, folder);
                }
            }
            "accept_extension" => self.accept_loaded(id),
            "refuse_extension" => {
                if let Some(pending) = self.loaded.take() {
                    extensions::refuse(&pending);
                }
            }
            "open_extension" => {
                if let Some(url) = extensions::options(&extension) {
                    self.open_tab(&url);
                }
            }
            _ => return false,
        }
        true
    }

    // Extensions of the user
    pub(super) fn load_extension(&self, tab: u64, folder: String) {
        window::load_extension(tab, folder, i18n::engine_tag(&self.data.settings.language));
    }
    pub(super) fn extension_loaded(&mut self, tab: u64, r: Result<Pending, &'static str>) {
        match r {
            Err(text) => self.send(tab, "extension_failed", text.into()),
            // Nothing to ask when it is loaded again and wants nothing more.
            Ok(pending) if extensions::source(&pending.id).is_some() && extensions::is_allowed(&pending) => {
                self.loaded = Some(pending);
                self.accept_loaded(tab);
                self.send(tab, "extension_reloaded", true.into());
            }
            Ok(pending) => {
                let o = serde_json::json!({ "name": pending.name, "access": access_texts(&pending.access) });
                self.loaded = Some(pending);
                self.send(tab, "extension_loaded", o);
            }
        }
    }
    fn accept_loaded(&mut self, tab: u64) {
        let Some(pending) = self.loaded.take() else { return };
        match extensions::accept(&pending) {
            Some(folder) => self.with_profile(Profile::Shared, move |p| p.add_extension(tab, &folder)),
            None => self.send(tab, "extension_failed", true.into()),
        }
    }

    // Chrome Web Store
    /// Extension shown by the store in the active tab, unless Lys has it already.
    pub(super) fn extension_on_sale(&self) -> Option<&str> {
        let id = extensions::id_in_store(&self.active_tab().filter(|o| !self.private && !o.themes)?.url)?;
        (!self.data.extensions.iter().any(|x| x.id == id)).then_some(id)
    }
    pub(super) fn install_label(&self) -> String {
        let loading = matches!(&self.install, Some(Install::Loading(x)) if self.extension_on_sale() == Some(x));
        t(if loading { "extension_loading" } else { "extension_add" })
    }
    pub(super) fn get_extension(&mut self) {
        let (Some(id), Some(env)) = (self.extension_on_sale().map(String::from), &self.data.env) else { return };
        match &self.install {
            Some(Install::Loading(x)) if *x == id => return,
            Some(Install::Ready(p)) if p.id == id => return self.toggle_popover(PopoverKind::Install),
            _ => {}
        }
        let language = i18n::engine_tag(&self.data.settings.language);
        window::download_extension(self.active, id.clone(), engine::engine_version(env), language);
        self.install = Some(Install::Loading(id));
    }
    pub(super) fn themes_shown(&mut self, tab: u64, on: bool) {
        let logo = include_str!("../../assets/lys.svg");
        let space = &self.data.spaces[self.current_space];
        let o = serde_json::json!({
            "title": t("themes_title"), "text": t("themes_text"), "back": t("themes_back"), "logo": logo,
            "hue": space.hue, "intensity": space.intensity, "dark": self.dark(),
            "language": i18n::engine_tag(&self.data.settings.language),
        });
        let Some(x) = self.tab_mut(tab) else { return };
        x.themes = on;
        if let Some(p) = x.page().filter(|_| on) {
            p.run_script(&format!("{}({o})", crate::webtools::script(include_str!("../../pages/themes.js"))));
        }
    }
    pub(super) fn extension_unwanted(&mut self, tab: u64, extension: String) {
        let name = self.data.extensions.iter().find(|x| x.id == extension).map(|x| x.name.clone());
        let Some(name) = name.filter(|_| tab == self.active && !self.private) else {
            return self.tell_tab(tab, "nav-extension-kept");
        };
        let remove = |a: &mut App| {
            let Some((tab, extension)) = a.removing.take() else { return };
            let Some(p) = a.index_of(tab).and_then(|i| a.tabs[i].page()) else { return };
            p.change_extension(tab, extension.clone(), None);
            a.removed = Some((tab, extension));
        };
        self.removing = Some((tab, extension));
        let v = vec![
            Item::info("\u{EA86}", t("extension_remove_ask").replace("{0}", &name), ""),
            Item::separator(),
            Item::new("\u{E74D}", t("remove"), "", Target::Call(Box::new(remove))),
            Item::new("\u{E711}", t("cancel"), "", Target::Call(Box::new(|_| ()))),
        ];
        self.show_items(PopoverKind::Question, v);
    }
    pub(super) fn extension_wanted(&mut self, tab: u64) {
        if tab != self.active {
            return;
        }
        if self.private {
            self.show_install(Install::Failed("extension_private"));
        } else if self.extension_on_sale().is_some() {
            self.get_extension();
        } else {
            // Lys has it already.
            self.open_settings("extensions");
        }
    }
    pub(super) fn extension_received(&mut self, r: Result<Pending, &'static str>) {
        self.show_install(r.map_or_else(Install::Failed, Install::Ready));
    }
    fn show_install(&mut self, state: Install) {
        // The user may have moved on to another extension.
        let current = !matches!(&state, Install::Ready(p) if self.extension_on_sale() != Some(&p.id));
        self.install = Some(state);
        if current {
            self.open_popover(PopoverKind::Install);
        }
    }
    pub(super) fn add_extension(&mut self) {
        let Some(Install::Ready(pending)) = self.install.take() else { return };
        let tab = self.active;
        match extensions::accept(&pending) {
            Some(folder) => {
                self.just_added = true;
                self.with_profile(Profile::Shared, move |p| p.add_extension(tab, &folder))
            }
            None => self.show_install(Install::Failed("extension_failed")),
        }
    }
    pub(super) fn refuse_extension(&mut self) {
        if let Some(Install::Ready(pending)) = self.install.take() {
            extensions::refuse(&pending);
        }
    }
}

/// One sentence for each thing that an extension can do.
pub(super) fn access_texts(v: &[extensions::Access]) -> Vec<String> {
    let sites: Vec<_> = v.iter().filter(|a| !a.1.is_empty()).map(|a| a.1.as_str()).collect();
    let named = sites.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    let named = if sites.len() > 3 { format!("{named} +{}", sites.len() - 3) } else { named };
    let mut texts = if sites.is_empty() { vec![] } else { vec![t("access_site").replace("{0}", &named)] };
    texts.extend(v.iter().filter(|a| a.1.is_empty()).map(|a| t(a.0)));
    if texts.is_empty() {
        texts.push(t("access_none"));
    }
    texts
}
