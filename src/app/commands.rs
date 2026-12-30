//! What the address bar can do besides opening pages: menu entries, spaces and settings.
use super::{actions::MenuEntry, *};
use crate::links::fold;

/// Switched from the address bar, by name in `Settings` and title.
const SWITCHES: [(&str, &str); 22] = [
    ("backups", "auto_backup"),
    ("local_toolbar", "local_toolbar"),
    ("ask_download", "ask_download"),
    ("notify_download", "notify_download"),
    ("blocker", "blocker"),
    ("block_cookie_notices", "block_cookie_notices"),
    ("block_annoyances", "block_annoyances"),
    ("clean_links", "clean_links"),
    ("gpc", "gpc"),
    ("fingerprint", "fingerprint"),
    ("force_dark", "force_dark"),
    ("suggestions", "suggestions"),
    ("recent_order", "recent_order"),
    ("tab_previews", "tab_previews"),
    ("small_window", "small_window"),
    ("show_frequent", "show_frequent"),
    ("single_toolbar", "single_toolbar"),
    ("transparent", "transparent"),
    ("autofill", "autofill"),
    ("auto_float", "auto_float"),
    ("block_autoplay", "block_autoplay"),
    ("update_extensions", "extension_updates"),
];
/// Settings that need more than a switch, or that should not change by accident. The settings page opens on them.
const SETTINGS: [&str; 68] = [
    "account",
    "profiles",
    "restore",
    "report",
    "startup",
    "home_page",
    "search_engine",
    "engines",
    "language",
    "theme",
    "tabs_position",
    "sidebar_side",
    "compact",
    "text_size",
    "name",
    "icon",
    "hue",
    "intensity",
    "theme_colors",
    "grain",
    "space_separate",
    "space_search",
    "own_favorites",
    "space_folder",
    "space_lock",
    "space_sites",
    "toolbar_buttons",
    "web_panels",
    "clear_data",
    "https_only",
    "smartscreen",
    "export_data",
    "erase_data",
    "allowed_sites",
    "block_popups",
    "block_languages",
    "block_lists",
    "own_rules",
    "hidden_elements",
    "other_cookies",
    "clear_on_close",
    "dns",
    "proxy",
    "awake_sites",
    "memory_saver",
    "battery_saver",
    "passwords",
    "passwords_file",
    "permissions",
    "extensions",
    "extension_dev",
    "spelling",
    "zooms",
    "site_apps",
    "translate_languages",
    "home_background",
    "home_shortcuts",
    "close_after",
    "sleep_after",
    "unload_after",
    "download_folder",
    "open_types",
    "import_title",
    "shortcuts",
    "welcome_again",
    "data_folder",
    "reset",
    "version",
];

pub(super) struct Found {
    pub icon: &'static str,
    pub title: String,
    pub detail: String,
    pub action: Action,
}

impl App {
    /// Commands whose name has every word of `q`, the closest ones first.
    pub(super) fn find_commands(&self, q: &str) -> Vec<Found> {
        let q = fold(q);
        let words: Vec<&str> = q.split_whitespace().collect();
        if words.is_empty() {
            return vec![];
        }
        let mut found: Vec<(usize, Found)> = vec![];
        let mut add = |icon, title: String, detail: String, action| {
            let name = fold(&title);
            let known = |x: &(usize, Found)| x.1.action == action;
            if !words.iter().all(|w| name.contains(w)) || found.iter().any(known) {
                return;
            }
            let starts = |w: &&str| name.split(|c: char| !c.is_alphanumeric()).any(|x| x.starts_with(*w));
            let rank = if name.starts_with(&q) {
                0
            } else if words.iter().all(starts) {
                1
            } else if q.chars().count() > 2 {
                2
            } else {
                return;
            };
            found.push((rank, Found { icon, title, detail, action }));
        };
        let (command, setting) = ("\u{E756}", "\u{E713}");
        for c in &shortcuts::COMMANDS {
            let unfit = matches!(c.action, Action::FocusAddress | Action::FocusPart(_));
            if !unfit && !(self.private && c.action == Action::NewSpace) {
                let keys = shortcuts::of(c.name);
                let detail = if keys.is_empty() { t("action") } else { popups::key_names(&keys) };
                add(command, t(c.name), detail, c.action);
            }
        }
        let entries = self.active_tab().map_or(vec![], |o| self.tab_menu(o));
        let entries = entries.into_iter().chain(self.menu(Zone::Nothing)).chain(self.other_commands());
        for e in entries {
            match e {
                MenuEntry::Command(a, title) => add(command, title, t("action"), a),
                MenuEntry::Menu(title, inside) => {
                    for e in inside {
                        if let MenuEntry::Command(a, text) = e {
                            add(command, format!("{title} \u{b7} {text}"), t("action"), a);
                        }
                    }
                }
                MenuEntry::Line => {}
            }
        }
        for (value, name) in [("dark", "dark"), ("light", "light"), ("auto", "auto")] {
            let title = format!("{} \u{b7} {}", t("theme"), t(name));
            add("\u{E790}", title, t("action"), Action::SetTheme(value));
        }
        let now = serde_json::to_value(&self.data.settings).unwrap_or_default();
        for (key, title) in SWITCHES {
            let state = if now[key] == true { "is_on" } else { "is_off" };
            add(setting, t(title), t(state), Action::ToggleSetting(key));
        }
        for (i, a) in self.data.settings.site_apps.iter().enumerate() {
            let title = t("uninstall").replace("{0}", &a.name);
            add("\u{E74D}", title, host(&a.url).to_string(), Action::RemoveSiteApp(i));
        }
        for title in SETTINGS.into_iter().filter(|x| *x != "account" || !self.accounts_closed()) {
            add(setting, t(title), t("settings"), Action::ShowSetting(title));
        }
        found.sort_by_key(|x| x.0);
        found.into_iter().map(|x| x.1).collect()
    }
    /// Entries of the main menu, and those of buttons.
    fn other_commands(&self) -> Vec<MenuEntry> {
        let m = actions::entry;
        let mut v = vec![
            m(Action::OpenFavorites, "favorites"),
            m(Action::ManageExtensions, "extension_manage"),
            m(Action::ManageLogins, "passwords_manage"),
            m(Action::OpenPermissions, "all_permissions"),
            m(Action::Quit, "quit"),
        ];
        if self.active_tab().is_some_and(Tab::is_site) {
            v.push(m(Action::Back, "go_back"));
            v.push(m(Action::Forward, "go_forward"));
            v.push(m(Action::Reload, "reload"));
            v.push(m(Action::OpenSitePanel, "site_panel"));
            let shots = [Tool::ShootVisible, Tool::ShootFull];
            let files =
                [Tool::Save, Tool::Pdf, Tool::Print, Tool::QrCode, Tool::Share, Tool::InstallSite, Tool::DevTools];
            let zooms = [Tool::ZoomIn, Tool::ZoomOut, Tool::ZoomReset];
            let translated = self.active_tab().is_some_and(|o| o.translation.is_some());
            v.push(m(Action::Tool(Tool::Translate), if translated { "show_original" } else { "translate_page" }));
            v.extend(shots.into_iter().chain(files).chain(zooms).map(|x| m(Action::Tool(x), x.name())));
            v.push(m(Action::ToggleBlocker, if self.is_site_allowed() { "block_site" } else { "allow_site" }));
            v.push(m(Action::PickElement, "hide_element"));
            if self.data.settings.force_dark {
                v.push(m(Action::ToggleSiteDarkening, if self.is_site_light() { "darken" } else { "keep_light" }));
            }
        }
        if !self.private && !self.small {
            let others = self.data.spaces.iter().enumerate().filter(|x| x.0 != self.current_space);
            let name = |e: &Space| t("switch_to").replace("{0}", &e.name);
            v.extend(others.map(|(i, e)| MenuEntry::Command(Action::SwitchSpace(i), name(e))));
        }
        v
    }
    pub(super) fn is_site_light(&self) -> bool {
        self.active_tab().is_some_and(|o| self.data.settings.light_sites.iter().any(|h| h == host(&o.url)))
    }
    /// Text of the entry that uses what was copied, if there is something.
    pub fn paste_name(&self) -> Option<String> {
        let text = window::copied_text()?;
        Some(t(if parse_address(&text).is_some() { "paste_open" } else { "paste_search" }))
    }
    pub(super) fn paste_and_go(&mut self) {
        self.close_bar();
        if let Some(text) = window::copied_text() {
            let url = parse_address(&text).unwrap_or_else(|| self.search_engine().search(&text));
            self.navigate(url);
        }
    }
}
