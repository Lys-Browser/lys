//! Reads favorites, history, open tabs and settings from other browsers. Their files are never changed.
use crate::{
    place,
    sqlite::Db,
    store::{self, Favorite, MAX_HISTORY, SEARCH_ENGINES, SavedTab, Visit, is_web},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

/// One profile of an installed browser.
pub struct Source {
    pub browser: &'static str,
    pub profile: String,
    pub dir: PathBuf,
    firefox: bool,
    /// File where Arc keeps its spaces.
    arc: Option<PathBuf>,
}

#[derive(serde::Deserialize, Default, Clone, Copy)]
#[serde(default)]
pub struct Choice {
    pub favorites: bool,
    pub history: bool,
    pub tabs: bool,
    pub settings: bool,
}

/// Settings that exist in both browsers and were changed by the user.
#[derive(Default, Debug, PartialEq)]
pub struct FoundSettings {
    pub search_engine: Option<&'static str>,
    pub startup: Option<&'static str>,
    pub download_folder: Option<String>,
    pub favorites_bar: Option<bool>,
    pub home_page: Option<String>,
}

#[derive(Default)]
pub struct Imported {
    pub favorites: Vec<Favorite>,
    pub history: Vec<Visit>,
    pub tabs: Vec<SavedTab>,
    /// Names of the spaces that the tabs refer to, empty when the browser has none.
    pub spaces: Vec<String>,
    pub settings: FoundSettings,
    /// Parts that could not be read.
    pub failed: Vec<&'static str>,
}

pub fn sources() -> Vec<Source> {
    let (config, home) = (place::config_folder(), place::home());
    let mut v = vec![];
    for (browser, root) in [
        ("Chrome", config.join("google-chrome")),
        ("Chromium", config.join("chromium")),
        ("Edge", config.join("microsoft-edge")),
        ("Brave", config.join("BraveSoftware/Brave-Browser")),
        ("Vivaldi", config.join("vivaldi")),
        ("Opera", config.join("opera")),
        // The same ones, installed another way.
        ("Chrome", home.join(".var/app/com.google.Chrome/config/google-chrome")),
        ("Chromium", home.join("snap/chromium/common/chromium")),
        ("Chromium", home.join(".var/app/org.chromium.Chromium/config/chromium")),
        ("Edge", home.join(".var/app/com.microsoft.Edge/config/microsoft-edge")),
        ("Brave", home.join("snap/brave/current/.config/BraveSoftware/Brave-Browser")),
        ("Brave", home.join(".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser")),
        ("Vivaldi", home.join(".var/app/com.vivaldi.Vivaldi/config/vivaldi")),
        ("Opera", home.join("snap/opera/current/.config/opera")),
    ] {
        chromium_profiles(browser, &root, &mut v);
    }
    for (browser, root) in [
        ("Firefox", home.join(".mozilla/firefox")),
        ("Firefox", config.join("mozilla/firefox")),
        ("Firefox", home.join("snap/firefox/common/.mozilla/firefox")),
        ("Firefox", home.join(".var/app/org.mozilla.firefox/.mozilla/firefox")),
        ("Zen", home.join(".zen")),
        ("Zen", home.join(".var/app/app.zen_browser.zen/.zen")),
    ] {
        let ini = fs::read_to_string(root.join("profiles.ini")).unwrap_or_default();
        for (profile, dir) in firefox_profiles(&ini, &root) {
            if dir.join("places.sqlite").is_file() {
                v.push(Source { browser, profile, dir, firefox: true, arc: None });
            }
        }
    }
    v
}
fn chromium_profiles(browser: &'static str, root: &Path, out: &mut Vec<Source>) {
    let state = read_json(&root.join("Local State")).unwrap_or_default();
    let names = &state["profile"]["info_cache"];
    let mut dirs: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n == "Default" || n.starts_with("Profile "))
        .collect();
    dirs.sort();
    // Older versions of Opera keep the profile in the root folder.
    dirs.push(String::new());
    for d in dirs {
        let dir = if d.is_empty() { root.to_path_buf() } else { root.join(&d) };
        if dir.join("Preferences").is_file() && (dir.join("History").is_file() || dir.join("Bookmarks").is_file()) {
            let profile = names[&d]["name"].as_str().unwrap_or("").to_string();
            out.push(Source { browser, profile, dir, firefox: false, arc: None });
        }
    }
}
fn firefox_profiles(ini: &str, root: &Path) -> Vec<(String, PathBuf)> {
    let mut v = vec![];
    for section in ini.split('[').filter(|s| s.starts_with("Profile")) {
        let get = |k: &str| section.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix('='));
        if let Some(path) = get("Path") {
            let dir = if get("IsRelative") == Some("0") { PathBuf::from(path) } else { root.join(path) };
            v.push((get("Name").unwrap_or("").to_string(), dir));
        }
    }
    v
}

/// Slow, so it must not run on the interface thread. `other` names the folder for favorites kept outside of the bar.
pub fn read(source: &Source, choice: Choice, other: &str) -> Imported {
    let mut out = Imported::default();
    let copies = Copies::new();
    let d = &source.dir;
    let places =
        (source.firefox && (choice.favorites || choice.history)).then(|| copies.open(&d.join("places.sqlite")));
    let places = places.flatten();
    if choice.favorites {
        let found = if source.firefox {
            places.as_ref().and_then(|db| firefox_favorites(db, other))
        } else if d.join("Bookmarks").is_file() {
            read_json(&d.join("Bookmarks")).map(|j| chromium_favorites(&j, other))
        } else {
            Some(vec![])
        };
        keep(&mut out.favorites, found, "favorites", &mut out.failed);
    }
    if choice.history {
        let found = if source.firefox {
            places.as_ref().and_then(|db| history(db, FIREFOX_HISTORY, 0))
        } else {
            copies.open(&d.join("History")).and_then(|db| history(&db, CHROMIUM_HISTORY, SECONDS_1601_TO_1970))
        };
        keep(&mut out.history, found, "history", &mut out.failed);
    }
    if choice.tabs {
        let found = if source.firefox { firefox_tabs(d) } else { chromium_tabs(d, &copies) };
        keep(&mut out.tabs, found, "tabs", &mut out.failed);
    }
    if let Some(sidebar) = &source.arc {
        match read_json(sidebar).and_then(|j| arc_sidebar(&j, &d.file_name()?.to_string_lossy())) {
            Some(arc) => {
                if choice.favorites {
                    out.favorites.extend(arc.favorites);
                }
                if choice.tabs {
                    (out.tabs, out.spaces) = (arc.tabs, arc.spaces);
                }
            }
            None if choice.tabs && !out.failed.contains(&"tabs") => out.failed.push("tabs"),
            None => {}
        }
    }
    if choice.settings {
        out.settings = if source.firefox { firefox_settings(d) } else { chromium_settings(d) };
    }
    let urls = out.favorites.iter().map(|f| &f.url).chain(out.tabs.iter().map(|o| &o.url));
    save_icons(source, &copies, urls);
    out
}
fn keep<T>(to: &mut Vec<T>, found: Option<Vec<T>>, part: &'static str, failed: &mut Vec<&'static str>) {
    match found {
        Some(v) => *to = v,
        None => failed.push(part),
    }
}

/// Databases are read from a copy, since the other browser may be running. The copies are deleted on drop.
struct Copies(PathBuf);
impl Copies {
    fn new() -> Self {
        let d = store::profile_dir().join("import");
        let _ = fs::remove_dir_all(&d);
        let _ = fs::create_dir_all(&d);
        Copies(d)
    }
    fn open(&self, path: &Path) -> Option<Db> {
        let name = path.file_name()?.to_str()?;
        let to = self.0.join(name);
        fs::copy(path, &to).ok()?;
        // Recent changes may still be in the journal.
        for end in ["-wal", "-journal"] {
            let _ = fs::copy(path.with_file_name(format!("{name}{end}")), self.0.join(format!("{name}{end}")));
        }
        Db::open(&to)
    }
}
impl Drop for Copies {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
// Favorites
fn chromium_favorites(j: &Value, other: &str) -> Vec<Favorite> {
    fn walk(v: &Value, folder: &[String], out: &mut Vec<Favorite>) {
        for c in v["children"].as_array().into_iter().flatten() {
            let name = c["name"].as_str().unwrap_or("").trim();
            match c["url"].as_str() {
                Some(u) if is_web(u) => {
                    out.push(Favorite { url: u.into(), title: name.into(), folder: folder.to_vec(), tags: vec![] })
                }
                Some(_) => {}
                None => walk(c, &inside(folder, name), out),
            }
        }
    }
    let mut out = vec![];
    walk(&j["roots"]["bookmark_bar"], &[], &mut out);
    for root in ["other", "synced"] {
        walk(&j["roots"][root], &[other.to_string()], &mut out);
    }
    out
}
fn inside(folder: &[String], name: &str) -> Vec<String> {
    let mut v = folder.to_vec();
    if !name.is_empty() {
        v.push(name.into());
    }
    v
}
fn firefox_favorites(db: &Db, other: &str) -> Option<Vec<Favorite>> {
    struct Node {
        id: i64,
        title: String,
        url: String,
    }
    fn walk(children: &HashMap<i64, Vec<Node>>, id: i64, folder: &[String], out: &mut Vec<Favorite>) {
        for c in children.get(&id).into_iter().flatten() {
            if is_web(&c.url) {
                out.push(Favorite {
                    url: c.url.clone(),
                    title: c.title.clone(),
                    folder: folder.to_vec(),
                    tags: vec![],
                });
            } else if c.url.is_empty() {
                walk(children, c.id, &inside(folder, c.title.trim()), out);
            }
        }
    }
    let (mut children, mut roots) = (HashMap::<i64, Vec<Node>>::new(), HashMap::new());
    db.each(
        "SELECT b.id, b.parent, b.title, b.guid, p.url FROM moz_bookmarks b LEFT JOIN moz_places p ON p.id = b.fk \
         WHERE b.type < 3 ORDER BY b.parent, b.position",
        None,
        |r| {
            roots.insert(r.text(3), r.int(0));
            if r.int(0) != r.int(1) {
                children.entry(r.int(1)).or_default().push(Node { id: r.int(0), title: r.text(2), url: r.text(4) });
            }
        },
    )?;
    let mut out = vec![];
    for (guid, folder) in [
        ("toolbar_____", None),
        ("menu________", Some(other)),
        ("unfiled_____", Some(other)),
        ("mobile______", Some(other)),
    ] {
        if let Some(id) = roots.get(guid) {
            let folder: Vec<_> = folder.map(String::from).into_iter().collect();
            walk(&children, *id, &folder, &mut out);
        }
    }
    Some(out)
}

// History
const SECONDS_1601_TO_1970: i64 = 11_644_473_600;
const CHROMIUM_HISTORY: &str = "SELECT url, title, visit_count, last_visit_time FROM urls \
    WHERE hidden = 0 AND visit_count > 0 AND url LIKE 'http%' ORDER BY last_visit_time DESC LIMIT ?1";
const FIREFOX_HISTORY: &str = "SELECT url, title, visit_count, last_visit_date FROM moz_places \
    WHERE hidden = 0 AND visit_count > 0 AND url LIKE 'http%' ORDER BY last_visit_date DESC LIMIT ?1";
fn history(db: &Db, sql: &str, epoch: i64) -> Option<Vec<Visit>> {
    let mut v = vec![];
    db.each(&sql.replace("?1", &MAX_HISTORY.to_string()), None, |r| {
        v.push(Visit {
            url: r.text(0),
            title: r.text(1),
            count: r.int(2).clamp(1, u32::MAX as i64) as u32,
            time: (r.int(3) / 1_000_000 - epoch).max(0) as u64,
        })
    })?;
    Some(v)
}

// Open tabs
fn chromium_tabs(dir: &Path, copies: &Copies) -> Option<Vec<SavedTab>> {
    let mut files: Vec<_> = fs::read_dir(dir.join("Sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Session_")))
        .collect();
    files.sort();
    let mut tabs = vec![];
    for f in files.iter().rev() {
        // A running browser locks this file.
        tabs = parse_session(&fs::read(f).ok()?);
        if !tabs.is_empty() {
            break;
        }
    }
    // Titles are often missing from the session.
    if tabs.iter().any(|o| o.title.is_empty())
        && let Some(db) = copies.open(&dir.join("History"))
    {
        for o in tabs.iter_mut().filter(|o| o.title.is_empty()) {
            let title = &mut o.title;
            db.each("SELECT title FROM urls WHERE url = ?1", Some(&o.url), |r| *title = r.text(0));
        }
    }
    Some(tabs)
}
/// Replays the commands of a Chromium session file to find the tabs left open.
fn parse_session(b: &[u8]) -> Vec<SavedTab> {
    #[derive(Default)]
    struct Open {
        window: i32,
        index: i32,
        selected: i32,
        pinned: bool,
        pages: BTreeMap<i32, (String, String)>,
    }
    const TAB_WINDOW: u8 = 0;
    const TAB_INDEX: u8 = 2;
    const NAVIGATION: u8 = 6;
    const SELECTED_NAVIGATION: u8 = 7;
    const PINNED: u8 = 12;
    const TAB_CLOSED: u8 = 16;
    const WINDOW_CLOSED: u8 = 17;
    let int = |b: &[u8], at: usize| b.get(at..at + 4).map(|x| i32::from_le_bytes(x.try_into().unwrap()));
    if !b.starts_with(b"SNSS") {
        return vec![];
    }
    let mut tabs: HashMap<i32, Open> = HashMap::new();
    let mut at = 8;
    while let Some(n) = b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as usize) {
        let Some((&id, data)) = b.get(at + 2..at + 2 + n).and_then(|x| x.split_first()) else { break };
        at += 2 + n;
        if id == NAVIGATION {
            let Some((tab, index, url, title)) = parse_navigation(data) else { continue };
            tabs.entry(tab).or_default().pages.insert(index, (url, title));
            continue;
        }
        let Some(first) = int(data, 0) else { continue };
        match (id, int(data, 4)) {
            (TAB_WINDOW, Some(tab)) => tabs.entry(tab).or_default().window = first,
            (TAB_INDEX, Some(i)) => tabs.entry(first).or_default().index = i,
            (SELECTED_NAVIGATION, Some(i)) => tabs.entry(first).or_default().selected = i,
            (PINNED, Some(_)) => tabs.entry(first).or_default().pinned = data[4] != 0,
            (TAB_CLOSED, _) => drop(tabs.remove(&first)),
            (WINDOW_CLOSED, _) => tabs.retain(|_, o| o.window != first),
            _ => {}
        }
    }
    let mut v: Vec<_> = tabs.into_values().collect();
    v.sort_by_key(|o| (o.window, o.index));
    v.into_iter()
        .filter_map(|mut o| {
            let (url, title) = o.pages.remove(&o.selected).or_else(|| o.pages.pop_last().map(|x| x.1))?;
            is_web(&url).then(|| SavedTab { url, title, pinned: o.pinned, ..Default::default() })
        })
        .collect()
}
/// Values are aligned on 4 bytes, after the size of the whole record.
fn parse_navigation(b: &[u8]) -> Option<(i32, i32, String, String)> {
    let int = |at: usize| Some(i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let n = usize::try_from(int(12)?).ok()?;
    let url = String::from_utf8_lossy(b.get(16..16usize.checked_add(n)?)?).into_owned();
    let at = 16 + n.next_multiple_of(4);
    let n = usize::try_from(int(at).unwrap_or(0)).ok()?.checked_mul(2)?;
    let title: Vec<_> = b
        .get(at + 4..(at + 4).checked_add(n)?)
        .unwrap_or(&[])
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some((int(4)?, int(8)?, url, String::from_utf16_lossy(&title)))
}
fn firefox_tabs(dir: &Path) -> Option<Vec<SavedTab>> {
    // The first file only exists while Firefox is closed.
    let files =
        ["sessionstore.jsonlz4", "sessionstore-backups/recovery.jsonlz4", "sessionstore-backups/previous.jsonlz4"];
    let Some(f) = files.iter().map(|f| dir.join(f)).find(|f| f.is_file()) else { return Some(vec![]) };
    let j: Value = serde_json::from_slice(&unpack_mozilla(&fs::read(f).ok()?)?).ok()?;
    let windows = j["windows"].as_array()?;
    let tab = |o: &Value| {
        let entries = o["entries"].as_array()?;
        let i = (o["index"].as_u64().unwrap_or(1).max(1) as usize).min(entries.len());
        let e = entries.get(i.checked_sub(1)?)?;
        let url = e["url"].as_str().filter(|u| is_web(u))?;
        // Zen also marks as pinned the tabs of each space, only its essentials match those of Lys.
        let pinned = o["zenEssential"].as_bool().or(o["pinned"].as_bool()).unwrap_or(false);
        Some(SavedTab {
            url: url.into(),
            title: e["title"].as_str().unwrap_or("").into(),
            pinned,
            ..Default::default()
        })
    };
    Some(windows.iter().filter_map(|w| w["tabs"].as_array()).flatten().filter_map(tab).collect())
}
#[derive(Default)]
struct ArcSidebar {
    /// Pages kept in folders, under the name of their space.
    favorites: Vec<Favorite>,
    tabs: Vec<SavedTab>,
    spaces: Vec<String>,
}
/// Lists hold an id, then the object with this id, and so on.
fn arc_sidebar(j: &Value, profile: &str) -> Option<ArcSidebar> {
    let containers = j["sidebar"]["containers"].as_array()?;
    let c = containers.iter().find(|c| c["items"].is_array() && c["spaces"].is_array())?;
    let items: HashMap<&str, &Value> =
        c["items"].as_array()?.iter().filter_map(|i| Some((i["id"].as_str()?, i))).collect();
    let mut out = ArcSidebar::default();

    // Arc calls them favorites. They stay visible in every space, like the essentials of Lys.
    for id in c["topAppsContainerIDs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        arc_tabs(&items, id, &mut vec![], &mut |url, title, _| {
            out.tabs.push(SavedTab { url, title, pinned: true, ..Default::default() })
        });
    }
    for s in c["spaces"].as_array()?.iter().filter(|s| s.is_object()) {
        let of = &s["profile"];
        let of = of["custom"]["_0"]["directoryBasename"].as_str().unwrap_or("Default");
        if of != profile {
            continue;
        }
        let n = out.spaces.len();
        let name = s["title"].as_str().unwrap_or("").trim().to_string();
        // Pinned pages come first, as in the sidebar of Arc.
        let Some(ids) = s["newContainerIDs"].as_array().or(s["containerIDs"].as_array()) else { continue };
        for kind in ["pinned", "unpinned"] {
            let at = ids.iter().position(|x| x == kind || x.get(kind).is_some());
            let Some(id) = at.and_then(|i| ids.get(i + 1)?.as_str()) else { continue };
            arc_tabs(&items, id, &mut vec![], &mut |url, title, folder| {
                if !folder.is_empty() {
                    let folder = [&name].into_iter().chain(folder).filter(|f| !f.is_empty()).cloned().collect();
                    out.favorites.push(Favorite { url: url.clone(), title: title.clone(), folder, tags: vec![] });
                }
                out.tabs.push(SavedTab { url, title, space: n, ..Default::default() });
            });
        }
        out.spaces.push(name);
    }
    Some(out)
}
fn arc_tabs(
    items: &HashMap<&str, &Value>,
    id: &str,
    folder: &mut Vec<String>,
    found: &mut impl FnMut(String, String, &[String]),
) {
    let children = items.get(id).and_then(|i| i["childrenIds"].as_array());
    for c in children.into_iter().flatten().filter_map(|c| items.get(c.as_str()?)) {
        let title = c["title"].as_str().unwrap_or("").trim();
        let tab = &c["data"]["tab"];
        if tab.is_object() {
            if let Some(url) = tab["savedURL"].as_str().filter(|u| is_web(u)) {
                let title = if title.is_empty() { tab["savedTitle"].as_str().unwrap_or("") } else { title };
                found(url.into(), title.into(), folder);
            }
        // A damaged file could hold a folder inside itself.
        } else if folder.len() < 16 {
            // Pages shown side by side are grouped too, but without a name.
            let named = !title.is_empty();
            if named {
                folder.push(title.into());
            }
            if let Some(id) = c["id"].as_str().filter(|x| *x != id) {
                arc_tabs(items, id, folder, found);
            }
            if named {
                folder.pop();
            }
        }
    }
}
/// Mozilla files: a signature, the unpacked size, then one LZ4 block.
fn unpack_mozilla(b: &[u8]) -> Option<Vec<u8>> {
    const LIMIT: usize = 256 << 20;
    let b = b.strip_prefix(b"mozLz40\0")?;
    let size = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
    let mut b = b.get(4..)?.iter().copied();
    if size > LIMIT {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    let length = |start: u8, b: &mut dyn Iterator<Item = u8>| {
        let mut n = start as usize;
        if start == 15 {
            loop {
                let x = b.next()?;
                n += x as usize;
                if x < 255 {
                    break;
                }
            }
        }
        Some(n)
    };
    while let Some(token) = b.next() {
        let n = length(token >> 4, &mut b)?;
        out.extend(b.by_ref().take(n));
        // The last sequence has no match.
        let Some(low) = b.next() else { break };
        let distance = u16::from_le_bytes([low, b.next()?]) as usize;
        let n = length(token & 15, &mut b)? + 4;
        let from = out.len().checked_sub(distance).filter(|_| distance > 0)?;
        if out.len() + n > size {
            return None;
        }
        for i in from..from + n {
            out.push(out[i]);
        }
    }
    (out.len() == size).then_some(out)
}

// Settings
fn search_engine(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    if name.starts_with("ddg") {
        return Some("DuckDuckGo");
    }
    SEARCH_ENGINES.iter().map(|m| m.0).find(|m| name.contains(&m.to_lowercase()))
}
fn chromium_settings(dir: &Path) -> FoundSettings {
    let j = read_json(&dir.join("Preferences")).unwrap_or_default();
    let secure = read_json(&dir.join("Secure Preferences")).unwrap_or_default();
    let get = |path: &str| secure.pointer(path).or(j.pointer(path)).cloned().unwrap_or_default();
    FoundSettings {
        search_engine: get("/default_search_provider_data/template_url_data/short_name")
            .as_str()
            .and_then(search_engine),
        startup: match get("/session/restore_on_startup").as_u64() {
            Some(1) => Some("restore"),
            Some(4 | 5) => Some("new"),
            _ => None,
        },
        download_folder: get("/download/default_directory").as_str().filter(|f| !f.is_empty()).map(String::from),
        favorites_bar: get("/bookmark_bar/show_on_all_tabs").as_bool(),
        home_page: match get("/homepage").as_str() {
            Some(u) if get("/homepage_is_newtabpage").as_bool() != Some(true) => Some(u.to_string()),
            _ => get("/session/startup_urls/0").as_str().map(String::from),
        }
        .filter(|u| is_web(u)),
    }
}
fn firefox_settings(dir: &Path) -> FoundSettings {
    let text = fs::read_to_string(dir.join("prefs.js")).unwrap_or_default();
    let get = |name: &str| -> Value {
        let start = format!("user_pref(\"{name}\", ");
        text.lines()
            .find_map(|l| serde_json::from_str(l.strip_prefix(&start)?.trim_end().strip_suffix(");")?).ok())
            .unwrap_or_default()
    };
    let engine = fs::read(dir.join("search.json.mozlz4")).ok().and_then(|b| unpack_mozilla(&b));
    let engine: Value = engine.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    FoundSettings {
        search_engine: engine["metaData"]["defaultEngineId"].as_str().and_then(search_engine),
        startup: match get("browser.startup.page").as_u64() {
            Some(3) => Some("restore"),
            Some(0 | 1) => Some("new"),
            _ => None,
        },
        download_folder: (get("browser.download.folderList").as_u64() == Some(2))
            .then(|| get("browser.download.dir").as_str().map(String::from))
            .flatten(),
        favorites_bar: match get("browser.toolbars.bookmarks.visibility").as_str() {
            Some("always") => Some(true),
            Some("never") => Some(false),
            _ => None,
        },
        home_page: get("browser.startup.homepage")
            .as_str()
            .and_then(|u| u.split('|').next())
            .filter(|u| is_web(u))
            .map(String::from),
    }
}

// Icons
/// Keeps the icons of the imported sites, so that they do not have to be opened first.
fn save_icons<'a>(source: &Source, copies: &Copies, urls: impl Iterator<Item = &'a String>) {
    let mut sites = HashSet::new();
    let urls: Vec<_> = urls.filter(|u| sites.insert(store::host(u)) && !store::icon_path(u).exists()).collect();
    if urls.is_empty() {
        return;
    }
    let (file, sql) = if source.firefox {
        (
            "favicons.sqlite",
            "SELECT i.data FROM moz_pages_w_icons p JOIN moz_icons_to_pages l ON l.page_id = p.id \
             JOIN moz_icons i ON i.id = l.icon_id WHERE p.page_url = ?1 AND i.width < 256 ORDER BY i.width DESC",
        )
    } else {
        (
            "Favicons",
            "SELECT b.image_data FROM icon_mapping m JOIN favicon_bitmaps b ON b.icon_id = m.icon_id \
             WHERE m.page_url = ?1 ORDER BY b.width DESC",
        )
    };
    let Some(db) = copies.open(&source.dir.join(file)) else { return };
    for u in urls {
        let mut icon = vec![];
        db.each(sql, Some(u), |r| {
            if icon.is_empty() {
                icon = r.blob(0);
            }
            if !icon.starts_with(b"\x89PNG") {
                icon.clear();
            }
        });
        if !icon.is_empty() {
            let _ = fs::write(store::icon_path(u), icon);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_favorite_folders() {
        let j = serde_json::json!({ "roots": {
            "bookmark_bar": { "children": [
                { "type": "url", "name": "A", "url": "https://a.fr/" },
                { "type": "folder", "name": "F", "children": [
                    { "type": "folder", "name": "G", "children": [{ "type": "url", "name": "B", "url": "https://b.fr/" }] }] },
                { "type": "url", "name": "Script", "url": "javascript:alert(1)" }] },
            "other": { "children": [{ "type": "url", "name": "C", "url": "https://c.fr/" }] } } });
        let v: Vec<_> = chromium_favorites(&j, "Other").into_iter().map(|f| (f.title, f.folder.join("/"))).collect();
        assert_eq!(v, [("A".into(), "".into()), ("B".into(), "F/G".into()), ("C".into(), "Other".to_string())]);
        assert!(chromium_favorites(&Value::Null, "Other").is_empty());
    }
    #[test]
    fn reads_arc_spaces() {
        let page = |id: &str, n: u32| {
            let tab = serde_json::json!({ "savedURL": format!("https://{n}.fr/"), "savedTitle": format!("T{n}") });
            serde_json::json!({ "id": id, "title": null, "data": { "tab": tab } })
        };
        let list = |id: &str, title: &str, children: &[&str]| serde_json::json!({ "id": id, "title": title, "childrenIds": children, "data": { "list": {} } });
        let j = serde_json::json!({ "sidebar": { "containers": [{ "global": {} }, {
            "topAppsContainerIDs": [{ "default": true }, "top"],
            "spaces": [
                "s1", { "id": "s1", "title": "Work", "profile": { "default": true },
                    "newContainerIDs": [{ "unpinned": {} }, "u1", { "pinned": {} }, "p1"] },
                "s2", { "id": "s2", "title": "Other", "containerIDs": ["pinned", "p2"],
                    "profile": { "custom": { "_0": { "directoryBasename": "Profile 1" } } } }],
            "items": [list("top", "", &["a"]), page("a", 1), list("u1", "", &["b"]), page("b", 2),
                list("p1", "", &["f", "c"]), page("c", 3), list("f", "Folder", &["d", "f"]), page("d", 4),
                list("p2", "", &["e"]), page("e", 5)] }] } });
        let v = arc_sidebar(&j, "Default").unwrap();
        let tabs: Vec<_> = v.tabs.iter().map(|o| (o.title.as_str(), o.pinned, o.space)).collect();
        assert_eq!(tabs, [("T1", true, 0), ("T4", false, 0), ("T3", false, 0), ("T2", false, 0)]);
        assert_eq!((v.spaces, v.favorites[0].folder.join("/")), (vec!["Work".to_string()], "Work/Folder".into()));
        assert_eq!(arc_sidebar(&j, "Profile 1").unwrap().spaces, ["Other"]);
        assert!(arc_sidebar(&Value::Null, "Default").is_none());
    }
    #[test]
    fn unpacks_lz4() {
        // 4 literals, then 8 bytes copied from 4 bytes back, then 5 literals.
        let mut b = b"mozLz40\0\x11\0\0\0\x44abcd\x04\0\x50hello".to_vec();
        assert_eq!(unpack_mozilla(&b).unwrap(), b"abcdabcdabcdhello");
        b[18] = 9;
        assert!(unpack_mozilla(&b).is_none());
        assert!(unpack_mozilla(b"mozLz40\0").is_none());
        assert!(unpack_mozilla(b"other").is_none());
    }
    #[test]
    fn replays_session_commands() {
        let command = |id: u8, data: &[u8]| {
            let mut v = (data.len() as u16 + 1).to_le_bytes().to_vec();
            v.push(id);
            v.extend(data);
            v
        };
        let ints = |v: &[i32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let page = |tab: i32, index: i32, url: &str| {
            let mut v = ints(&[0, tab, index, url.len() as i32]);
            v.extend(url.bytes());
            v.resize(v.len().next_multiple_of(4), 0);
            v.extend(ints(&[1]));
            v.extend([b'T', 0, 0, 0]);
            v
        };
        let mut b = b"SNSS\x03\0\0\0".to_vec();
        for (tab, index) in [(10, 1), (11, 0), (12, 2)] {
            b.extend(command(0, &ints(&[1, tab])));
            b.extend(command(2, &ints(&[tab, index])));
            b.extend(command(6, &page(tab, 0, &format!("https://{tab}.fr/"))));
        }
        b.extend(command(6, &page(10, 1, "https://next.fr/")));
        b.extend(command(7, &ints(&[10, 1])));
        b.extend(command(12, &ints(&[11, 1])));
        b.extend(command(16, &ints(&[12, 0, 0, 0])));
        let v: Vec<_> = parse_session(&b).into_iter().map(|o| (o.url, o.title, o.pinned)).collect();
        assert_eq!(
            v,
            [("https://11.fr/".into(), "T".into(), true), ("https://next.fr/".into(), "T".to_string(), false)]
        );
        for n in 0..b.len() {
            parse_session(&b[..n]);
        }
    }
    #[test]
    fn finds_firefox_profiles() {
        let ini = "[Install1]\nDefault=x\n\n[Profile1]\nName=Work\nIsRelative=0\nPath=/data/w\n\n[Profile0]\nName=default\nIsRelative=1\nPath=Profiles/abc.default\n";
        let v = firefox_profiles(ini, Path::new("R"));
        assert_eq!(v[0], ("Work".into(), PathBuf::from("/data/w")));
        assert_eq!(v[1], ("default".into(), Path::new("R").join("Profiles/abc.default")));
    }
}
