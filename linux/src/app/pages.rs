//! App pages (lists, settings, legal texts) and the messages they exchange with the app.
use super::*;
use crate::{
    import,
    shortcuts::Conflict,
    translate,
    updates::{self, Found},
};
use serde_json::json;

/// The privacy text, in French and in English.
const LEGAL: [&str; 2] = [include_str!("../../../legal/fr.md"), include_str!("../../../legal/en.md")];
/// What the shared text says of Windows and of its engine, and what is true here.
const LEGAL_FR: [[&str; 2]; 11] = [
    ["la version de Windows (10 ou 11)", "le fait que tu es sur Linux"],
    ["leur raccourci dans le menu Démarrer", "leur raccourci dans le menu des applications"],
    ["chiffrés par Windows pour ta session", "chiffrés avec une clé que seule ta session peut lire"],
    ["dans le menu de Lys de la barre des tâches de Windows", "dans le menu de l'icône de Lys"],
    ["ta session Windows", "ta session"],
    [
        "- **Microsoft** fournit WebView2, le moteur qui affiche les pages. Sa protection SmartScreen est active, sauf si tu la coupes dans les réglages : elle envoie à Microsoft des informations sur les sites et les fichiers pour repérer ceux qui sont dangereux. Le moteur peut aussi envoyer à Microsoft des données techniques. Tout est décrit dans la [déclaration de confidentialité de Microsoft](https://privacy.microsoft.com/fr-fr/privacystatement).",
        "- **Google** fait Chromium, le moteur qui affiche les pages. À chaque démarrage, le moteur demande à Google la dernière version de Widevine, le module qui lit les vidéos protégées, et la télécharge si besoin. Il peut aussi envoyer à Google des données techniques. Google voit alors ton adresse IP. Tout est décrit dans les [règles de confidentialité de Google](https://policies.google.com/privacy?hl=fr).",
    ],
    [
        "- **Google** reçoit la demande de téléchargement quand",
        "- **Les boutiques d'extensions** : Google reçoit aussi la demande de téléchargement quand",
    ],
    [
        "- **GitHub** héberge les nouvelles versions de Lys. Si tu l'as installé avec son installateur, Lys demande une fois par jour à GitHub s'il en existe une, puis la télécharge. GitHub voit alors ton adresse IP. Tu peux couper ces vérifications dans les réglages.",
        "- **GitHub** héberge les nouvelles versions de Lys. Lys demande une fois par jour à GitHub s'il en existe une, puis la télécharge. GitHub voit alors ton adresse IP. Tu peux couper ces vérifications dans les réglages.",
    ],
    ["ou par Microsoft, adresse-toi", "ou par Google, adresse-toi"],
    ["Microsoft, WebView2, Google, Brave", "Microsoft, Google, Chromium, Brave"],
    [
        "- **Microsoft Edge WebView2** affiche les pages web. Il est installé avec Windows et suit les conditions de Microsoft.",
        "- **Chromium**, de Google et de ses contributeurs, et **CEF** affichent les pages web. Ils sont sous licence BSD. Leurs licences complètes sont dans /usr/share/doc/lys/CREDITS.html.gz, installé avec Lys.",
    ],
];
const LEGAL_EN: [[&str; 2]; 11] = [
    ["the version of Windows (10 or 11)", "the fact that you are on Linux"],
    ["Start menu", "applications menu"],
    ["encrypted by Windows for your session", "encrypted with a key that only your session can read"],
    ["in the Lys menu of the Windows taskbar", "in the menu of the Lys icon"],
    ["your Windows session", "your session"],
    [
        "- **Microsoft** provides WebView2, the engine that displays pages. Its SmartScreen protection is on, unless you turn it off in the settings: it sends Microsoft information about sites and files in order to spot dangerous ones. The engine may also send technical data to Microsoft. All of this is described in the [Microsoft privacy statement](https://privacy.microsoft.com/privacystatement).",
        "- **Google** makes Chromium, the engine that displays pages. Each time Lys starts, the engine asks Google for the last version of Widevine, the module that plays protected videos, and downloads it if needed. It may also send technical data to Google. Google then sees your IP address. All of this is described in the [Google privacy policy](https://policies.google.com/privacy?hl=en).",
    ],
    [
        "- **Google** receives the download request when",
        "- **Extension stores**: Google also receives the download request when",
    ],
    [
        "- **GitHub** hosts the new versions of Lys. If you installed it with its installer, Lys asks GitHub once a day whether there is one, then downloads it. GitHub then sees your IP address. You can turn these checks off in the settings.",
        "- **GitHub** hosts the new versions of Lys. Lys asks GitHub once a day whether there is one, then downloads it. GitHub then sees your IP address. You can turn these checks off in the settings.",
    ],
    ["or by Microsoft, contact", "or by Google, contact"],
    ["Microsoft, WebView2, Google, Brave", "Microsoft, Google, Chromium, Brave"],
    [
        "- **Microsoft Edge WebView2** displays web pages. It is installed with Windows and follows Microsoft's terms.",
        "- **Chromium**, by Google and its contributors, and **CEF** display web pages. They are under the BSD license. Their full licenses are in /usr/share/doc/lys/CREDITS.html.gz, installed with Lys.",
    ],
];
fn legal_text(french: bool) -> String {
    let (text, changes) = if french { (LEGAL[0], &LEGAL_FR) } else { (LEGAL[1], &LEGAL_EN) };
    changes.iter().fold(text.replace("\r\n", "\n"), |t, [from, to]| t.replace(from, to))
}

impl App {
    pub(super) fn page_html(&self, html: &str, url: &str) -> String {
        let j = serde_json::json!({
            "strings": i18n::all(), "space": self.data.spaces[self.current_space], "dark": self.dark(),
            "page": url.trim_start_matches("nav:"), "language": i18n::engine_tag(&self.data.settings.language),
        });
        fill(html, &j)
    }
    pub(super) fn library_html(&self) -> String {
        let j = serde_json::json!({
            "strings": i18n::all(), "space": self.data.spaces[self.current_space], "dark": self.dark(),
            "language": i18n::engine_tag(&self.data.settings.language),
        });
        fill(include_str!("../../../pages/library.html"), &j)
    }
    pub(super) fn refresh_lists(&self, url: &str) {
        for o in self.tabs.iter().filter(|o| o.url == url) {
            self.send_list(o.id);
        }
        let name = url.trim_start_matches("nav:");
        for o in self.tabs.iter().filter(|o| o.url == LIBRARY_URL && o.page.is_some()) {
            if let Some(list) = self.list(url) {
                self.send(o.id, name, list);
            }
            if url == HISTORY_URL {
                let devices = self.data.sync.account.as_ref().map(|_| self.devices_list());
                self.send(o.id, "devices", devices.into());
            }
        }
    }
    /// Sends one value to an app page, under the name its script listens to.
    pub(super) fn send(&self, id: u64, name: &str, value: serde_json::Value) {
        if let Some(p) = self.index_of(id).map(|i| &self.tabs[i]).filter(|o| o.is_app_page()).and_then(Tab::page) {
            p.send(&serde_json::json!({ name: value }).to_string());
        }
    }
    /// Shows the new language in the settings that are open.
    pub(super) fn refresh_languages(&self) {
        for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
            self.send(o.id, "translations", translations());
        }
    }
    pub(super) fn send_theme(&self, except: u64) {
        let e = &self.data.spaces[self.current_space];
        let j = serde_json::json!({ "dark": self.dark(), "hue": e.hue, "intensity": e.intensity });
        for o in self.tabs.iter().filter(|o| o.is_app_page() && o.id != except) {
            self.send(o.id, "theme", j.clone());
        }
    }
    pub(super) fn send_list(&self, id: u64) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]).filter(|o| o.page.is_some()) else { return };
        if o.url == LIBRARY_URL {
            // A private window only has its own downloads.
            if !self.private {
                self.refresh_lists(HISTORY_URL);
            }
            return self.refresh_lists(DOWNLOADS_URL);
        }
        if let Some(list) = self.list(&o.url) {
            self.send(id, "list", list);
        }
    }
    fn list(&self, url: &str) -> Option<serde_json::Value> {
        Some(match url {
            HISTORY_URL => {
                let icons = SavedIcons::read();
                let entry = |v: &Visit| {
                    serde_json::json!({
                        "url": v.url, "title": v.title, "count": v.count, "time": v.time, "icon": icons.name(&v.url),
                    })
                };
                self.data.history.iter().rev().map(entry).collect()
            }
            FAVORITES_URL => {
                let icons = SavedIcons::read();
                let entry = |f: &Favorite| {
                    serde_json::json!({
                        "url": f.url, "title": f.title, "folder": f.folder, "tags": f.tags, "icon": icons.name(&f.url),
                    })
                };
                self.favorites().iter().map(entry).collect()
            }
            READING_URL => {
                let icons = SavedIcons::read();
                let entry = |x: &Reading| {
                    serde_json::json!({
                        "url": x.url, "title": x.title, "time": x.time, "read": x.read, "icon": icons.name(&x.url),
                    })
                };
                self.data.reading.iter().map(entry).collect()
            }
            DOWNLOADS_URL => {
                let entry = |d: &Download| {
                    let x = &d.saved;
                    let kind = store::safe_file_type(&x.file_type()).unwrap_or_default();
                    let missing = x.state == DownloadState::Done && !std::path::Path::new(&x.path).is_file();
                    serde_json::json!({
                        "id": x.id, "title": x.file_name(), "state": x.state, "received": x.received, "total": x.total,
                        "time": x.time, "url": x.url, "missing": missing, "open": x.open, "held": x.held, "type": kind,
                        "always": self.data.settings.open_types.contains(&kind),
                    })
                };
                self.listed_downloads().rev().map(entry).collect()
            }
            _ => return None,
        })
    }
    pub(super) fn download_folder(&self) -> String {
        if self.private {
            return self.data.settings.download_folder.clone();
        }
        let shared = self.tabs.iter().filter(|o| o.profile == Profile::Shared).find_map(Tab::page);
        shared.map_or(self.data.settings.download_folder.clone(), Page::download_folder)
    }
    pub(super) fn folder_picked(&mut self, path: &str) {
        if std::mem::take(&mut self.picking_for_space) {
            return self.space_folder_picked(path);
        }
        let folder = path.to_string();
        self.data.settings.download_folder = folder.clone();
        let profile = if self.private { Profile::Private } else { Profile::Shared };
        self.with_profile(profile, move |p| p.set_download_folder(&folder));
        let folder = path;
        self.data.dirty = true;
        for o in self.tabs.iter().filter(|o| o.is_app_page()) {
            self.send(o.id, "folder", folder.into());
        }
    }

    /// Messages sent by app pages.
    pub(super) fn page_message(&mut self, id: u64, m: &str) {
        let Some(url) = self.index_of(id).map(|i| self.tabs[i].url.clone()) else { return };
        let Ok(j) = serde_json::from_str::<serde_json::Value>(m) else { return };
        match (j["key"].as_str().unwrap_or(""), url.as_str()) {
            ("open_folder", _) => window::open_folder(&self.download_folder()),
            ("pick_folder", _) => {
                self.picking_for_space = false;
                window::pick_folder(self.hwnd);
            }
            ("reset_folder", SETTINGS_URL) => self.folder_picked(&window::downloads_folder()),
            ("clear_data", _) => self.clear_data(id, &j["value"]),
            ("export_data", _) => post(Event::Export(id)),
            ("erase_data", _) => post(Event::Erase),
            // The switch of the same name comes with its state.
            ("backups", SETTINGS_URL) if j["value"].is_null() => self.send(id, "backups", crate::backup::list().into()),
            ("restore", SETTINGS_URL) => {
                let v = &j["value"];
                let known = v["name"].as_str().and_then(crate::backup::read);
                let file = || v["text"].as_str().and_then(|x| serde_json::from_str(x).ok());
                match known.or_else(file).filter(crate::backup::is_usable) {
                    Some(v) => post(Event::Restore(v)),
                    None => self.send(id, "restore_refused", true.into()),
                }
            }
            (key @ ("add_profile" | "rename_profile" | "remove_profile" | "open_profile"), SETTINGS_URL) => {
                self.profile_message(id, key, &j["value"]);
            }
            ("account", SETTINGS_URL) => self.account_message(id, &j["value"]),
            ("restart_engine", SETTINGS_URL) => post(Event::RestartEngine(id)),
            ("import_sources", _) => {
                let v: Vec<_> = import::sources()
                    .into_iter()
                    .map(|s| serde_json::json!({ "browser": s.browser, "profile": s.profile, "dir": s.dir }))
                    .collect();
                self.send(id, "sources", v.into());
            }
            ("import", _) => {
                let v = &j["value"];
                let choice = serde_json::from_value(v["choice"].clone()).unwrap_or_default();
                self.import(id, v["dir"].as_str().unwrap_or(""), choice);
            }
            ("count", SETTINGS_URL | WELCOME_URL) => self.set_counted(j["value"] == true),
            ("choose_default", WELCOME_URL) => crate::desktop::choose_default_browser(),
            ("finish", WELCOME_URL) => {
                self.open_tab(HOME_URL);
                self.close_tab(id);
            }
            ("finish", NEWS_URL) => {
                if !self.tabs.iter().any(|o| o.id != id && self.is_listed(o)) {
                    self.open_tab(HOME_URL);
                }
                self.close_tab(id);
            }
            ("open_page", _) => match j["value"].as_str() {
                Some("favorites") => self.open_app_page(FAVORITES_URL),
                Some("legal") => self.open_app_page(LEGAL_URL),
                Some("welcome") => self.open_app_page(WELCOME_URL),
                Some("tasks") => self.open_app_page(TASKS_URL),
                Some("news") => self.open_app_page(NEWS_URL),
                _ => {}
            },
            ("open", LEGAL_URL) => {
                if let Some(u) = j["value"].as_str().filter(|u| u.starts_with("https://")) {
                    self.open_tab(u);
                }
            }
            (key, SETTINGS_URL) if self.security_message(id, key, &j["value"]) => {}
            (key, SETTINGS_URL) if self.space_setting(id, key, &j["value"]) => {}
            (_, SETTINGS_URL | WELCOME_URL) => self.apply_setting(id, &j),
            (key, PDF_URL) => self.pdf_message(id, key, &j["value"]),
            (key, TASKS_URL) => self.tasks_message(key, &j["value"]),
            (key, LIBRARY_URL) => self.library_message(id, key, &j["value"]),
            (_, HISTORY_URL | DOWNLOADS_URL | FAVORITES_URL | READING_URL) => self.list_message(id, &url, &j),
            _ => {}
        }
    }
    fn profile_message(&self, id: u64, key: &str, v: &serde_json::Value) {
        let text = |x: &serde_json::Value| x.as_str().unwrap_or("").to_string();
        match key {
            "add_profile" => {
                if let Some(p) = profiles::add(&text(v)) {
                    profiles::open(&p.folder);
                }
            }
            "rename_profile" => profiles::rename(&text(&v["folder"]), &text(&v["name"])),
            "open_profile" => return profiles::open(&text(v)),
            _ => {
                if !profiles::remove(&text(v)) {
                    self.send(id, "profile_busy", true.into());
                }
            }
        }
        self.send(id, "profiles", profiles::state());
    }
    /// Everything Lys itself stores, except the passwords. Cookies stay in the engine.
    pub fn export(&self, id: u64, windows: &[SavedWindow]) {
        let d = &self.data;
        let downloads: Vec<_> = self.listed_downloads().map(|d| &d.saved).collect();
        let mut data = crate::backup::contents(&d.settings, &d.spaces, windows, &d.favorites, &d.reading);
        data["history"] = serde_json::json!(d.history);
        data["downloads"] = serde_json::json!(downloads);
        self.send(id, "export", data);
    }
    pub(super) fn open_settings(&mut self, section: &str) {
        self.settings_section = section.into();
        self.open_app_page(SETTINGS_URL);
    }
    pub(super) fn legal_html(&self) -> String {
        let french = i18n::engine_tag(&self.data.settings.language).starts_with("fr");
        let language = i18n::engine_tag(&self.data.settings.language);
        let json = |s| serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
        let j = serde_json::json!({
            "strings": i18n::all(), "space": self.data.spaces[self.current_space], "dark": self.dark(),
            "language": language, "translated": french || language.starts_with("en"),
            "text": legal_text(french),
            "publisher": json(include_str!("../../../legal/publisher.json")),
            "licenses": json(include_str!("../../licenses.json")),
        });
        fill(include_str!("../../../pages/legal.html"), &j)
    }
    fn clear_data(&mut self, id: u64, v: &serde_json::Value) {
        let on = |k: &str| v[k].as_bool().unwrap_or(false);
        let since = match v["seconds"].as_u64() {
            Some(0) => 0,
            Some(s) => store::now().saturating_sub(s),
            None => return,
        };
        if on("history") {
            if since == 0 {
                self.data.history.clear();
            } else {
                self.data.history.retain(|v| v.time < since);
            }
            self.data.closed.clear();
            self.history_changed();
        }
        if let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) {
            let _ = p.clear_data(id, since, on("history"), on("cookies"), on("cache"));
        }
        let (history, cookies, cache) = (on("history"), on("cookies"), on("cache"));
        for profile in self.named_profiles() {
            self.with_profile(profile, move |p| {
                let _ = p.clear_data(0, since, history, cookies, cache);
            });
        }
    }
    fn library_message(&mut self, id: u64, key: &str, v: &serde_json::Value) {
        let (text, number) = (v.as_str().unwrap_or(""), v.as_u64().unwrap_or(0));
        match key {
            "ready" => {
                self.library_sent.clear();
                self.send_list(id);
            }
            "open" if text.starts_with("http") => self.open_tab(text),
            "open_background" if text.starts_with("http") => self.open_in_background(text),
            "page" => self.open_app_page(if text == "history" { HISTORY_URL } else { DOWNLOADS_URL }),
            "download" => self.download_message(v["key"].as_str().unwrap_or(""), v["id"].as_u64().unwrap_or(0)),
            "select" => self.select(number),
            "space" => self.switch_space(number as usize),
            _ => {}
        }
    }
    /// Answers of the settings page about a shortcut.
    fn shortcut_message(&mut self, id: u64, key: &str, v: &serde_json::Value) {
        let (name, held) = (v["name"].as_str().unwrap_or(""), |k: &str| v[k].as_bool().unwrap_or(false));
        if key == "try_shortcut" {
            let code = v["key"].as_u64().unwrap_or(0) as u32;
            let Some(keys) = shortcuts::write(held("ctrl"), held("alt"), held("shift"), code) else { return };
            let conflict = shortcuts::conflict(name, &keys, &self.data.settings.shortcuts);
            let other = if let Conflict::Command(c) = conflict { Some(t(c)) } else { None };
            let answer = serde_json::json!({
                "name": name, "keys": keys, "other": other, "page": conflict == Conflict::Page,
                "usable": shortcuts::is_usable(&keys),
            });
            return self.send(id, "shortcut_tried", answer);
        }
        shortcuts::set(name, v["keys"].as_str().map(String::from), &mut self.data.settings.shortcuts);
        shortcuts::apply(&self.data.settings.shortcuts);
        self.data.dirty = true;
        self.send(id, "shortcuts", self.shortcut_list());
    }
    fn shortcut_list(&self) -> serde_json::Value {
        let changes = &self.data.settings.shortcuts;
        let entry = |c: &shortcuts::Command| {
            serde_json::json!({
                "name": c.name, "group": t(c.group), "label": t(c.name), "keys": shortcuts::shown(c, changes),
                "changed": changes.contains_key(c.name),
            })
        };
        shortcuts::COMMANDS.iter().map(entry).collect()
    }
    fn list_message(&mut self, id: u64, page: &str, j: &serde_json::Value) {
        let v = &j["value"];
        let text = v.as_str().unwrap_or("");
        match j["key"].as_str().unwrap_or("") {
            "ready" => {
                self.send_list(id);
                self.send(id, "folder", self.download_folder().into());
            }
            key if page == DOWNLOADS_URL => self.download_message(key, v.as_u64().unwrap_or(0)),
            "open" | "open_background" if text.starts_with("http") => {
                if page == READING_URL {
                    self.data.reading.iter_mut().filter(|x| x.url == text).for_each(|x| x.read = true);
                    self.reading_changed();
                }
                if j["key"] == "open" { self.open_tab(text) } else { self.open_in_background(text) }
            }
            "save" if page == READING_URL => {
                let v = serde_json::from_value::<Vec<Reading>>(v.clone()).unwrap_or_default();
                self.data.reading = v.into_iter().filter(|x| x.url.starts_with("http")).collect();
                self.reading_changed();
            }
            "remove" if page == HISTORY_URL => {
                let urls: HashSet<&str> = v.as_array().into_iter().flatten().filter_map(|u| u.as_str()).collect();
                self.data.history.retain(|x| !urls.contains(x.url.as_str()));
                self.history_changed();
            }
            "restore" if page == HISTORY_URL => {
                let visits: Vec<Visit> = serde_json::from_value(v.clone()).unwrap_or_default();
                for x in visits {
                    if !self.data.history.iter().any(|y| y.url == x.url) {
                        self.data.history.push(x);
                    }
                }
                self.data.history.sort_by_key(|x| x.time);
                self.history_changed();
            }
            "save" if page == FAVORITES_URL => {
                let Ok(v) = serde_json::from_value::<Vec<Favorite>>(v.clone()) else { return };
                *self.favorites_mut() = v.into_iter().filter(|f| f.url.starts_with("http")).collect();
                self.favorites_changed();
            }
            "open_all" if page == FAVORITES_URL => {
                let v: Vec<Favorite> = serde_json::from_value(v.clone()).unwrap_or_default();
                self.open_all(&v);
            }
            _ => {}
        }
    }
    fn history_changed(&mut self) {
        self.data.dirty = true;
        self.data.changed.history = true;
        self.update_tiles();
        self.refresh_lists(HISTORY_URL);
    }
    pub(super) fn download_message(&mut self, key: &str, id: u64) {
        if key == "clear_list" {
            let private = self.private;
            self.data.downloads.retain(|d| d.operation.is_some() || d.private != private);
            return self.downloads_changed();
        }
        let Some(i) = self.data.downloads.iter().position(|d| d.saved.id == id) else { return };
        let d = &self.data.downloads[i];
        match (key, &d.operation) {
            ("open", _) => {
                window::open_file(&d.saved.path);
            }
            ("show", _) => window::show_in_folder(&d.saved.path),
            ("pause", Some(o)) => engine::pause_download(o, true),
            ("resume", Some(o)) => engine::pause_download(o, false),
            ("keep", Some(_)) => self.answer_held(id, true),
            ("open_done", Some(_)) => {
                self.data.downloads[i].saved.open ^= true;
                self.downloads_changed();
            }
            ("open_type", _) => {
                let Some(kind) = store::safe_file_type(&d.saved.file_type()) else { return };
                let types = &mut self.data.settings.open_types;
                if let Some(i) = types.iter().position(|k| *k == kind) {
                    types.remove(i);
                } else {
                    types.push(kind);
                }
                self.data.changed.settings = true;
                self.downloads_changed();
            }
            ("cancel", Some(o)) => {
                engine::cancel_download(o);
                self.data.downloads[i].saved.state = DownloadState::Stopped;
                self.download_ended(i);
                self.downloads_changed();
            }
            // Only the entry goes away, the file stays on disk.
            ("remove", None) => {
                self.data.downloads.remove(i);
                self.downloads_changed();
            }
            ("retry", None) if !d.saved.url.is_empty() => {
                let url = self.data.downloads.remove(i).saved.url;
                let tab = self.add_tab(&url, Some(self.active));
                if let Some(o) = self.tab_mut(tab) {
                    o.only_downloads = true;
                }
                self.wake(tab);
                self.downloads_changed();
            }
            _ => {}
        }
    }
    /// `html` is the settings page or the welcome page, which share their data and controls.
    pub(super) fn settings_html(&self, html: &str) -> String {
        let logo = include_str!("../../../assets/lys.svg");
        let logo = logo.split_once("<g fill=\"#fff\">").and_then(|x| x.1.split_once("</g>")).map_or("", |x| x.0);
        let button = |(key, glyph, name): (&str, &str, &str)| serde_json::json!([key, glyph, t(name)]);
        let buttons: Vec<_> = ui::toolbar_buttons().into_iter().map(button).collect();
        let j = serde_json::json!({
            "language": i18n::engine_tag(&self.data.settings.language), "section": self.settings_section, "wanted": if self.data.wanted_setting.is_empty() { String::new() } else { t(self.data.wanted_setting) },
            "blockLanguages": crate::blocker::languages(),
            "usualLanguages": crate::blocker::usual_languages(&self.data.settings.language),
            "profiles": profiles::state(), "account": self.account_state(), "report": self.report(),
            "isDefault": self.data.is_default, "counted": self.data.counted,
            "publisher": serde_json::from_str::<serde_json::Value>(include_str!("../../../legal/publisher.json")).unwrap_or_default(),
            "oldLanguage": !engine::speaks(&i18n::engine_tag(&self.data.settings.language)),
            "restart": crate::engine_files::needs_restart(&self.data.settings),
            "defaults": Settings::default(), "defaultSpace": default_space(self.current_space),
            "buttons": buttons, "shortcuts": self.shortcut_list(),
            "defaultFolder": window::downloads_folder(),
            "folder": self.download_folder(), "version": env!("CARGO_PKG_VERSION"), "logo": logo, "update": self.update_state(None),
            "dictionaries": engine::dictionaries(), "translations": translations(), "homeSites": self.home_sites(),
            "engine": self.data.env.as_ref().map(engine::engine_version).unwrap_or_default(),
            "strings": i18n::all(), "languages": i18n::available(), "settings": self.data.settings, "space": self.data.spaces[self.current_space],
            "searchEngines": self.data.settings.engines.iter().map(|x| &x.name).filter(|n| SEARCH_ENGINES[..6].iter().any(|m| m.0 == **n)).collect::<Vec<_>>(), "icons": SPACE_ICONS, "dark": self.dark(),
        });
        fill(html, &j)
    }
    /// What the settings say about new versions, with the answer of a check if there was one.
    fn update_state(&self, found: Option<&Result<Found, ()>>) -> serde_json::Value {
        let state = match (found, &self.data.update) {
            _ if !updates::installed() => "not_installed",
            (_, Some(v)) => {
                let state = match self.data.update_step {
                    UpdateStep::Ready => "ready",
                    UpdateStep::Installing => "installing",
                    UpdateStep::Installed => "installed",
                };
                return json!({ "state": state, "version": v });
            }
            (Some(Err(_)), _) => "failed",
            (Some(Ok(_)), _) => "latest",
            (None, None) => "",
        };
        json!({ "state": state })
    }
    /// Tells the settings page that asked, or every settings page when a new version arrives.
    pub fn update_found(&mut self, id: Option<u64>, found: &Result<Found, ()>) {
        self.bars_changed();
        let pages: Vec<u64> = self.tabs.iter().filter(|o| o.url == SETTINGS_URL).map(|o| o.id).collect();
        for page in pages.into_iter().filter(|p| id.is_none_or(|id| id == *p) || self.data.update.is_some()) {
            self.send(page, "update", self.update_state(Some(found)));
        }
    }
    pub fn update_refused(&mut self) {
        self.say("\u{E7BA}", "update_refused", vec![]);
    }
    /// What helps to understand a problem. The user sees all of it before it goes anywhere.
    fn report(&self) -> String {
        let (d, s) = (&self.data, &self.data.settings);
        let on = |x| if x { "on" } else { "off" };
        let engine = d.env.as_ref().map(engine::engine_version).unwrap_or_default();
        let extensions: Vec<_> = d.extensions.iter().filter(|x| x.enabled).map(|x| x.name.as_str()).collect();
        [
            format!("Lys {}, Chromium {engine}", env!("CARGO_PKG_VERSION")),
            format!("System {}", window::system_version()),
            format!("Language {}, theme {}", i18n::engine_tag(&s.language), s.theme),
            format!("Scale {} %, tabs on {}", (self.dpi / 0.96).round(), if s.tabs_top { "top" } else { "the side" }),
            format!("{} windows, {} tabs here, {} spaces", d.windows, self.tabs.len(), d.spaces.len()),
            format!("Blocker {}, https only {}", on(s.blocker), on(s.https_only)),
            format!("Extensions: {}", if extensions.is_empty() { "none".into() } else { extensions.join(", ") }),
        ]
        .join("\n")
    }
    fn apply_setting(&mut self, id: u64, j: &serde_json::Value) {
        let v = &j["value"];
        let (text, num) = (v.as_str().unwrap_or("").to_string(), v.as_f64().unwrap_or(0.0));
        let e = self.current_space;
        match j["key"].as_str().unwrap_or("") {
            "language" => {
                self.data.settings.language = text;
                self.language_changed();
            }
            "theme" => {
                self.data.settings.theme = text;
                self.refresh_theme();
                (self.data.changed.theme, self.data.changed.settings) = (true, true);
            }
            "startup" => self.data.settings.startup = text,
            "compact" => {
                self.data.settings.compact = text;
                self.bars_changed();
            }
            "sidebar_right" => {
                self.data.settings.sidebar_right = v.as_bool().unwrap_or(false);
                self.bars_changed();
            }
            "single_toolbar" => {
                self.data.settings.single_toolbar = v.as_bool().unwrap_or(false);
                self.bars_changed();
            }
            "transparent" => {
                self.data.settings.transparent = v.as_bool().unwrap_or(false);
                self.refresh_theme();
            }
            "toolbar" => {
                let mut buttons: Vec<String> = serde_json::from_value(v.clone()).unwrap_or_default();
                if !buttons.iter().any(|b| b == "address") {
                    buttons.push("address".into());
                }
                self.data.settings.toolbar = buttons;
                self.bars_changed();
            }
            "record" => return shortcuts::RECORDING.set(v.as_bool().unwrap_or(false)),
            "try_shortcut" | "set_shortcut" => {
                return self.shortcut_message(id, j["key"].as_str().unwrap_or(""), v);
            }
            "add_panel" => {
                if let Some(url) = parse_address(&text).filter(|u| u.starts_with("http")) {
                    let name = host(&url).to_string();
                    self.add_panel(url, name);
                }
                return;
            }
            "remove_panel" => return self.remove_panel(&text),
            "raise_panel" => return self.move_panel(&text, -1),
            "lower_panel" => return self.move_panel(&text, 1),
            "home_page" => self.data.settings.home_page = text.trim().into(),
            "home_background" => self.set_home_background(&text),
            "home_preview" => return self.send_home_preview(id),
            "pick_home_picture" => return window::pick_home_picture(self.hwnd),
            "home_sites" => {
                let list = serde_json::from_value::<Vec<Favorite>>(v.clone()).ok();
                let valid = |mut f: Favorite| {
                    f.url = parse_address(&f.url).filter(|u| u.starts_with("http"))?;
                    Some(f)
                };
                self.set_tiles(list.map(|v| v.into_iter().filter_map(valid).collect()));
            }
            "https_only" => {
                self.data.settings.https_only = v.as_bool().unwrap_or(false);
                privacy::apply(&self.data.settings);
            }
            "show_frequent" => {
                self.data.settings.show_frequent = v.as_bool().unwrap_or(true);
                self.update_tiles();
            }
            "passwords" => self.data.settings.passwords = v.as_bool().unwrap_or(true),
            "update_extensions" => self.data.settings.update_extensions = v.as_bool().unwrap_or(true),
            "developer_mode" => self.data.settings.developer_mode = v.as_bool().unwrap_or(false),
            "updates" => self.data.settings.updates = v.as_bool().unwrap_or(true),
            "check_update" => {
                self.send(id, "update", json!({ "state": "checking" }));
                return post(Event::CheckUpdate(id));
            }
            "update_now" => return post(Event::Update),
            "autofill" => {
                self.data.settings.autofill = v.as_bool().unwrap_or(true);
                self.apply_autofill();
            }
            "save_engine" => {
                let Ok(x) = serde_json::from_value::<SearchEngine>(v["engine"].clone()) else { return };
                if !self.save_engine(v["old"].as_str().unwrap_or(""), x) {
                    return;
                }
            }
            "remove_engine" => {
                if self.data.settings.engines.len() < 2 {
                    return;
                }
                self.data.settings.engines.retain(|x| x.name != text);
                self.engine_renamed(&text, "");
            }
            "reset_engines" => {
                self.data.settings.engines = Settings::default().engines;
                let left: Vec<_> = self.data.settings.engines.iter().map(|x| x.name.clone()).collect();
                if !left.contains(&self.data.settings.search_engine) {
                    self.data.settings.search_engine = left[0].clone();
                }
            }
            "suggestions" => self.data.settings.suggestions = v.as_bool().unwrap_or(false),
            "force_dark" => {
                self.data.settings.force_dark = v.as_bool().unwrap_or(false);
                self.apply_darkening();
            }
            "darken_site" => {
                self.data.settings.light_sites.retain(|h| *h != text);
                self.apply_darkening();
            }
            "block_site" => {
                self.data.settings.allowed_sites.retain(|h| *h != text);
                privacy::apply(&self.data.settings);
            }
            "open_data" => return window::open_folder(&store::profile_dir().to_string_lossy()),
            "section" => {
                self.settings_section = text;
                return;
            }
            "reset" => self.reset_settings(),
            "search_engine" => self.data.settings.search_engine = text,
            "tabs_top" => {
                if (text == "true") != self.data.settings.tabs_top {
                    self.run(Action::ToggleTabsTop);
                }
            }
            "show_favorites" => {
                self.data.settings.show_favorites = v.as_bool().unwrap_or(true);
                self.layout();
            }
            "blocker" => {
                self.data.settings.blocker = v.as_bool().unwrap_or(true);
                privacy::apply(&self.data.settings);
            }
            "text_size" => {
                self.data.settings.text_size = (num as u64).clamp(80, 160);
                self.rescale();
            }
            "recent_order" => self.data.settings.recent_order = v.as_bool().unwrap_or(false),
            "tab_previews" => self.data.settings.tab_previews = v.as_bool().unwrap_or(true),
            "close_after" => self.data.settings.close_after = num as u64,
            "auto_float" => self.data.settings.auto_float = v.as_bool().unwrap_or(true),
            "backups" => self.data.settings.backups = v.as_bool().unwrap_or(true),
            "local_toolbar" => {
                self.data.settings.local_toolbar = v.as_bool().unwrap_or(true);
                self.layout();
                self.data.changed.layout = true;
            }
            "block_autoplay" => {
                self.data.settings.block_autoplay = v.as_bool().unwrap_or(false);
                self.apply_autoplay();
            }
            "reset_zoom" => {
                self.data.settings.zooms.remove(&text);
                let same: Vec<u64> = self.tabs.iter().filter(|o| host(&o.url) == text).map(|o| o.id).collect();
                same.into_iter().for_each(|id| self.apply_zoom(id));
            }
            "remove_site_app" => {
                if let Some(i) = self.data.settings.site_apps.iter().position(|a| a.url == text) {
                    self.remove_site(i);
                }
            }
            "remove_language" => {
                if let Some((from, to)) = text.split_once('_') {
                    translate::remove(from, to);
                }
            }
            "spelling" => self.data.settings.spelling = v.as_str().unwrap_or_default().into(),
            "ask_download" => {
                self.data.settings.ask_download = v.as_bool().unwrap_or(false);
                privacy::apply(&self.data.settings);
            }
            "notify_download" => self.data.settings.notify_download = v.as_bool().unwrap_or(true),
            "add_open_type" => {
                let kind = store::safe_file_type(&text);
                let refused = kind.is_none();
                if let Some(kind) = kind.filter(|k| !self.data.settings.open_types.contains(k)) {
                    self.data.settings.open_types.push(kind);
                }
                let types = serde_json::json!({ "types": self.data.settings.open_types, "refused": refused });
                self.send(id, "open_types", types);
            }
            "remove_open_type" => self.data.settings.open_types.retain(|k| *k != text),
            "small_window" => self.data.settings.small_window = v.as_bool().unwrap_or(false),
            "sleep_minutes" => self.data.settings.sleep_minutes = num as u64,
            "unload_minutes" => self.data.settings.unload_minutes = num as u64,
            "name" => self.data.spaces[e].name = text.chars().take(40).collect(),
            "hue" => {
                self.data.spaces[e].hue = num.clamp(0.0, 360.0) as f32;
                self.send_theme(id);
                self.data.changed.theme = true;
            }
            "intensity" => {
                self.data.spaces[e].intensity = num.clamp(0.0, 180.0) as f32;
                self.send_theme(id);
                self.data.changed.theme = true;
            }
            "colors" => {
                let hues = v.as_array().into_iter().flatten().filter_map(|x| x.as_f64());
                self.data.spaces[e].colors = hues.take(2).map(|h| h.clamp(0.0, 360.0) as f32).collect();
                self.data.changed.theme = true;
            }
            "grain" => {
                self.data.spaces[e].grain = num.clamp(0.0, 100.0) as f32;
                self.data.changed.theme = true;
            }
            "icon" => self.data.spaces[e].icon = num as usize % 10,
            key if self.privacy_setting(id, key, v) => {}
            _ => return,
        }
        self.data.dirty = true;
        // A settings page in another window must not reload while a slider moves here.
        if !self.data.changed.any() {
            self.data.changed.settings = true;
        }
    }
    fn language_changed(&mut self) {
        i18n::set_language(&self.data.settings.language);
        engine::announce(&i18n::engine_tag(&self.data.settings.language), &self.data.settings.spelling);
        self.data.changed.language = true;
        self.follow_language();
        self.reload_app_pages();
    }
    /// The sites get the new language the next time they load.
    pub(super) fn follow_language(&mut self) {
        self.d.follow_direction();
        for p in self.tabs.iter().filter(|o| !o.is_app_page()).filter_map(Tab::page) {
            p.announce_languages();
        }
        self.layout();
        self.invalidate();
    }
    pub fn engine_is_busy(&self, id: u64) {
        self.send(id, "engine_busy", true.into());
    }
    pub(super) fn reload_app_pages(&mut self) {
        let pages: Vec<_> = self.tabs.iter().filter(|o| o.is_app_page()).map(|o| o.id).collect();
        for id in pages {
            self.load(id);
        }
        self.title();
    }
    /// Adds a search engine, or changes the one named `old`. Returns whether it could be used.
    fn save_engine(&mut self, old: &str, x: SearchEngine) -> bool {
        let same = |a: &str, b: &str| !a.is_empty() && a.to_lowercase() == b.to_lowercase();
        let engines = &mut self.data.settings.engines;
        let taken = engines.iter().any(|e| e.name != old && (same(&e.name, &x.name) || same(&e.keyword, &x.keyword)));
        if !x.is_valid() || taken {
            return false;
        }
        let name = x.name.clone();
        match engines.iter_mut().find(|e| e.name == old) {
            Some(e) => *e = x,
            None => engines.push(x),
        }
        self.engine_renamed(old, &name);
        true
    }
    /// Spaces and settings refer to search engines by name. Without a new one, they use another.
    fn engine_renamed(&mut self, old: &str, new: &str) {
        if old.is_empty() {
            return;
        }
        for e in self.data.spaces.iter_mut().filter(|e| e.search_engine == old) {
            e.search_engine = new.into();
        }
        if self.data.settings.search_engine == old {
            let first = self.data.settings.engines.first().map_or(String::new(), |x| x.name.clone());
            self.data.settings.search_engine = if new.is_empty() { first } else { new.into() };
        }
    }
    /// Only with the dark theme: light sites are fine beside a light window.
    pub(super) fn apply_darkening(&self) {
        let s = &self.data.settings;
        // Not `self.dark()`, which is always true in private windows.
        let dark = s.theme == "dark" || s.theme != "light" && self.dark;
        engine::DARK_SITES.with_borrow_mut(|d| {
            (d.enabled, d.except) = (s.force_dark && dark, s.light_sites.clone());
        });
        for p in self.tabs.iter().filter_map(Tab::page) {
            p.refresh_darkening();
        }
    }
    /// Changes a setting from the address bar.
    pub(super) fn toggle_setting(&mut self, key: &str) {
        let now = serde_json::to_value(&self.data.settings).ok().and_then(|s| s[key].as_bool());
        self.set_from_bar(serde_json::json!({ "key": key, "value": !now.unwrap_or(false) }));
    }
    pub(super) fn set_from_bar(&mut self, message: serde_json::Value) {
        self.apply_setting(0, &message);
        let open: Vec<_> = self.tabs.iter().filter(|o| o.url == SETTINGS_URL).map(|o| o.id).collect();
        for id in open {
            self.load(id);
        }
    }
    fn apply_autofill(&self) {
        for p in self.tabs.iter().filter_map(Tab::page) {
            p.autofill(self.data.settings.autofill);
        }
    }
    fn reset_settings(&mut self) {
        let download_folder = std::mem::take(&mut self.data.settings.download_folder);
        let (passwords_moved, news) = (self.data.settings.passwords_moved, self.data.settings.news.clone());
        let default = default_space(self.current_space);
        let space = &mut self.data.spaces[self.current_space];
        (space.hue, space.intensity) = (default.hue, default.intensity);
        (space.colors, space.grain) = (vec![], 0.0);
        self.set_home_background("");
        self.replace_settings(Settings { download_folder, passwords_moved, news, ..Default::default() });
    }
    /// Uses other settings at once, whichever ones have changed.
    pub(super) fn replace_settings(&mut self, new: Settings) {
        let old = std::mem::replace(&mut self.data.settings, new);
        let s = &self.data.settings;
        let filters = |s: &Settings| {
            let lists = (s.block_cookie_notices, s.block_annoyances, s.block_languages.clone(), s.block_lists.clone());
            (lists, s.own_rules.clone())
        };
        let (lists, language) = (filters(&old) != filters(s), old.language != s.language || old.spelling != s.spelling);
        (self.data.changed.settings, self.data.changed.theme) = (true, true);
        self.data.dirty = true;
        shortcuts::apply(&self.data.settings.shortcuts);
        self.hide_part();
        privacy::apply(&self.data.settings);
        if lists {
            self.lists_changed();
        }
        self.apply_other_cookies();
        crate::engine_files::mark(&self.data.settings.clear_on_close);
        self.apply_autofill();
        self.apply_autoplay();
        self.update_tiles();
        self.scroll = 0.0;
        self.rescale();
        self.layout();
        self.refresh_theme();
        if language {
            self.language_changed();
        }
    }
}

/// Names of the icon files on disk, read once for a whole list.
pub(super) struct SavedIcons(HashSet<std::ffi::OsString>);
impl SavedIcons {
    pub fn read() -> Self {
        let files = std::fs::read_dir(store::profile_dir().join("icons"));
        SavedIcons(files.into_iter().flatten().flatten().map(|f| f.file_name()).collect())
    }
    pub fn name(&self, url: &str) -> Option<String> {
        let path = icon_path(url);
        path.file_name().filter(|n| self.0.contains(*n)).map(|n| n.to_string_lossy().into_owned())
    }
}

/// Inserts the shared parts and the data into an app page.
/// `<` is escaped so a title cannot close the script element.
pub(super) fn fill(html: &str, data: &serde_json::Value) -> String {
    let html = html
        .replace("/*CSS*/", include_str!("../../../pages/pages.css"))
        .replace("/*SHARED*/", include_str!("../../../pages/pages.js"));
    html.replace("/*DATA*/null", &data.to_string().replace('<', "\\u003c"))
}

fn translations() -> serde_json::Value {
    let entry = |(from, to, size)| serde_json::json!({ "from": from, "to": to, "size": size });
    translate::installed().into_iter().map(entry).collect()
}

#[cfg(test)]
mod tests {
    /// Fails when a dependency changes without its entry in `licenses.json`.
    #[test]
    fn licenses_match_dependencies() {
        let j: serde_json::Value = serde_json::from_str(include_str!("../../licenses.json")).unwrap();
        let lock = include_str!("../../Cargo.lock").replace('\r', "");
        for c in j["components"].as_array().unwrap() {
            let (name, version) = (c["name"].as_str().unwrap(), c["version"].as_str().unwrap());
            assert!(j["texts"][c["text"].as_u64().unwrap() as usize].is_string(), "{name}");
            if !version.is_empty() {
                assert!(lock.contains(&format!("name = \"{name}\"\nversion = \"{version}\"\n")), "{name} {version}");
            }
        }
    }
    #[test]
    fn legal_texts_have_the_same_parts() {
        for (text, changes) in super::LEGAL.iter().zip([super::LEGAL_FR, super::LEGAL_EN]) {
            for [from, _] in changes {
                assert_eq!(text.matches(from).count(), 1, "{from}");
            }
        }
        for text in [super::legal_text(true), super::legal_text(false)] {
            assert!(!["WebView2", "SmartScreen", "Windows"].iter().any(|w| text.contains(w)));
        }
        let parts = |s: &str| -> Vec<String> {
            s.lines()
                .filter(|l| l.starts_with("# ") || l.starts_with("## "))
                .map(|l| if l.starts_with("## ") { "##".into() } else { l.into() })
                .collect()
        };
        assert_eq!(parts(include_str!("../../../legal/fr.md")), parts(include_str!("../../../legal/en.md")));
    }
}
