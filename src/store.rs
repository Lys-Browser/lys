//! Settings, session and history, stored in the profile directory.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows::{Win32::UI::Shell::AssocIsDangerous, core::HSTRING};

const TOOLBAR: [&str; 6] = ["back", "forward", "reload", "address", "extensions", "downloads"];

/// A site kept beside the page.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub struct WebPanel {
    pub url: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub language: String,
    pub theme: String,
    pub search_engine: String,
    /// What the address bar can search with, in the order of the settings. Never empty.
    pub engines: Vec<SearchEngine>,
    /// Asks the search engine for suggestions while the user types.
    pub suggestions: bool,
    /// Darkens the sites that have no dark theme, except `light_sites`.
    pub force_dark: bool,
    pub light_sites: Vec<String>,
    pub blocker: bool,
    pub allowed_sites: Vec<String>,
    /// Stops the tabs that scripts open when the user presses something else than a link.
    pub block_popups: bool,
    /// Sites that can open any tab.
    pub popup_sites: Vec<String>,
    /// More lists for the blocker: cookie banners, then newsletters, chats and other things in the way.
    pub block_cookie_notices: bool,
    pub block_annoyances: bool,
    /// Languages whose list is used. Until the user chooses, only the one of Lys.
    pub block_languages: Option<Vec<String>>,
    /// Addresses of lists that the user added.
    pub block_lists: Vec<String>,
    /// Rules that the user wrote, one per line.
    pub own_rules: String,
    /// CSS selectors of what the user hid, by host.
    pub hidden: BTreeMap<String, Vec<String>>,
    /// Removes what links carry to follow people.
    pub clean_links: bool,
    /// Asks sites not to sell or share data.
    pub gpc: bool,
    /// Blurs what sites read to recognize a computer.
    pub fingerprint: bool,
    /// `allow`, `trackers` or `all`: what is blocked among the cookies of other sites.
    pub other_cookies: String,
    /// What goes away when Lys closes: `history`, `cookies`, `cache` and `downloads`.
    pub clear_on_close: Vec<String>,
    /// Name of the service that finds addresses, `custom` for `dns_url`, or empty for the one of Windows.
    pub dns: String,
    pub dns_url: String,
    /// `none`, `manual` for `proxy`, `script` for `proxy_script`, or empty for the one of Windows.
    pub proxy_mode: String,
    pub proxy: String,
    pub proxy_script: String,
    /// Sites that tabs never sleep on.
    pub awake_sites: Vec<String>,
    /// `never`, `auto` or `always`.
    pub memory_saver: String,
    /// `never`, `low`, `unplugged` or `always`.
    pub battery_saver: String,
    pub sleep_minutes: u64,
    pub unload_minutes: u64,
    pub sidebar_width: f32,
    pub collapsed: bool,
    pub tabs_top: bool,
    /// Size of the interface, in percent.
    pub text_size: u64,
    /// Ctrl+Tab follows the order of use instead of the order of the list.
    pub recent_order: bool,
    pub tab_previews: bool,
    /// Hours without use after which temporary tabs are closed, zero for never.
    pub close_after: u64,
    /// Links from other apps open in a window without tabs.
    pub small_window: bool,
    pub show_favorites: bool,
    /// `restore` or `new`.
    pub startup: String,
    pub show_frequent: bool,
    pub passwords: bool,
    /// Lys never offers to save a password on these.
    pub no_password_sites: Vec<String>,
    /// Earlier versions left the passwords in the engine.
    pub passwords_moved: bool,
    pub autofill: bool,
    pub update_extensions: bool,
    /// Shows how to add an extension from a folder.
    pub developer_mode: bool,
    /// Installs the new versions of Lys when it closes.
    pub updates: bool,
    /// Version whose strip the user closed.
    pub update_closed: String,
    /// Opened instead of the new tab page when Lys starts, empty for none.
    pub home_page: String,
    /// Behind the new tab page: a color such as `#203040`, `picture` for `HOME_PICTURE`, or empty for the theme.
    pub home_background: String,
    /// Sites of the new tab page, once the user has changed them.
    pub home_sites: Option<Vec<Favorite>>,
    pub https_only: bool,
    pub smartscreen: bool,
    /// Version whose news were shown.
    pub news: String,
    /// The user closed the strip about the default browser.
    pub default_closed: bool,
    /// What hides until the mouse reaches its edge: `sidebar`, `toolbar`, `both`, or empty for nothing.
    pub compact: String,
    pub sidebar_right: bool,
    /// The address and its buttons are in the sidebar.
    pub single_toolbar: bool,
    /// The wallpaper shows through the window.
    pub transparent: bool,
    /// Buttons of the toolbar in order, with `address` for the address field.
    pub toolbar: Vec<String>,
    /// Shortcuts that the user changed, by command.
    pub shortcuts: BTreeMap<String, String>,
    pub panels: Vec<WebPanel>,
    /// A playing video floats over the other windows when its tab is left.
    pub auto_float: bool,
    /// Nothing plays in a page that the user has not touched.
    pub block_autoplay: bool,
    /// Tools over the pages of `localhost`.
    pub local_toolbar: bool,
    /// Copies the settings, spaces, tabs and favorites once a day.
    pub backups: bool,
    pub reader: ReaderLook,
    /// Zoom of the sites that do not have the usual one, by host.
    pub zooms: BTreeMap<String, f64>,
    /// Sites added to the Start menu.
    pub site_apps: Vec<SiteApp>,
    /// Second language of the spell checker, empty for none.
    pub spelling: String,
    pub panel_width: f32,
    /// Copy of the engine setting, for private windows.
    pub download_folder: String,
    /// Asks for the name and the folder of each file.
    pub ask_download: bool,
    pub notify_download: bool,
    /// Extensions of the files that open once they are downloaded.
    pub open_types: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: String::new(),
            theme: "dark".into(),
            search_engine: "Google".into(),
            engines: SEARCH_ENGINES.iter().map(|m| SearchEngine::new(m.0, m.1, m.2)).collect(),
            suggestions: false,
            force_dark: false,
            light_sites: vec![],
            blocker: true,
            allowed_sites: vec![],
            block_popups: true,
            popup_sites: vec![],
            block_cookie_notices: false,
            block_annoyances: false,
            block_languages: None,
            block_lists: vec![],
            own_rules: String::new(),
            hidden: BTreeMap::new(),
            clean_links: true,
            gpc: true,
            fingerprint: false,
            other_cookies: "trackers".into(),
            clear_on_close: vec![],
            dns: String::new(),
            dns_url: String::new(),
            proxy_mode: String::new(),
            proxy: String::new(),
            proxy_script: String::new(),
            awake_sites: vec![],
            memory_saver: "auto".into(),
            battery_saver: "low".into(),
            sleep_minutes: 5,
            unload_minutes: 60,
            sidebar_width: 248.0,
            collapsed: false,
            tabs_top: false,
            text_size: 100,
            recent_order: false,
            tab_previews: true,
            close_after: 0,
            small_window: false,
            show_favorites: true,
            startup: "restore".into(),
            show_frequent: true,
            passwords: true,
            no_password_sites: vec![],
            passwords_moved: false,
            autofill: true,
            update_extensions: true,
            developer_mode: false,
            updates: true,
            update_closed: String::new(),
            home_page: String::new(),
            home_background: String::new(),
            home_sites: None,
            https_only: false,
            smartscreen: true,
            news: String::new(),
            default_closed: false,
            compact: String::new(),
            sidebar_right: false,
            single_toolbar: false,
            transparent: false,
            toolbar: TOOLBAR.map(String::from).to_vec(),
            shortcuts: BTreeMap::new(),
            panels: vec![],
            auto_float: true,
            block_autoplay: false,
            local_toolbar: true,
            backups: true,
            reader: ReaderLook::default(),
            zooms: BTreeMap::new(),
            site_apps: vec![],
            spelling: String::new(),
            panel_width: 380.0,
            download_folder: String::new(),
            ask_download: false,
            notify_download: true,
            open_types: vec![],
        }
    }
}

impl Settings {
    /// Repairs what comes from a file or from another computer.
    pub fn check(&mut self) {
        self.engines.retain(|e| e.is_valid());
        if self.engines.is_empty() {
            self.engines = Settings::default().engines;
        }
        if !self.engines.iter().any(|e| e.name == self.search_engine) {
            self.search_engine = self.engines[0].name.clone();
        }
        if !self.toolbar.iter().any(|b| b == "address") {
            self.toolbar.push("address".into());
        }
        self.open_types = self.open_types.iter().filter_map(|k| safe_file_type(k)).collect();
        self.text_size = self.text_size.clamp(80, 160);
        self.reader = std::mem::take(&mut self.reader).checked();
    }
}

/// How the reading mode looks and sounds.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ReaderLook {
    pub size: u32,
    pub width: u32,
    /// `auto`, `light`, `sepia` or `dark`.
    pub theme: String,
    pub rate: f32,
    pub voice: String,
}
impl Default for ReaderLook {
    fn default() -> Self {
        ReaderLook { size: 20, width: 720, theme: "auto".into(), rate: 1.0, voice: String::new() }
    }
}
impl ReaderLook {
    /// It comes from a web page, so nothing in it is taken as it is.
    pub fn checked(mut self) -> Self {
        (self.size, self.width) = (self.size.clamp(14, 36), self.width.clamp(480, 1200));
        self.rate = if self.rate.is_finite() { self.rate.clamp(0.5, 2.0) } else { 1.0 };
        if !["light", "sepia", "dark"].contains(&self.theme.as_str()) {
            self.theme = "auto".into();
        }
        self.voice = self.voice.chars().take(100).collect();
        self
    }
}

/// A site that opens in a window of its own from the Start menu.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SiteApp {
    pub url: String,
    pub name: String,
    /// Shortcut that Windows shows.
    pub file: String,
}

/// A site that the address bar can search.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct SearchEngine {
    pub name: String,
    /// `%s` stands for the words.
    pub url: String,
    /// Typed before the words to search with this one.
    pub keyword: String,
}
impl SearchEngine {
    fn new(name: &str, url: &str, keyword: &str) -> Self {
        SearchEngine { name: name.into(), url: url.into(), keyword: keyword.into() }
    }
    pub fn is_valid(&self) -> bool {
        !self.name.is_empty()
            && (self.url.starts_with("https://") || self.url.starts_with("http://"))
            && !host(&self.url).is_empty()
            && self.url.contains("%s")
            && !self.keyword.contains(char::is_whitespace)
    }
    pub fn search(&self, words: &str) -> String {
        self.url.replace("%s", &encode(words.trim()))
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Space {
    pub name: String,
    pub icon: usize,
    pub hue: f32,
    pub intensity: f32,
    /// More hues, for a gradient.
    pub colors: Vec<f32>,
    /// From 0 to 100.
    pub grain: f32,
    /// Never changes, unlike the place of the space in the list. Zero until `Data::load`.
    pub id: u64,
    /// The same on every computer of an account, unlike `id`.
    pub uid: u64,
    /// Has cookies and accounts of its own.
    pub separate: bool,
    /// Sites that always open here.
    pub sites: Vec<String>,
    /// Empty for those of the settings.
    pub search_engine: String,
    pub download_folder: String,
    /// Shows `favorites` instead of those shared by the other spaces.
    pub own_favorites: bool,
    pub favorites: Vec<Favorite>,
    /// Asks for Windows Hello.
    pub locked: bool,
    /// Only read from older sessions. `SavedWindow::recent` replaces it.
    #[serde(skip_serializing)]
    pub active: u64,
}
impl Default for Space {
    fn default() -> Self {
        Space {
            name: String::new(),
            icon: 0,
            hue: crate::colors::DEFAULT_HUE,
            intensity: crate::colors::DEFAULT_INTENSITY,
            colors: vec![],
            grain: 0.0,
            id: 0,
            uid: 0,
            separate: false,
            sites: vec![],
            search_engine: String::new(),
            download_folder: String::new(),
            own_favorites: false,
            favorites: vec![],
            locked: false,
            active: 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct SavedTab {
    pub id: u64,
    /// The same on every computer of an account, unlike `id`.
    pub uid: u64,
    pub url: String,
    pub title: String,
    /// One of the essentials, which show in every space.
    pub pinned: bool,
    /// Pinned in its space.
    pub kept: bool,
    pub space: usize,
    /// Address that a pinned tab can go back to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub original: String,
    /// Name and icon chosen by the user, empty for those of the site.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Zero outside of folders and split views.
    pub folder: u64,
    pub split: u64,
    /// Last time it was on screen, in seconds since the Unix epoch.
    pub used: u64,
}

/// A folder of tabs in the sidebar.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Folder {
    pub id: u64,
    /// The same on every computer of an account, unlike `id`.
    pub uid: u64,
    pub name: String,
    pub icon: String,
    /// Folder that holds this one, zero at the top level.
    pub parent: u64,
    pub space: usize,
    pub closed: bool,
    /// A live folder fills itself from this address.
    pub feed: String,
    /// Entries of the feed that the user has closed.
    pub hidden: Vec<String>,
    /// When the feed was last asked for, and whether it could not be read.
    #[serde(skip)]
    pub checked: u64,
    #[serde(skip)]
    pub failed: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum SplitLayout {
    #[default]
    Side,
    Stacked,
    Grid,
}
/// Tabs shown together, those whose `split` is this id.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Split {
    pub id: u64,
    pub layout: SplitLayout,
    /// Share of each pane. A grid uses the first two for its columns and the others for its rows.
    pub sizes: [f32; 4],
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Session {
    pub settings: Settings,
    pub spaces: Vec<Space>,
    #[serde(flatten)]
    pub main: SavedWindow,
    pub more_windows: Vec<SavedWindow>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct SavedWindow {
    pub tabs: Vec<SavedTab>,
    pub folders: Vec<Folder>,
    pub splits: Vec<Split>,
    pub space: usize,
    pub active: u64,
    /// Last tab used in each space.
    pub recent: Vec<u64>,
    /// Position and size.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub count: u32,
    /// Last visit, in seconds since the Unix epoch.
    #[serde(default)]
    pub time: u64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Favorite {
    pub url: String,
    pub title: String,
    /// Path of the folder, empty at the top level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folder: Vec<String>,
    /// Keywords that the user gave it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// A page kept for later.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Reading {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub time: u64,
    #[serde(default)]
    pub read: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    Running,
    Paused,
    Done,
    Stopped,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct SavedDownload {
    pub id: u64,
    pub path: String,
    pub state: DownloadState,
    pub received: i64,
    /// Zero or less when the server did not announce a size.
    pub total: i64,
    pub time: u64,
    /// Empty when the file was made by the page itself.
    #[serde(default)]
    pub url: String,
    /// Opens once it is complete.
    #[serde(skip)]
    pub open: bool,
    /// Complete, but the engine waits for an answer before it lets go of the file.
    #[serde(skip)]
    pub held: bool,
}
impl SavedDownload {
    /// Extension in lower case, without its dot.
    pub fn file_type(&self) -> String {
        Path::new(self.file_name()).extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase())
    }
    pub fn is_active(&self) -> bool {
        matches!(self.state, DownloadState::Running | DownloadState::Paused)
    }
    /// The engine gives the file its name once everything is received, and says nothing more when it distrusts it.
    pub fn is_held(&self) -> bool {
        let complete = self.received > 0 && (self.total <= 0 || self.received >= self.total);
        let size = || fs::metadata(&self.path).map_or(0, |m| m.len());
        self.state == DownloadState::Running && complete && size() == self.received as u64
    }
    pub fn file_name(&self) -> &str {
        self.path.rsplit(['\\', '/']).next().unwrap_or(&self.path)
    }
    pub fn progress(&self) -> Option<f32> {
        (self.state == DownloadState::Running && self.total > 0)
            .then(|| (self.received as f32 / self.total as f32).clamp(0.0, 1.0))
    }
}

/// Number that no other computer gives. Zero, which stands for none, if Windows fails.
pub fn new_uid() -> u64 {
    crate::crypto::random().map_or(0, u64::from_le_bytes)
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Older pages are forgotten.
pub const MAX_HISTORY: usize = 5000;
/// Name, address and keyword. Those of whole search engines start with `@`, as `b movie` is also a search.
pub const SEARCH_ENGINES: &[(&str, &str, &str)] = &[
    ("Google", "https://www.google.com/search?q=%s", "@google"),
    ("DuckDuckGo", "https://duckduckgo.com/?q=%s", "@ddg"),
    ("Bing", "https://www.bing.com/search?q=%s", "@bing"),
    ("Brave", "https://search.brave.com/search?q=%s", "@brave"),
    ("Qwant", "https://www.qwant.com/?q=%s", "@qwant"),
    ("Ecosia", "https://www.ecosia.org/search?q=%s", "@ecosia"),
    ("YouTube", "https://www.youtube.com/results?search_query=%s", "yt"),
];

static PROFILE_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Defaults to `%LOCALAPPDATA%`, overridden by `--profile <dir>`.
pub fn profile_dir() -> &'static PathBuf {
    PROFILE_DIR.get_or_init(|| {
        let mut a = std::env::args().skip(1);
        let d = loop {
            match a.next().as_deref() {
                Some("--profile") => break a.next().map(PathBuf::from),
                // Only links and files follow.
                Some("--") | None => break None,
                Some(_) => {}
            }
        };
        let d = d.unwrap_or_else(usual_dir);
        let _ = fs::create_dir_all(d.join("icons"));
        d
    })
}

pub fn usual_dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or(".".into())).join(crate::window::APP_NAME)
}

pub fn is_new_profile() -> bool {
    !profile_dir().join("session.json").exists()
}
/// Writes to a temporary file, then renames it, so a crash cannot corrupt the original.
pub fn write(name: &str, bytes: &[u8]) {
    write_file(&profile_dir().join(name), bytes);
}
pub fn write_file(file: &Path, bytes: &[u8]) {
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    if fs::write(&tmp, bytes).is_ok() {
        let _ = fs::rename(tmp, file);
    }
}
pub fn load<T: for<'a> Deserialize<'a>>(name: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(profile_dir().join(name)).ok()?).ok()
}

const ERASE_MARK: &str = "erase";
/// Asks the next start to delete the profile, because the engine keeps its files open until it exits.
pub fn request_erase() -> bool {
    fs::write(profile_dir().join(ERASE_MARK), b"").is_ok()
}
/// Returns `false` if something could not be deleted. The mark then stays for the next start.
pub fn erase_if_requested() -> bool {
    let d = profile_dir();
    !d.join(ERASE_MARK).exists() || erase(d) && fs::remove_file(d.join(ERASE_MARK)).is_ok()
}
/// Only deletes what Lys created: `--profile` can point to a folder that holds other files.
fn erase(d: &Path) -> bool {
    const FILES: [&str; 16] = [
        HOME_PICTURE,
        crate::account::FILE,
        crate::census::FILE,
        crate::sync::FILE,
        "session.json",
        "history.json",
        crate::backup::WAITING,
        "favorites.json",
        "reading.json",
        "downloads.json",
        "passwords.json",
        "extensions.json",
        "filters.bin",
        "easylist.txt",
        "easyprivacy.txt",
        "clear",
    ];
    let mut ok = true;
    for f in FILES.iter().flat_map(|f| [f.to_string(), format!("{f}.tmp")]) {
        let f = d.join(f);
        ok &= !f.exists() || fs::remove_file(f).is_ok();
    }
    for f in
        ["icons", "engine", "extensions", "import", "translate", "filters", crate::backup::FOLDER].map(|f| d.join(f))
    {
        // The engine needs a moment to exit after the window has closed.
        for _ in 0..40 {
            if !f.exists() || fs::remove_dir_all(&f).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        ok &= !f.exists();
    }
    let _ = fs::create_dir_all(d.join("icons"));
    ok
}

pub fn host(url: &str) -> &str {
    let r = url.split_once("://").map_or("", |x| x.1);
    let h = r.split(['/', '?', '#']).next().unwrap_or("");
    let h = h.rsplit('@').next().unwrap_or(h);
    h.strip_prefix("www.").unwrap_or(h)
}

pub fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Scheme, host and port.
pub fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    url[start..].find(['/', '?', '#']).map_or(url, |i| &url[..start + i])
}
/// Sites that someone is working on.
pub fn is_this_computer(url: &str) -> bool {
    let h = host(url);
    let name = h.split(':').next().unwrap_or(h);
    name == "localhost" || name.ends_with(".localhost") || h.starts_with("[::1]") || name.starts_with("127.0.0.")
}
/// Sites of this computer or of the local network, where encryption is rarely possible.
pub fn is_local(url: &str) -> bool {
    let h = host(url);
    if h.starts_with('[') {
        return h.starts_with("[::1]") || h.starts_with("[f");
    }
    let name = h.split(':').next().unwrap_or(h);
    match name.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Err(_) => !name.contains('.') || [".localhost", ".local", ".test"].iter().any(|e| name.ends_with(e)),
    }
}

/// Address as shown to the user. Plain `http` stays visible because the page is not encrypted.
pub fn display_url(url: &str) -> &str {
    let u = url.strip_prefix("https://").unwrap_or(url);
    let u = u.strip_prefix("www.").unwrap_or(u);
    match u.strip_suffix('/') {
        Some(h) if !h.contains('/') => h,
        _ => u,
    }
}

/// Most visited sites that are not favorites yet.
pub fn frequent_sites(history: &[Visit], favorites: &[Favorite], n: usize) -> Vec<Favorite> {
    let mut sites: HashMap<&str, (u32, &str)> = HashMap::new();
    for v in history.iter().filter(|v| v.url.starts_with("http")) {
        let start = v.url.find("://").map_or(0, |i| i + 3);
        let end = v.url[start..].find(['/', '?', '#']).map_or(v.url.len(), |i| start + i);
        let site = sites.entry(host(&v.url)).or_insert((0, ""));
        *site = (site.0 + v.count, &v.url[..end]);
    }
    let mut v: Vec<_> =
        sites.into_iter().filter(|(h, s)| s.0 > 1 && !favorites.iter().any(|f| host(&f.url) == *h)).collect();
    v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    v.into_iter()
        .take(n)
        .map(|(h, s)| Favorite { url: format!("{}/", s.1), title: h.into(), folder: vec![], tags: vec![] })
        .collect()
}

/// Copy of the picture behind the new tab page, in the profile.
pub const HOME_PICTURE: &str = "home.jpg";

/// FNV-1a, for names of files.
pub fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}
/// Part of a file name made from any text.
pub fn file_name(text: &str, longest: usize) -> String {
    let clean = |c: char| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { ' ' } else { c };
    let name: String = text.chars().map(clean).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(longest).collect();
    name.trim_matches([' ', '.']).into()
}
/// Second name of a file that the engine is about to delete.
pub fn second_name(path: &str) -> PathBuf {
    PathBuf::from(format!("{path}.lys"))
}
/// Gives a file a second name, as the engine deletes the first one when its download is given up.
pub fn hold_file(path: &str) -> bool {
    let second = second_name(path);
    let _ = fs::remove_file(&second);
    // Only some disks allow two names.
    fs::hard_link(path, &second).is_ok() || fs::copy(path, &second).is_ok()
}
/// Puts the file back under its name once the engine has deleted it. Can wait, so it runs on its own thread.
pub fn give_back_file(path: &str, url: &str) -> bool {
    let second = second_name(path);
    for _ in 0..50 {
        if !Path::new(path).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if Path::new(path).exists() {
        let _ = fs::remove_file(&second);
    } else if fs::rename(&second, path).is_err() {
        return false;
    }
    // Windows checks the programs that carry this mark when they start.
    let mark = format!("{path}:Zone.Identifier");
    if fs::metadata(&mark).is_err() {
        let from = if url.is_empty() { String::new() } else { format!("HostUrl={url}\r\n") };
        let _ = fs::write(mark, format!("[ZoneTransfer]\r\nZoneId=3\r\n{from}"));
    }
    true
}
/// Takes `pdf`, `.PDF` or `*.pdf`. Refuses the types that could run something, which a site must not open by itself.
pub fn safe_file_type(text: &str) -> Option<String> {
    // Disk images and web files are not on the list of Windows.
    const MORE: [&str; 14] =
        ["iso", "img", "vhd", "vhdx", "jar", "jnlp", "html", "htm", "xhtml", "svg", "py", "pyw", "lnk", "appinstaller"];
    let kind = text.trim().trim_start_matches(['*', '.']).to_lowercase();
    let is_name = !kind.is_empty() && kind.len() <= 12 && kind.chars().all(|c| c.is_ascii_alphanumeric());
    let dangerous = || unsafe { AssocIsDangerous(&HSTRING::from(format!(".{kind}"))) }.as_bool();
    (is_name && !MORE.contains(&kind.as_str()) && !dangerous()).then_some(kind)
}
/// A file of this name that does not exist yet.
pub fn free_file(folder: &Path, name: &str, kind: &str) -> PathBuf {
    let file = |n: u32| if n == 1 { format!("{name}.{kind}") } else { format!("{name} ({n}).{kind}") };
    (1..).map(|n| folder.join(file(n))).find(|p| !p.exists()).unwrap_or_default()
}
pub fn icon_path(url: &str) -> PathBuf {
    profile_dir().join("icons").join(format!("{:016x}.png", hash(host(url))))
}
/// Deletes the saved icons with this exact content. Returns whether there were any.
pub fn remove_icons(content: &[u8]) -> bool {
    let files = fs::read_dir(profile_dir().join("icons")).into_iter().flatten().flatten();
    let same = files
        .filter(|f| f.metadata().is_ok_and(|m| m.len() == content.len() as u64))
        .filter(|f| fs::read(f.path()).is_ok_and(|b| b == content));
    same.filter(|f| fs::remove_file(f.path()).is_ok()).count() > 0
}

/// Turns user input into a URL, or `None` if it should be searched instead.
pub fn parse_address(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    if ["http://", "https://", "file://", "edge://"].iter().any(|p| lower.starts_with(p)) {
        return Some(s.into());
    }
    let h = lower.split(['/', '?', '#']).next()?;
    let (name, port) = h.rsplit_once(':').map_or((h, ""), |x| x);
    if !port.chars().all(|c| c.is_ascii_digit()) || s.contains('@') {
        return None;
    }
    let ip = name.split('.').count() == 4 && name.split('.').all(|p| p.parse::<u8>().is_ok());
    if name == "localhost" || ip {
        return Some(format!("http://{s}"));
    }
    let tld = name.rsplit('.').next()?;
    let ok = name.contains('.')
        && !name.starts_with('.')
        && !name.contains("..")
        && (tld.starts_with("xn--") || tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic));
    ok.then(|| format!("https://{s}"))
}

/// Writes text the way addresses need it.
pub fn encode(text: &str) -> String {
    let mut u = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { u.push(b as char) } else { u += &format!("%{b:02X}") }
    }
    u
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_a_held_file() {
        let path = std::env::temp_dir().join(format!("lys-held-{}.exe", std::process::id()));
        let path = path.to_string_lossy();
        fs::write(&*path, "x").unwrap();
        assert!(hold_file(&path));
        fs::remove_file(&*path).unwrap();
        assert!(give_back_file(&path, "https://example.com/a.exe"));
        assert_eq!(fs::read_to_string(&*path).unwrap(), "x");
        assert!(fs::read_to_string(format!("{path}:Zone.Identifier")).unwrap().contains("ZoneId=3"));
        assert!(!second_name(&path).exists());
        fs::remove_file(&*path).unwrap();
    }
    #[test]
    fn programs_never_open_alone() {
        for s in ["pdf", ".PDF", " *.docx ", "zip", "mp4", "png", "txt"] {
            assert!(safe_file_type(s).is_some(), "{s}");
        }
        for s in
            ["", ".", "exe", ".MSI", "bat", "cmd", "ps1", "vbs", "js", "scr", "reg", "hta", "lnk", "url", "iso", "a/b"]
        {
            assert!(safe_file_type(s).is_none(), "{s}");
        }
    }
    #[test]
    fn parses_addresses() {
        for s in ["example.fr", "https://a.b/c?d", "www.site.co.uk/page", "münchen.de"] {
            assert!(parse_address(s).is_some(), "{s}");
        }
        for s in [
            "hello",
            "weather paris",
            "3.14",
            "javascript:alert(1)",
            "data:text/html,x",
            "nav:settings",
            "me@site.fr",
            "a..b",
        ] {
            assert!(parse_address(s).is_none(), "{s}");
        }
        assert_eq!(parse_address("localhost:3000").unwrap(), "http://localhost:3000");
        assert_eq!(parse_address("192.168.1.1").unwrap(), "http://192.168.1.1");
        let bing = &Settings::default().engines[2];
        assert_eq!(bing.search(" a b&é"), "https://www.bing.com/search?q=a%20b%26%C3%A9");
        assert!(Settings::default().engines.iter().all(SearchEngine::is_valid));
        assert_eq!(host("https://u@www.site.fr/x"), "site.fr");
    }
    #[test]
    fn shortens_displayed_urls() {
        assert_eq!(display_url("https://www.site.fr/"), "site.fr");
        assert_eq!(display_url("https://site.fr/a/"), "site.fr/a/");
        assert_eq!(display_url("http://site.fr/"), "http://site.fr/");
    }
    #[test]
    fn erases_only_its_own_files() {
        let d = std::env::temp_dir().join(format!("lys-erase-{}", std::process::id()));
        fs::create_dir_all(d.join("engine/a")).unwrap();
        for f in ["session.json", "history.json.tmp", "engine/a/b", "notes.txt"] {
            fs::write(d.join(f), b"x").unwrap();
        }
        assert!(erase(&d));
        let left = ["session.json", "history.json.tmp", "engine", "notes.txt"].map(|f| d.join(f).exists());
        let _ = fs::remove_dir_all(&d);
        assert_eq!(left, [false, false, false, true]);
    }
    #[test]
    fn reads_sessions_with_one_window() {
        let old = r#"{"spaces":[{"name":"a","active":2}],"tabs":[{"id":2,"url":"x"}],"active":2,"window":[1,2,3,4]}"#;
        let mut s: Session = serde_json::from_str(old).unwrap();
        assert_eq!((s.spaces[0].active, s.main.active, s.main.tabs.len()), (2, 2, 1));
        assert_eq!(s.main.window, Some([1, 2, 3, 4]));
        s.more_windows.push(SavedWindow { active: 5, ..Default::default() });
        let s: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!((s.main.active, s.more_windows[0].active), (2, 5));
    }
    #[test]
    fn knows_local_sites() {
        for u in ["http://localhost:80/x", "http://192.168.1.1", "http://nas/", "http://a.local/", "http://[::1]:8/"] {
            assert!(is_local(u), "{u}");
        }
        assert!(
            ["http://localhost:3000/a", "http://app.localhost", "http://127.0.0.1:8", "http://[::1]:8/"]
                .into_iter()
                .all(is_this_computer)
        );
        assert!(!["http://192.168.1.1", "http://localhost.example.com/"].into_iter().any(is_this_computer));
        for u in ["http://example.com", "http://8.8.8.8/", "http://localhost.example.com/"] {
            assert!(!is_local(u), "{u}");
        }
        assert_eq!(origin("https://a.fr:8/x?y"), "https://a.fr:8");
    }
    #[test]
    fn finds_frequent_sites() {
        let visit = |url: &str, count| Visit { url: url.into(), title: String::new(), count, time: 0 };
        let history = [
            visit("https://a.fr/x?y", 2),
            visit("https://www.b.fr/1", 3),
            visit("https://www.b.fr/2", 1),
            visit("https://c.fr", 1),
        ];
        let urls = |favorites: &[Favorite]| -> Vec<_> {
            frequent_sites(&history, favorites, 6).into_iter().map(|f| f.url).collect()
        };
        assert_eq!(urls(&[]), ["https://www.b.fr/", "https://a.fr/"]);
        assert_eq!(
            urls(&[Favorite { url: "https://b.fr/z".into(), title: String::new(), folder: vec![], tags: vec![] }]),
            ["https://a.fr/"]
        );
    }
}
