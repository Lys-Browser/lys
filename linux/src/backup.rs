//! Copies of the settings, spaces, tabs and favorites, made once a day, and the way back.
use crate::store::{self, Favorite, Reading, SavedDownload, SavedWindow, Session, Settings, Space, Visit};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{cell::RefCell, fs, path::PathBuf};

pub const FOLDER: &str = "backups";
/// What the next start puts back.
pub const WAITING: &str = "restore.json";
/// Days that are kept, then copies made before something was put back.
const KEPT: [usize; 2] = [7, 3];

fn folder() -> PathBuf {
    store::profile_dir().join(FOLDER)
}
/// `2026-12-20.json`, with the time when it is wanted. Names sort by date.
fn file_name(with_time: bool) -> String {
    let form = if with_time { "%Y-%m-%d-%H%M%S.json" } else { "%Y-%m-%d.json" };
    chrono::Local::now().format(form).to_string()
}

/// The part that backups and exports share.
pub fn contents(
    settings: &Settings,
    spaces: &[Space],
    windows: &[SavedWindow],
    favorites: &[Favorite],
    reading: &[Reading],
) -> Value {
    let tabs: Vec<_> = windows.iter().flat_map(|w| &w.tabs).filter(|o| o.url.starts_with("http")).collect();
    let folders: Vec<_> = windows.iter().flat_map(|w| &w.folders).collect();
    let splits: Vec<_> = windows.iter().flat_map(|w| &w.splits).collect();
    let (space, active) = windows.first().map_or((0, 0), |w| (w.space, w.active));
    json!({
        "application": crate::window::APP_NAME, "version": env!("CARGO_PKG_VERSION"), "exported": store::now(),
        "settings": settings, "spaces": spaces, "tabs": tabs, "folders": folders, "splits": splits,
        "space": space, "active": active, "favorites": favorites, "reading": reading,
    })
}
/// Copies what is on the disk. The windows are saved often enough.
fn copy_now(name: &str) {
    let Some(s) = store::load::<Session>("session.json") else { return };
    let mut windows = vec![s.main];
    windows.extend(s.more_windows);
    let favorites: Vec<Favorite> = store::load("favorites.json").unwrap_or_default();
    let reading: Vec<Reading> = store::load("reading.json").unwrap_or_default();
    let all = contents(&s.settings, &s.spaces, &windows, &favorites, &reading);
    if fs::create_dir_all(folder()).is_ok() {
        store::write_file(&folder().join(name), all.to_string().as_bytes());
        for old in too_old(names()) {
            let _ = fs::remove_file(folder().join(old));
        }
    }
}
/// Files of `FOLDER`, the last one first.
fn names() -> Vec<String> {
    let files = fs::read_dir(folder()).into_iter().flatten().flatten();
    let mut v: Vec<String> = files.filter_map(|f| f.file_name().into_string().ok()).filter(|n| is_ours(n)).collect();
    v.sort_by(|a, b| b.trim_end_matches(".json").cmp(a.trim_end_matches(".json")));
    v
}
fn is_ours(name: &str) -> bool {
    name.strip_suffix(".json").is_some_and(|n| {
        matches!(n.len(), 10 | 17) && n.starts_with("20") && n.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    })
}
fn too_old(names: Vec<String>) -> Vec<String> {
    let (days, others): (Vec<_>, Vec<_>) = names.into_iter().partition(|n| n.len() == 15);
    days.into_iter().skip(KEPT[0]).chain(others.into_iter().skip(KEPT[1])).collect()
}

/// Makes the copy of the day, if there is none yet.
pub fn daily() {
    thread_local!(static LAST: RefCell<String> = const { RefCell::new(String::new()) });
    let name = file_name(false);
    if LAST.replace(name.clone()) != name && !folder().join(&name).exists() {
        std::thread::spawn(move || copy_now(&name));
    }
}
/// What the settings page shows.
pub fn list() -> Vec<Value> {
    let count = |v: &Value, key: &str| v[key].as_array().map_or(0, Vec::len);
    let line = |name: &String| {
        let v = read(name)?;
        let (tabs, favorites) = (count(&v, "tabs"), count(&v, "favorites"));
        Some(json!({ "name": name, "time": v["exported"], "tabs": tabs, "favorites": favorites }))
    };
    names().iter().filter_map(line).collect()
}
pub fn read(name: &str) -> Option<Value> {
    let text = is_ours(name).then(|| fs::read(folder().join(name)).ok()).flatten()?;
    serde_json::from_slice(&text).ok()
}

fn part<T: DeserializeOwned>(v: &Value, key: &str) -> Option<T> {
    v.get(key).and_then(|x| serde_json::from_value(x.clone()).ok())
}
/// A part that is not there is fine. One that cannot be read is not.
fn fits<T: DeserializeOwned>(v: &Value, key: &str) -> bool {
    v.get(key).is_none() || part::<T>(v, key).is_some()
}
/// Whether Lys wrote this, and can read all of it.
pub fn is_usable(v: &Value) -> bool {
    v["application"] == crate::window::APP_NAME
        && part::<Settings>(v, "settings").is_some()
        && part::<Vec<Space>>(v, "spaces").is_some_and(|s| !s.is_empty())
        && serde_json::from_value::<SavedWindow>(v.clone()).is_ok()
        && fits::<Vec<Favorite>>(v, "favorites")
        && fits::<Vec<Reading>>(v, "reading")
        && fits::<Vec<Visit>>(v, "history")
        && fits::<Vec<SavedDownload>>(v, "downloads")
}
/// Runs before anything is read. What the user had is copied first.
pub fn restore_if_requested() {
    let Some(v) = store::load::<Value>(WAITING) else { return };
    // A file that stops Lys must not stop it twice.
    let _ = fs::remove_file(store::profile_dir().join(WAITING));
    if !is_usable(&v) {
        return;
    }
    copy_now(&file_name(true));
    let old: Session = store::load("session.json").unwrap_or_default();
    if let Ok(o) = serde_json::to_vec(&merge(old, &v)) {
        store::write("session.json", &o);
    }
    for key in ["favorites", "reading", "history", "downloads"] {
        if let Some(x) = v.get(key) {
            store::write(&format!("{key}.json"), x.to_string().as_bytes());
        }
    }
}
fn merge(old: Session, v: &Value) -> Session {
    let mut settings: Settings = part(v, "settings").unwrap_or_default();
    // These tell what is on this computer, not what the user chose.
    settings.site_apps = old.settings.site_apps;
    settings.passwords_moved = old.settings.passwords_moved;
    settings.news = old.settings.news;
    if !std::path::Path::new(&settings.download_folder).is_dir() {
        settings.download_folder = old.settings.download_folder;
    }
    if settings.home_background == "picture" && !store::profile_dir().join(store::HOME_PICTURE).exists() {
        settings.home_background = String::new();
    }
    settings.check();
    let mut main: SavedWindow = serde_json::from_value(v.clone()).unwrap_or_default();
    (main.window, main.maximized) = (old.main.window, old.main.maximized);
    let spaces: Vec<Space> = part(v, "spaces").unwrap_or(old.spaces);
    main.space = main.space.min(spaces.len().saturating_sub(1));
    Session { settings, spaces, main, more_windows: vec![] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Folder, SavedTab};
    #[test]
    fn comes_back_from_an_export() {
        let tab = |id, url: &str| SavedTab { id, url: url.into(), folder: 9, ..Default::default() };
        let window = |tabs| SavedWindow { tabs, active: 1, ..Default::default() };
        let mut first = window(vec![tab(1, "https://a.fr"), tab(2, "file:///c:/x")]);
        first.folders.push(Folder { id: 9, name: "f".into(), ..Default::default() });
        let windows = [first, window(vec![tab(3, "https://b.fr")])];
        let settings =
            Settings { theme: "light".into(), open_types: vec!["exe".into(), "pdf".into()], ..Default::default() };
        let v = contents(&settings, &[Space::default()], &windows, &[], &[]);
        assert!(is_usable(&v));
        let mut old = Session::default();
        old.settings.news = "1".into();
        old.main.window = Some([1, 2, 3, 4]);
        let s = merge(old, &v);
        assert_eq!((s.settings.theme.as_str(), s.settings.news.as_str()), ("light", "1"));
        assert_eq!(s.settings.open_types, ["pdf"]);
        assert_eq!(s.main.tabs.iter().map(|o| o.id).collect::<Vec<_>>(), [1, 3]);
        assert_eq!((s.main.folders.len(), s.main.active, s.main.window), (1, 1, Some([1, 2, 3, 4])));
    }
    #[test]
    fn refuses_other_files() {
        for v in [json!({}), json!([]), json!({ "application": "Lys" }), json!({ "application": "x", "settings": {} })]
        {
            assert!(!is_usable(&v));
        }
        let mut v = contents(&Settings::default(), &[Space::default()], &[], &[], &[]);
        assert!(is_usable(&v));
        v["favorites"] = json!("no");
        assert!(!is_usable(&v));
        assert!(!is_ours("../2026-12-20.json") && !is_ours("notes.json") && is_ours("2026-12-20-101010.json"));
    }
    #[test]
    fn keeps_the_last_copies() {
        let v = (10..20).rev().map(|d| format!("2026-12-{d}.json")).chain(["2026-12-01-101010.json".into()]);
        assert_eq!(too_old(v.collect()), ["2026-12-12.json", "2026-12-11.json", "2026-12-10.json"]);
    }
}
