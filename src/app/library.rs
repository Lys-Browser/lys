//! Favorites and downloads.
use super::popups::{Item, Target, download_detail};
use super::*;
use crate::colors;
use crate::import::{self, Choice, FoundSettings};
use base64::Engine;

impl App {
    pub(super) fn open_in_background(&mut self, url: &str) {
        let id = self.add_tab(url, Some(self.active));
        self.wake(id);
        self.invalidate();
    }
    pub(super) fn favorite_index(&self, url: &str) -> Option<usize> {
        self.favorites().iter().position(|f| f.url == url)
    }
    pub(super) fn favorites_changed(&mut self) {
        self.data.dirty = true;
        self.data.changed.favorites = true;
        self.measure_favorites();
        self.update_tiles();
        self.layout();
        self.refresh_lists(FAVORITES_URL);
        self.invalidate();
    }
    /// Opens every tab of the space again later, from one folder.
    pub(super) fn favorite_all_tabs(&mut self) {
        let space = self.current_space;
        let open = self.tabs.iter().filter(|o| o.is_site() && (o.space == space || o.pinned));
        let mut tabs: Vec<(String, String)> = vec![];
        for o in open {
            if !tabs.iter().any(|x| x.0 == o.url) {
                tabs.push((o.url.clone(), o.name()));
            }
        }
        if tabs.is_empty() {
            return;
        }
        let name = t("tabs_of").replace("{0}", &i18n::today());
        let taken = |n: &str, v: &[Favorite]| v.iter().any(|f| f.folder.first().is_some_and(|x| x == n));
        let mut folder = name.clone();
        let mut n = 2;
        while taken(&folder, self.favorites()) {
            folder = format!("{name} ({n})");
            n += 1;
        }
        // The same page may already be a favorite elsewhere, which keeps its place.
        for (url, title) in tabs {
            let known = self.favorite_index(&url).map(|i| self.favorites()[i].clone());
            let tags = known.map_or(vec![], |f| f.tags);
            self.favorites_mut().push(Favorite { url, title, folder: vec![folder.clone()], tags });
        }
        self.favorites_changed();
        self.open_app_page(FAVORITES_URL);
    }
    pub(super) fn is_to_read(&self, url: &str) -> bool {
        self.data.reading.iter().any(|x| x.url == url)
    }
    pub(super) fn read_later(&mut self, url: String, title: String) {
        self.data.reading.retain(|x| x.url != url);
        self.data.reading.insert(0, Reading { url, title, time: store::now(), read: false });
        self.reading_changed();
    }
    pub(super) fn toggle_reading(&mut self, id: u64) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]).filter(|o| o.is_site()) else { return };
        let (url, title) = (o.url.clone(), o.name());
        if !self.is_to_read(&url) {
            return self.read_later(url, title);
        }
        self.data.reading.retain(|x| x.url != url);
        self.reading_changed();
    }
    pub(super) fn reading_changed(&mut self) {
        (self.data.dirty, self.data.changed.favorites) = (true, true);
        self.refresh_lists(READING_URL);
    }
    pub(super) fn update_tiles(&mut self) {
        if self.private {
            return;
        }
        if let Some(v) = &self.data.settings.home_sites {
            self.tiles.clone_from(v);
            return;
        }
        self.tiles = self.favorites().iter().filter(|f| f.folder.is_empty()).take(ui::HOME_TILES).cloned().collect();
        if self.data.settings.show_frequent {
            let n = ui::HOME_TILES - self.tiles.len();
            self.tiles.extend(store::frequent_sites(&self.data.history, self.favorites(), n));
        }
    }
    /// Changes the sites of the new tab page, which no longer follow the favorites after that.
    pub(super) fn change_tiles(&mut self, change: impl FnOnce(&mut Vec<Favorite>)) {
        let mut v: Vec<_> = self.tiles.iter().map(|f| Favorite { folder: vec![], tags: vec![], ..f.clone() }).collect();
        change(&mut v);
        self.set_tiles(Some(v));
    }
    /// `None` brings the favorites and the frequent sites back.
    pub(super) fn set_tiles(&mut self, v: Option<Vec<Favorite>>) {
        self.data.settings.home_sites = v.map(|mut v| {
            v.truncate(ui::MAX_TILES);
            v
        });
        (self.data.dirty, self.data.changed.settings) = (true, true);
        self.update_tiles();
        for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
            self.send(o.id, "home_sites", self.home_sites());
        }
        self.invalidate();
    }
    pub(super) fn home_sites(&self) -> serde_json::Value {
        serde_json::json!({ "own": self.data.settings.home_sites.is_some(), "list": self.tiles, "max": ui::MAX_TILES })
    }
    pub(super) fn add_tile(&mut self, address: &str) {
        let Some(url) = parse_address(address).filter(|u| u.starts_with("http")) else { return };
        if !self.tiles.iter().any(|f| f.url == url) {
            self.change_tiles(|v| v.push(Favorite { url, title: String::new(), folder: vec![], tags: vec![] }));
        }
    }
    pub(super) fn rename_tile(&mut self, i: usize, name: &str) {
        let name = name.trim().chars().take(80).collect();
        if self.tiles.get(i).is_some_and(|f| ui::favorite_name(f) != name) {
            self.change_tiles(|v| v[i].title = name);
        }
    }
    pub fn drag_tile(&mut self, x: f32, y: f32) {
        let Some((from, start, moved)) = self.tile_drag else { return };
        if !moved && (x - start.0).hypot(y - start.1) < 6.0 {
            return;
        }
        let to = if let Zone::HomeTile(to) = self.hit_test(x, y) { to } else { from };
        if to != from && from.max(to) < self.tiles.len() {
            self.change_tiles(|v| {
                let x = v.remove(from);
                v.insert(to, x);
            });
        }
        self.tile_drag = Some((to, start, true));
    }
    pub(super) fn set_home_background(&mut self, v: &str) {
        if v != "picture" {
            let _ = std::fs::remove_file(store::profile_dir().join(store::HOME_PICTURE));
        }
        self.data.settings.home_background =
            if v == "picture" || colors::parse(v).is_some() { v.into() } else { String::new() };
        self.home_picture = None;
        (self.data.dirty, self.data.changed.settings) = (true, true);
        self.invalidate();
    }
    pub(super) fn home_picture_ready(&mut self, id: u64, ok: bool) {
        if ok {
            self.set_home_background("picture");
        }
        self.send(id, "home_background", if ok { "picture".into() } else { serde_json::Value::Null });
        self.send_home_preview(id);
    }
    /// Shows the settings page the picture that is in use.
    pub(super) fn send_home_preview(&self, id: u64) {
        let picture = std::fs::read(store::profile_dir().join(store::HOME_PICTURE)).ok();
        if let Some(v) = picture.and_then(|v| crate::draw::shrink(&v, 240).ok()) {
            let url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(v));
            self.send(id, "home_preview", url.into());
        }
    }
    /// Reads another browser in the background. `Event::Imported` follows.
    pub(super) fn import(&mut self, id: u64, dir: &str, choice: Choice) {
        let source = import::sources().into_iter().find(|s| s.dir.to_string_lossy() == dir);
        if let Some(source) = source.filter(|_| !self.data.importing) {
            self.data.importing = true;
            window::import(id, source, choice, t("other_favorites"));
        }
    }
    /// Adds what was read, without duplicates, then tells the page how many entries are new.
    pub(super) fn imported(&mut self, id: u64, v: Imported) {
        self.data.importing = false;
        let mut known: HashSet<String> = self.favorites().iter().map(|f| f.url.clone()).collect();
        let favorites: Vec<_> = v.favorites.into_iter().filter(|f| known.insert(f.url.clone())).collect();
        let mut known: HashSet<String> = self.tabs.iter().map(|o| o.url.clone()).collect();
        let tabs: Vec<_> = v.tabs.into_iter().filter(|o| known.insert(o.url.clone())).collect();
        let mut count = serde_json::json!({ "favorites": favorites.len(), "tabs": tabs.len(), "failed": v.failed });
        self.favorites_mut().extend(favorites);
        let names = if tabs.is_empty() { vec![] } else { v.spaces };
        let spaces: Vec<_> = names.iter().map(|n| self.space_named(n)).collect();
        for o in tabs {
            let (id, space) = (self.data.next_id, spaces.get(o.space).copied().unwrap_or(self.current_space));
            self.data.next_id += 1;
            self.tabs.push(Tab::new(SavedTab { id, space, ..o }));
        }
        count["history"] = self.merge_history(v.history).into();
        count["settings"] = self.apply_imported(v.settings).into();
        count["values"] = serde_json::json!(self.data.settings);
        self.icon_cache.clear();
        self.favorites_changed();
        self.refresh_lists(HISTORY_URL);
        (self.data.changed.history, self.data.changed.settings, self.data.changed.icons) = (true, true, true);
        self.send(id, "imported", count);
    }
    /// Space with this name, made when it does not exist and there is room for it.
    fn space_named(&mut self, name: &str) -> usize {
        let n = self.data.spaces.len();
        if let Some(i) = self.data.spaces.iter().position(|s| s.name == name) {
            return i;
        }
        if name.is_empty() || n >= MAX_SPACES {
            return self.current_space;
        }
        self.data.spaces.push(Space {
            uid: store::new_uid(),
            name: name.chars().take(40).collect(),
            ..default_space(n)
        });
        self.data.changed.layout = true;
        n
    }
    fn merge_history(&mut self, visits: Vec<Visit>) -> usize {
        let mut known: HashMap<String, usize> =
            self.data.history.iter().enumerate().map(|(i, x)| (x.url.clone(), i)).collect();
        let before = self.data.history.len();
        for x in visits {
            match known.get(&x.url) {
                Some(&i) => {
                    let y = &mut self.data.history[i];
                    (y.count, y.time) = (y.count.max(x.count), y.time.max(x.time));
                }
                None => {
                    known.insert(x.url.clone(), self.data.history.len());
                    self.data.history.push(x);
                }
            }
        }
        let added = self.data.history.len() - before;
        self.data.history.sort_by_key(|x| x.time);
        self.data.history.drain(..self.data.history.len().saturating_sub(MAX_HISTORY));
        added
    }
    fn apply_imported(&mut self, v: FoundSettings) -> usize {
        let mut n = 0;
        let known = |x: &&str| self.data.settings.engines.iter().any(|e| e.name == *x);
        if let Some(x) = v.search_engine.filter(|x| *x != self.data.settings.search_engine).filter(known) {
            self.data.settings.search_engine = x.into();
            n += 1;
        }
        if let Some(x) = v.startup.filter(|x| *x != self.data.settings.startup) {
            self.data.settings.startup = x.into();
            n += 1;
        }
        if let Some(x) = v.home_page.filter(|x| *x != self.data.settings.home_page) {
            self.data.settings.home_page = x;
            n += 1;
        }
        if let Some(x) = v.favorites_bar.filter(|x| *x != self.data.settings.show_favorites) {
            self.data.settings.show_favorites = x;
            n += 1;
        }
        if let Some(x) = v.download_folder.filter(|x| *x != self.download_folder() && std::path::Path::new(x).is_dir())
        {
            self.folder_picked(&x);
            n += 1;
        }
        n
    }
    /// Opens several sites at once. They stay unloaded until they are selected.
    pub(super) fn open_all(&mut self, sites: &[Favorite]) {
        for f in sites.iter().rev() {
            let id = self.add_tab(&f.url, Some(self.active));
            if let Some(o) = self.tab_mut(id) {
                o.title = f.title.clone();
            }
        }
        self.data.dirty = true;
        self.invalidate();
    }
    /// Overall progress of running downloads, shown under the toolbar button.
    pub(super) fn download_progress(&self) -> Option<f32> {
        let running = || self.listed_downloads().map(|d| &d.saved).filter(|d| d.state == DownloadState::Running);
        running().next()?;
        let (received, total) =
            running().filter(|d| d.total > 0).fold((0.0, 0.0), |(r, t), d| (r + d.received as f32, t + d.total as f32));
        // A short mark when the size is unknown.
        Some(if total > 0.0 { (received / total).clamp(0.0, 1.0) } else { 0.3 })
    }
    pub(super) fn listed_downloads(&self) -> impl DoubleEndedIterator<Item = &Download> {
        self.data.downloads.iter().filter(|d| d.private == self.private)
    }
    pub(super) fn download_started(&mut self, tab: u64, operation: ICoreWebView2DownloadOperation) {
        let hidden = || self.data.lingering.iter().find(|l| l.tab == tab).map(|l| l.private);
        let Some(private) = self.has_tab(tab).then_some(self.private).or_else(hidden) else {
            return engine::cancel_download(&operation);
        };
        let id = self.data.downloads.iter().map(|d| d.saved.id).max().unwrap_or(0) + 1;
        let saved = SavedDownload {
            id,
            path: String::new(),
            state: DownloadState::Running,
            received: 0,
            total: 0,
            time: store::now(),
            url: String::new(),
            open: false,
            held: false,
        };
        let _ = engine::watch_download(&operation, id);
        window::check_download(id);
        self.data.downloads.push(Download { saved, tab, private, operation: Some(operation), speed: None });
        if self.data.downloads.len() > MAX_DOWNLOADS {
            if let Some(i) = self.data.downloads.iter().position(|d| d.operation.is_none()) {
                self.data.downloads.remove(i);
            }
        }
        self.close_if_empty(tab);
        // A short download can end before its events are connected.
        self.download_changed(id);
    }
    /// A link that opened a new tab only to download a file leaves nothing to show there.
    pub(super) fn close_if_empty(&mut self, tab: u64) {
        if self.index_of(tab).is_some_and(|i| self.tabs[i].url.is_empty() || self.tabs[i].only_downloads) {
            self.close_tab(tab);
        }
    }
    /// A closed page no longer reports its downloads, so it stays hidden until they end.
    pub(super) fn keep_downloading(&mut self, i: usize) {
        let o = &mut self.tabs[i];
        if self.data.is_downloading(o.id) {
            if let Some(page) = o.page.take() {
                page.visible(false);
                page.mute();
                self.data.lingering.push(Lingering { tab: o.id, private: self.private, page });
            }
        }
    }
    pub(super) fn download_changed(&mut self, id: u64) {
        let Some(i) = self.data.downloads.iter().position(|d| d.saved.id == id) else { return };
        let d = &mut self.data.downloads[i];
        let Some(o) = &d.operation else { return };
        engine::read_download(o, &mut d.saved);
        d.measure();
        if !d.saved.is_active() {
            d.saved.held = false;
            let (file, private) = (d.saved.clone(), d.private);
            self.download_ended(i);
            if file.state == DownloadState::Done {
                self.download_done(&file, private);
            }
        }
        self.downloads_changed();
    }
    /// The engine never says that it waits for an answer, so this looks from time to time.
    pub(super) fn check_download(&mut self, id: u64) {
        self.download_changed(id);
        let Some(d) = self.data.downloads.iter_mut().find(|d| d.saved.id == id && d.operation.is_some()) else {
            return;
        };
        let was_held = d.saved.held;
        d.saved.held = d.saved.is_held();
        window::check_download(id);
        if d.saved.held && !was_held {
            let name = d.saved.file_name().to_string();
            self.downloads_changed();
            if self.popover.is_any_open() || !(self.is_hidden_test() || window::is_foreground(self.hwnd)) {
                return;
            }
            let answer = |keep: bool| Target::Call(Box::new(move |a: &mut App| a.answer_held(id, keep)));
            let v = vec![
                Item::info("\u{E7BA}", name, ""),
                Item::info("", t("download_held"), ""),
                Item::info("", t("download_held_hint"), ""),
                Item::separator(),
                Item::new("\u{E73E}", t("download_keep"), "", answer(true)),
                Item::new("\u{E74D}", t("download_discard"), "", answer(false)),
            ];
            self.show_items(PopoverKind::Question, v);
        }
    }
    pub(super) fn answer_held(&mut self, id: u64, keep: bool) {
        let Some(i) = self.data.downloads.iter().position(|d| d.saved.id == id && d.saved.held) else { return };
        let d = &mut self.data.downloads[i];
        d.saved.held = false;
        let kept = keep && store::hold_file(&d.saved.path);
        let (path, url) = (d.saved.path.clone(), d.saved.url.clone());
        if let Some(o) = &d.operation {
            engine::cancel_download(o);
        }
        d.saved.state = DownloadState::Stopped;
        self.download_ended(i);
        if kept {
            window::give_back_file(id, path, url);
        }
        self.downloads_changed();
    }
    pub(super) fn download_kept(&mut self, id: u64, ok: bool) {
        let Some(d) = self.data.downloads.iter_mut().find(|d| d.saved.id == id).filter(|_| ok) else { return };
        d.saved.state = DownloadState::Done;
        let (file, private) = (d.saved.clone(), d.private);
        self.download_done(&file, private);
        self.downloads_changed();
    }
    fn download_done(&self, file: &SavedDownload, private: bool) {
        let settings = &self.data.settings;
        let kind = store::safe_file_type(&file.file_type());
        let wanted = file.open || kind.is_some_and(|k| settings.open_types.contains(&k));
        if wanted && window::open_file(&file.path) || !settings.notify_download {
            return;
        }
        let _ = notifications::download_ended(&file.path, file.file_name(), private);
    }
    pub(super) fn download_ended(&mut self, i: usize) {
        self.data.downloads[i].operation = None;
        let downloads = &self.data.downloads;
        self.data.lingering.retain(|x| downloads.iter().any(|d| d.tab == x.tab && d.operation.is_some()));
    }
    pub(super) fn downloads_changed(&mut self) {
        self.data.dirty = true;
        self.data.changed.downloads = true;
        self.refresh_popover();
        // The question about closing has no reason left.
        if self.removing.is_none()
            && self.popover.is_open(PopoverKind::Question)
            && !self.data.downloads.iter().any(|d| d.operation.is_some())
        {
            self.close_popover();
        }
        self.refresh_lists(DOWNLOADS_URL);
    }
    /// Asks before closing this window, or all of them, as it would stop these downloads.
    pub fn ask_to_leave(&mut self, all: bool, stopped: Vec<usize>) {
        let mut v = vec![
            Item::info("\u{E7BA}", t("closing_downloads").replace("{0}", &stopped.len().to_string()), ""),
            Item::info("", t("closing_stops"), ""),
        ];
        for d in stopped.iter().take(4).map(|i| &self.data.downloads[*i].saved) {
            let line = Item::info("\u{E7C3}", d.file_name().into(), download_detail(d));
            v.push(if let Some(p) = d.progress() { line.with_progress(p) } else { line });
        }
        v.push(Item::separator());
        let stay = v.len();
        v.push(Item::new("\u{E896}", t("closing_stay"), "", Target::Call(Box::new(|_| ()))));
        let leave = move |a: &mut App| window::leave_now(a.hwnd, all);
        v.push(Item::new("\u{E711}", t("closing_leave"), "", Target::Call(Box::new(leave))));
        self.show_items(PopoverKind::Question, v);
        self.popover.selected = Some(stay);
    }
}
