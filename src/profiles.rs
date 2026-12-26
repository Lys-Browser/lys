//! Several profiles: each one has its own folder, and runs apart from the others.
use crate::{
    i18n::t,
    sharing,
    store::{self, Session},
    window,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, process::Command};

/// Names of the profiles, kept in the folder of the first one.
const LIST: &str = "profiles.json";
const FOLDER: &str = "profiles";

#[derive(Serialize, Deserialize, Clone)]
pub struct Profile {
    /// Empty for the first profile.
    pub folder: String,
    pub name: String,
}

/// Folder of the first profile, which holds the others.
pub fn root() -> PathBuf {
    let here = store::profile_dir();
    let up = here.parent().filter(|p| p.ends_with(FOLDER)).and_then(|p| p.parent());
    up.filter(|p| p.join(LIST).exists()).unwrap_or(here).to_path_buf()
}
fn path(folder: &str) -> PathBuf {
    if folder.is_empty() { root() } else { root().join(FOLDER).join(folder) }
}
/// Folder of the profile in use.
pub fn current() -> String {
    let here = store::profile_dir();
    if *here == root() { String::new() } else { here.file_name().unwrap_or_default().to_string_lossy().into() }
}
pub fn is_current(p: &Profile) -> bool {
    p.folder == current()
}
fn is_folder(name: &str) -> bool {
    !name.is_empty() && name.len() < 8 && name.bytes().all(|b| b.is_ascii_digit())
}
/// The first profile, then the others in the order they were made.
pub fn list() -> Vec<Profile> {
    let read = fs::read(root().join(LIST)).ok().and_then(|v| serde_json::from_slice::<Vec<Profile>>(&v).ok());
    let (first, mut others): (Vec<_>, Vec<_>) = read.unwrap_or_default().into_iter().partition(|p| p.folder.is_empty());
    others.retain(|p| is_folder(&p.folder));
    let first = first.into_iter().next().unwrap_or(Profile { folder: String::new(), name: t("main_profile") });
    others.insert(0, first);
    others
}
fn save(v: &[Profile]) {
    if let Ok(o) = serde_json::to_vec(v) {
        store::write_file(&root().join(LIST), &o);
    }
}
fn clean(name: &str) -> Option<String> {
    let name: String = name.trim().chars().take(40).collect();
    (!name.is_empty()).then_some(name)
}

pub fn add(name: &str) -> Option<Profile> {
    let (name, mut v) = (clean(name)?, list());
    let folder = (1..).map(|i: u32| i.to_string()).find(|f| !path(f).exists() && v.iter().all(|p| p.folder != *f))?;
    fs::create_dir_all(path(&folder)).ok()?;
    let p = Profile { folder, name };
    v.push(p.clone());
    save(&v);
    Some(p)
}
pub fn rename(folder: &str, name: &str) {
    let (Some(name), mut v) = (clean(name), list()) else { return };
    if let Some(p) = v.iter_mut().find(|p| p.folder == folder) {
        p.name = name;
        save(&v);
    }
}
pub fn is_open(p: &Profile) -> bool {
    is_current(p) || window::is_profile_open(&path(&p.folder))
}
/// Starts the profile, or shows its windows.
pub fn open(folder: &str) {
    let Some(p) = list().into_iter().find(|p| p.folder == folder) else { return };
    if let Ok(exe) = std::env::current_exe() {
        let mut command = Command::new(exe);
        if path(&p.folder) != store::usual_dir() {
            command.arg("--profile").arg(path(&p.folder));
        }
        let _ = command.spawn();
    }
}
/// Returns `false` while the profile is in use.
pub fn remove(folder: &str) -> bool {
    let mut v = list();
    let Some(p) = v.iter().find(|p| p.folder == folder && is_folder(folder)) else { return false };
    if is_open(p) {
        return false;
    }
    // Windows refuses to rename a folder while a program uses one of its files.
    let (here, away) = (path(folder), path(&format!("{folder}.deleted")));
    let _ = fs::remove_dir_all(&away);
    if here.exists() && fs::rename(&here, &away).is_err() {
        return false;
    }
    let session = fs::read(away.join("session.json")).ok().and_then(|o| serde_json::from_slice::<Session>(&o).ok());
    session.unwrap_or_default().settings.site_apps.iter().for_each(sharing::remove_site);
    v.retain(|p| p.folder != folder);
    save(&v);
    std::thread::spawn(move || fs::remove_dir_all(away));
    true
}
/// What the settings page shows.
pub fn state() -> serde_json::Value {
    let line = |p: &Profile| serde_json::json!({ "folder": p.folder, "name": p.name, "current": is_current(p), "open": is_open(p) });
    list().iter().map(line).collect()
}
