//! What all windows share. `window::with_app` lends it to the window that runs.
use super::*;

#[derive(Default)]
pub struct Data {
    pub env: Option<ICoreWebView2Environment>,
    pub settings: Settings,
    pub(super) spaces: Vec<Space>,
    pub(super) favorites: Vec<Favorite>,
    /// Pages to read later, the last one added first.
    pub(super) reading: Vec<Reading>,
    pub(super) history: Vec<Visit>,
    pub(super) downloads: Vec<Download>,
    pub(super) closed: Vec<Closed>,
    pub(super) logins: Vec<passwords::Login>,
    /// When Windows Hello last opened the list of passwords.
    pub(super) unlocked: Option<Instant>,
    /// Whether this computer has Windows Hello, once it has been asked.
    pub(super) hello: Option<bool>,
    /// Windows Hello is on screen.
    pub(super) verifying: bool,
    /// The passwords of the engine are now in `logins`, so it must delete its own.
    pub(super) engine_passwords_read: bool,
    pub(super) extensions: Vec<Extension>,
    /// The engine gave its list of extensions since Lys started.
    pub(super) extensions_listed: bool,
    /// Hosts whose certificate was refused since Lys opened.
    pub(super) bad_certificates: HashSet<String>,
    /// Pages of closed tabs, kept until their downloads finish.
    pub(super) lingering: Vec<Lingering>,
    pub(super) services: Vec<Service>,
    /// Profiles of spaces that have the same extensions as the shared one.
    pub(super) matched: HashSet<String>,
    /// Tab ids are unique across windows.
    pub(super) next_id: u64,
    pub(super) importing: bool,
    /// Title of the setting that the settings page shows when it opens.
    pub(super) wanted_setting: &'static str,
    pub(super) default_icons_removed: bool,
    /// Windows opens links with Lys.
    pub is_default: bool,
    /// Whether this computer is counted, or nothing until the user has chosen.
    pub counted: Option<bool>,
    /// Version of Lys that waits to be installed.
    pub update: Option<String>,
    /// Number of open windows.
    pub windows: usize,
    /// The last normal window, when only private ones are left.
    pub last_window: Option<SavedWindow>,
    pub(super) usage: crate::usage::Usage,
    pub sync: sync::SyncState,
    pub dirty: bool,
    pub changed: Changes,
}

/// What `Ctrl+Shift+T` opens again.
#[derive(Clone)]
pub enum Closed {
    Tab(SavedTab),
    Window(SavedWindow),
    Space(DeletedSpace),
}

/// Only pinned tabs stay in the window, for those who start with a new tab. Returns the others, which can be reopened.
fn keep_pinned(w: &mut SavedWindow) -> Vec<Closed> {
    let (pinned, others): (Vec<_>, Vec<_>) = std::mem::take(&mut w.tabs).into_iter().partition(|o| o.pinned || o.kept);
    (w.tabs, w.active) = (pinned, 0);
    others.into_iter().filter(|o| o.url.starts_with("http")).rev().map(Closed::Tab).collect()
}
/// Drops what no longer fits together: folders inside themselves, and split views with a single tab.
fn check_groups(w: &mut SavedWindow, spaces: usize) {
    let parents: HashMap<u64, u64> = w.folders.iter().map(|f| (f.id, f.parent)).collect();
    for f in &mut w.folders {
        f.space = f.space.min(spaces - 1);
        let (mut up, mut steps) = (f.parent, 0);
        while let Some(next) = parents.get(&up).filter(|_| steps <= parents.len()) {
            (up, steps) = (*next, steps + 1);
        }
        if up != 0 || steps > parents.len() {
            f.parent = 0;
        }
    }
    let mut members: HashMap<u64, usize> = HashMap::new();
    for o in &mut w.tabs {
        if !parents.contains_key(&o.folder) {
            o.folder = 0;
        }
        *members.entry(o.split).or_default() += 1;
    }
    w.splits.retain(|s| s.id != 0 && members.get(&s.id).is_some_and(|n| *n > 1));
    for o in &mut w.tabs {
        if !w.splits.iter().any(|s| s.id == o.split) {
            o.split = 0;
        }
    }
}

/// How a space looks before any change, from its place in the list.
pub(super) fn default_space(i: usize) -> Space {
    Space {
        name: if i == 0 { t("personal") } else { format!("{} {}", t("space"), i + 1) },
        icon: i % 10,
        hue: (DEFAULT_HUE + i as f32 * 105.0) % 360.0,
        ..Default::default()
    }
}

/// What the other windows must update after one of them has run.
#[derive(Default)]
pub struct Changes {
    pub layout: bool,
    pub theme: bool,
    pub language: bool,
    pub settings: bool,
    pub favorites: bool,
    pub history: bool,
    pub downloads: bool,
    pub icons: bool,
    pub extensions: bool,
    pub logins: bool,
    pub spaces: Option<SpaceChange>,
}
impl Changes {
    pub fn any(&self) -> bool {
        self.layout
            || self.theme
            || self.language
            || self.settings
            || self.favorites
            || self.history
            || self.downloads
            || self.icons
            || self.extensions
            || self.logins
            || self.spaces.is_some()
    }
}

pub(super) struct Download {
    pub saved: SavedDownload,
    pub tab: u64,
    /// Listed in private windows only, and never saved.
    pub private: bool,
    /// Present while the engine is still writing the file.
    pub operation: Option<ICoreWebView2DownloadOperation>,
    pub speed: Option<Speed>,
}

/// How fast a download goes, from two looks at it.
pub(super) struct Speed {
    at: Instant,
    received: i64,
    /// Bytes per second, zero until the second look.
    rate: f64,
}
impl Download {
    /// Compares what has arrived with the last time.
    pub fn measure(&mut self) {
        if self.saved.state != DownloadState::Running {
            self.speed = None;
            return;
        }
        let received = self.saved.received;
        let Some(s) = &mut self.speed else {
            self.speed = Some(Speed { at: Instant::now(), received, rate: 0.0 });
            return;
        };
        let time = s.at.elapsed().as_secs_f64();
        if time >= 0.4 {
            let rate = (received - s.received).max(0) as f64 / time;
            // The last seconds count more, without making the time left jump.
            let rate = if s.rate > 0.0 { s.rate * 0.7 + rate * 0.3 } else { rate };
            *s = Speed { at: Instant::now(), received, rate };
        }
    }
    /// Seconds left at this speed, when the size is known.
    pub fn time_left(&self) -> Option<f64> {
        let s = self.speed.as_ref().filter(|s| s.rate > 0.0 && self.saved.total > 0)?;
        Some((self.saved.total - self.saved.received).max(0) as f64 / s.rate).filter(|t| *t < 360_000.0)
    }
}

pub(super) struct Lingering {
    pub tab: u64,
    pub private: bool,
    pub page: Page,
}

impl Data {
    /// The last normal window, closed while others kept Lys running. It comes back as it does when Lys starts.
    pub fn reopen_window(&mut self) -> Option<SavedWindow> {
        let mut w = self.last_window.take()?;
        if self.settings.startup == "new" {
            self.closed.extend(keep_pinned(&mut w));
            check_groups(&mut w, self.spaces.len());
        }
        Some(w)
    }
    /// Reads the saved files. Also returns the windows to open, at least one.
    pub fn load(s: Session) -> (Self, Vec<SavedWindow>) {
        // Kinds of items whose file is missing or damaged, which is not the same as empty.
        let mut lost = vec![];
        let mut spaces = s.spaces;
        if spaces.is_empty() {
            lost.extend(["setting", "space", "folder", "tab", "order"]);
        }
        if spaces.is_empty() {
            spaces.push(default_space(0));
        }
        for i in 0..spaces.len() {
            if spaces[i].id == 0 {
                spaces[i].id = spaces::new_space_id(&spaces);
            }
            if spaces[i].uid == 0 {
                spaces[i].uid = store::new_uid();
            }
        }
        crate::shortcuts::apply(&s.settings.shortcuts);
        spaces::apply_sites(&spaces);
        spaces::forget_old_profiles(&spaces);
        let mut main = s.main;
        if main.recent.is_empty() {
            main.recent = spaces.iter().map(|e| e.active).collect();
        }
        let mut windows = vec![main];
        windows.extend(s.more_windows);
        let mut closed = vec![];
        if s.settings.startup == "new" {
            // Only pinned tabs come back, in a single window. The others can still be reopened.
            let (mut tabs, mut folders) = (vec![], vec![]);
            for w in &mut windows {
                closed.extend(keep_pinned(w));
                tabs.append(&mut w.tabs);
                folders.append(&mut w.folders);
            }
            windows.truncate(1);
            (windows[0].tabs, windows[0].folders, windows[0].active) = (tabs, folders, 0);
        }
        for w in &mut windows {
            check_groups(w, spaces.len());
        }
        for f in windows.iter_mut().flat_map(|w| &mut w.folders).filter(|f| f.uid == 0) {
            f.uid = store::new_uid();
        }
        let ids = |w: &SavedWindow| {
            let groups = w.folders.iter().map(|f| f.id).chain(w.splits.iter().map(|s| s.id));
            w.tabs.iter().map(|o| o.id).chain(groups).max()
        };
        let mut next_id = windows.iter().filter_map(ids).max().unwrap_or(0) + 1;
        let mut known = HashSet::new();
        for o in windows.iter_mut().flat_map(|w| &mut w.tabs) {
            o.space = o.space.min(spaces.len() - 1);
            if !known.insert(o.id) {
                o.id = next_id;
                next_id += 1;
            }
        }
        privacy::apply(&s.settings);
        let downloads: Vec<SavedDownload> = store::load("downloads.json").unwrap_or_default();
        let downloads = downloads.into_iter().map(|mut saved| {
            // Nothing can still be running from a previous session.
            if saved.is_active() {
                saved.state = DownloadState::Stopped;
            }
            Download { saved, tab: 0, private: false, operation: None, speed: None }
        });
        let mut logins = passwords::load();
        let engine_passwords_read = !s.settings.passwords_moved && passwords::take_from_engine(&mut logins);
        let history = store::load("history.json");
        let favorites = store::load("favorites.json");
        let reading = store::load("reading.json");
        for (missing, kind) in
            [(history.is_none(), "visit"), (favorites.is_none(), "favorite"), (reading.is_none(), "reading")]
        {
            lost.extend(missing.then_some(kind));
        }
        let data = Data {
            settings: s.settings,
            spaces,
            closed,
            logins,
            engine_passwords_read,
            extensions: crate::extensions::load(),
            next_id,
            downloads: downloads.collect(),
            history: history.unwrap_or_default(),
            favorites: favorites.unwrap_or_default(),
            reading: reading.unwrap_or_default(),
            sync: sync::SyncState::load(&lost),
            ..Default::default()
        };
        (data, windows)
    }

    /// `windows` holds the normal windows only.
    pub fn save(&mut self, mut windows: Vec<SavedWindow>) {
        self.dirty = false;
        let frequent = if self.settings.show_frequent { store::frequent_sites(&self.history, &[], 6) } else { vec![] };
        taskbar::update(&frequent);
        if windows.is_empty() {
            windows.extend(self.last_window.clone());
        }
        self.sync.items = self.list_items(&windows);
        let mut windows = windows.into_iter();
        let s = Session {
            settings: self.settings.clone(),
            spaces: self.spaces.clone(),
            main: windows.next().unwrap_or_default(),
            more_windows: windows.collect(),
        };
        if let Ok(o) = serde_json::to_vec(&s) {
            store::write("session.json", &o);
        }
        if let Ok(o) = serde_json::to_vec(&self.history) {
            store::write("history.json", &o);
        }
        if let Ok(o) = serde_json::to_vec(&self.favorites) {
            store::write("favorites.json", &o);
        }
        if let Ok(o) = serde_json::to_vec(&self.reading) {
            store::write("reading.json", &o);
        }
        let downloads: Vec<_> = self.downloads.iter().filter(|d| !d.private).map(|d| &d.saved).collect();
        if let Ok(o) = serde_json::to_vec(&downloads) {
            store::write("downloads.json", &o);
        }
    }

    pub fn measured(&mut self, v: Vec<crate::usage::Process>) {
        self.usage.update(v);
    }
    /// Forgets the private downloads once the last private window is closed.
    pub fn end_private(&mut self) {
        for d in self.downloads.iter().filter(|d| d.private) {
            if let Some(o) = &d.operation {
                engine::cancel_download(o);
            }
        }
        self.downloads.retain(|d| !d.private);
        self.lingering.retain(|l| !l.private);
    }
    /// Stops the downloads of the last normal window.
    pub fn lingering_ended(&mut self) {
        for d in self.downloads.iter_mut().filter(|d| !d.private && d.operation.is_some()) {
            d.operation = None;
            d.saved.state = DownloadState::Stopped;
        }
        self.lingering.retain(|l| l.private);
    }
    /// Closed tabs keep the place of their space.
    pub(super) fn renumber(&mut self, c: SpaceChange) {
        let windows = self.last_window.iter_mut().chain(self.closed.iter_mut().filter_map(|x| match x {
            Closed::Window(w) => Some(w),
            _ => None,
        }));
        for w in windows {
            w.space = c.place(w.space);
            for o in &mut w.tabs {
                o.space = c.place(o.space);
            }
        }
        for x in &mut self.closed {
            if let Closed::Tab(o) = x {
                o.space = c.place(o.space);
            }
        }
    }
    pub fn space_count(&self) -> usize {
        self.spaces.len()
    }
    /// Places in `downloads` of those that are not complete, by whether they are private.
    pub fn running_downloads(&self, wanted: impl Fn(bool) -> bool) -> Vec<usize> {
        let running = self.downloads.iter().enumerate().filter(|(_, d)| d.operation.is_some() && wanted(d.private));
        running.map(|x| x.0).collect()
    }
    pub(super) fn is_downloading(&self, tab: u64) -> bool {
        self.downloads.iter().any(|d| d.tab == tab && d.operation.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repairs_groups() {
        let folder = |id, parent| Folder { id, parent, space: 9, ..Default::default() };
        let tab = |id, folder, split| SavedTab { id, folder, split, ..Default::default() };
        let mut w = SavedWindow {
            folders: vec![folder(10, 0), folder(11, 10), folder(12, 13), folder(13, 12), folder(14, 99)],
            tabs: vec![tab(1, 11, 20), tab(2, 99, 20), tab(3, 0, 21), tab(4, 0, 22)],
            splits: [20, 21].map(|id| Split { id, ..Default::default() }).into(),
            ..Default::default()
        };
        check_groups(&mut w, 2);
        assert_eq!(w.folders.iter().map(|f| f.parent).collect::<Vec<_>>(), [0, 10, 0, 0, 0]);
        assert!(w.folders.iter().all(|f| f.space == 1));
        assert_eq!(w.tabs.iter().map(|o| (o.folder, o.split)).collect::<Vec<_>>(), [(11, 20), (0, 20), (0, 0), (0, 0)]);
        assert_eq!(w.splits.len(), 1);
    }
}
