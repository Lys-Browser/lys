//! Extensions from the Chrome Web Store or from the other browsers of this computer.
//! The engine loads them from a folder and has no store, no buttons and no updates of its own.
use crate::{crx, crypto, store};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{Win32::System::Com::Urlmon::URLDownloadToFileW, core::HSTRING};

pub const STORE_URL: &str = "https://chromewebstore.google.com/category/extensions";
const CHROME_STORE: &str = "https://clients2.google.com/service/update2/crx";
const EDGE_STORE: &str = "https://edge.microsoft.com/extensionwebstorebase/v1/crx";
const FILE: &str = "extensions.json";
/// File added to a waiting version when the user accepts it.
const ALLOWED: &str = "lys-allowed";
const BRIDGE: &str = include_str!("../pages/extension/bridge.js");
const OPEN: &str = include_str!("../pages/extension/open.js");

/// An extension added to Lys, kept in `extensions.json` so that its button shows before the engine starts.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Has a button in the toolbar. Those of older versions all had one.
    #[serde(default = "shown")]
    pub pinned: bool,
}
fn shown() -> bool {
    true
}
pub fn load() -> Vec<Extension> {
    let v: Vec<Extension> = store::load(FILE).unwrap_or_default();
    v.into_iter().filter(|x| is_installed(&x.id)).collect()
}
pub fn save(v: &[Extension]) {
    if let Ok(b) = serde_json::to_vec(v) {
        store::write(FILE, &b);
    }
}

/// What an extension can do, for the user to accept: the key of a text, and the site it is about.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Access(pub &'static str, pub String);

/// Checked, waiting for the user to accept it.
pub struct Pending {
    pub id: String,
    pub name: String,
    pub access: Vec<Access>,
    /// Folder of the user it was copied from, when it does not come from the store.
    pub source: Option<PathBuf>,
}

#[derive(Serialize)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub browser: &'static str,
    #[serde(skip)]
    dir: PathBuf,
}

/// Looks in the profiles of the other browsers, given with their name.
pub fn found<'a>(profiles: impl Iterator<Item = (&'static str, &'a Path)>, language: &str) -> Vec<Found> {
    let mut v: Vec<Found> = vec![];
    for (browser, profile) in profiles {
        for e in fs::read_dir(profile.join("Extensions")).into_iter().flatten().flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if !is_id(&id) || v.iter().any(|x| x.id == id) {
                continue;
            }
            // Each version has its folder, such as `1.10.2_0`.
            let number = |p: &Path| number(&p.file_name().unwrap_or_default().to_string_lossy());
            let versions = fs::read_dir(e.path()).into_iter().flatten().flatten().map(|v| v.path());
            let Some(dir) = versions.filter(|d| d.join("manifest.json").is_file()).max_by_key(|d| number(d)) else {
                continue;
            };
            if let Some(name) = manifest(&dir).and_then(|m| usable_name(&m, &dir, language)) {
                v.push(Found { id, name, browser, dir });
            }
        }
    }
    v.sort_by_key(|x| x.name.to_lowercase());
    v
}
fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}
fn manifest(dir: &Path) -> Option<Value> {
    let text = fs::read_to_string(dir.join("manifest.json")).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}
/// `None` for themes, web apps and old extensions, which the engine does not load.
fn usable_name(m: &Value, dir: &Path, language: &str) -> Option<String> {
    if m["manifest_version"].as_u64()? < 3 || m["theme"].is_object() || m["app"].is_object() {
        return None;
    }
    let name = m["name"].as_str()?;
    let Some(key) = name.strip_prefix("__MSG_").and_then(|n| n.strip_suffix("__")) else {
        return Some(name.into());
    };
    let text = |folder: &str| {
        let file = dir.join("_locales").join(folder).join("messages.json");
        let file = fs::read_to_string(file).ok()?;
        let texts: Value = serde_json::from_str(file.trim_start_matches('\u{feff}')).ok()?;
        let text = texts.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))?.1;
        text["message"].as_str().map(String::from)
    };
    let region = language.replace('-', "_");
    text(&region).or_else(|| text(region.split('_').next()?)).or_else(|| text(m["default_locale"].as_str()?))
}

fn root() -> PathBuf {
    store::profile_dir().join("extensions")
}
pub fn folder(id: &str) -> PathBuf {
    root().join(id)
}
/// A new version, used at the next start.
fn update_folder(id: &str) -> PathBuf {
    root().join(format!("{id}.update"))
}
pub fn any() -> bool {
    root().is_dir()
}
pub fn is_installed(id: &str) -> bool {
    is_id(id) && folder(id).is_dir()
}
fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)?.flatten() {
        let to = to.join(e.file_name());
        // Signatures of the store, which the engine refuses in a folder, and the history of a project.
        if e.file_name() == "_metadata" || e.file_name() == ".git" {
            continue;
        }
        if e.file_type()?.is_dir() { copy_all(&e.path(), &to)? } else { fs::copy(e.path(), to).map(drop)? }
    }
    Ok(())
}
/// Copies the extension, so that it keeps working without the other browser. Returns its new folder.
pub fn copy(f: &Found) -> Option<PathBuf> {
    let to = folder(&f.id);
    delete(&f.id);
    copy_all(&f.dir, &to).ok()?;
    prepare(&to, None).map(|_| to)
}
pub fn delete(id: &str) {
    if is_id(id) {
        for d in [folder(id), update_folder(id)] {
            let _ = fs::remove_dir_all(d);
        }
        let _ = fs::remove_file(source_file(id));
    }
}

// Extensions of the user
/// Holds the folder that an extension was copied from.
fn source_file(id: &str) -> PathBuf {
    root().join(format!("{id}.source"))
}
pub fn source(id: &str) -> Option<String> {
    fs::read_to_string(source_file(id)).ok().filter(|_| is_id(id))
}
/// The key that an extension gives itself, or else one of its folder, so that it keeps its id and its data.
fn key_of(m: &Value, from: &Path) -> Vec<u8> {
    let own = m["key"].as_str().and_then(|k| BASE64_STANDARD.decode(k.split_whitespace().collect::<String>()).ok());
    let folder = || crypto::sha256(&[b"lys-extension", from.to_string_lossy().to_lowercase().as_bytes()]);
    own.filter(|k| !k.is_empty()).unwrap_or_else(folder)
}
/// Copies an extension that the user made. Slow, so it runs on its own thread.
pub fn take_folder(from: &Path, language: &str) -> Result<Pending, &'static str> {
    let from = from.canonicalize().map_err(|_| "extension_no_manifest")?;
    let m = manifest(&from).ok_or("extension_no_manifest")?;
    let name = usable_name(&m, &from, language).ok_or("extension_not_supported")?;
    let key = key_of(&m, &from);
    let id = crx::id_of(&key);
    let to = root().join(format!("{id}.new"));
    let _ = fs::remove_dir_all(&to);
    fs::create_dir_all(root()).map_err(|_| "extension_failed")?;
    // The copy would never end inside the folder that it copies.
    let apart = root().canonicalize().is_ok_and(|r| !r.starts_with(&from));
    let done = (apart && copy_all(&from, &to).is_ok()).then(|| prepare_own(&to, &key)).flatten();
    if done.is_none() {
        let _ = fs::remove_dir_all(&to);
        return Err("extension_failed");
    }
    Ok(Pending { id, name, access: access(&m), source: Some(from) })
}
fn prepare_own(dir: &Path, key: &[u8]) -> Option<()> {
    let mut m = manifest(dir)?;
    // The store must not replace it by its own version.
    m.as_object_mut()?.remove("update_url");
    fs::write(dir.join("manifest.json"), serde_json::to_vec(&m).ok()?).ok()?;
    prepare(dir, Some(key))
}
/// Whether the extension on this computer can already do all of this.
pub fn is_allowed(p: &Pending) -> bool {
    manifest(&folder(&p.id)).is_some_and(|m| !more_access(&p.access, &access(&m)))
}

/// Adds the scripts that let an extension know the tab on screen, and the key that gives it its id.
fn prepare(dir: &Path, key: Option<&[u8]>) -> Option<()> {
    let mut m = manifest(dir)?;
    if let Some(k) = key {
        m["key"] = BASE64_STANDARD.encode(k).into();
    }
    fs::write(dir.join("lys-bridge.js"), BRIDGE).ok()?;
    fs::write(dir.join("lys-open.js"), OPEN).ok()?;
    fs::write(dir.join("lys-open.html"), include_str!("../pages/extension/open.html")).ok()?;
    let worker = m["background"]["service_worker"].as_str().map(|w| w.trim_start_matches(['.', '/']).to_string());
    if let Some(worker) = worker.filter(|w| !w.ends_with("lys-worker.js")) {
        // It stays in the same folder, because the worker loads its other files from there.
        let (path, file) = worker.rsplit_once('/').map_or(("", worker.as_str()), |x| x);
        let file = serde_json::to_string(&format!("./{file}")).ok()?;
        let code = if m["background"]["type"] == "module" {
            format!("import '/lys-bridge.js';\nimport {file};\n")
        } else {
            format!("importScripts('/lys-bridge.js', {file});\n")
        };
        let wrapper = if path.is_empty() { "lys-worker.js".into() } else { format!("{path}/lys-worker.js") };
        fs::write(dir.join(&wrapper), code).ok()?;
        m["background"]["service_worker"] = wrapper.into();
    }
    fs::write(dir.join("manifest.json"), serde_json::to_vec(&m).ok()?).ok()
}

/// Whether its scripts are those of this version of Lys.
fn is_prepared(dir: &Path) -> bool {
    let same = |file: &str, text: &str| fs::read(dir.join(file)).is_ok_and(|b| b == text.as_bytes());
    same("lys-bridge.js", BRIDGE) && same("lys-open.js", OPEN) && dir.join("lys-open.html").exists()
}

/// Script for the window of an extension, opened over the given tab.
pub fn panel_script(tab: &str) -> String {
    let parts = [BRIDGE, include_str!("../pages/extension/popup.js")];
    format!("if(location.protocol==='chrome-extension:'){{globalThis.lysTab={tab};\n{}}}", parts.join("\n"))
}
/// Script for the side panel of an extension. `tab` is `null` when it stays beside every tab.
pub fn side_script(tab: &str) -> String {
    format!("if(location.protocol==='chrome-extension:'){{globalThis.lysSide=true;globalThis.lysTab={tab};\n{BRIDGE}}}")
}
/// Reads what the bridge says of a side panel: whether it belongs to the tab, and its page.
pub fn side_page<'a>(id: &str, message: &'a str) -> Option<(bool, &'a str)> {
    let (own, url) = message.split_at_checked(1)?;
    let page = url.strip_prefix("chrome-extension://")?.strip_prefix(id)?;
    page.starts_with('/').then_some((own == "1", url))
}
/// Whether pressing the button does something.
pub fn has_button(id: &str) -> bool {
    is_id(id) && manifest(&folder(id)).is_some_and(|m| m["action"].is_object())
}
/// Page that a press on the button loads.
pub fn open_page(id: &str) -> String {
    format!("chrome-extension://{id}/lys-open.html")
}
/// Page with the options of the extension.
pub fn options(id: &str) -> Option<String> {
    let m = manifest(&folder(id)).filter(|_| is_id(id))?;
    let page = ["/options_ui/page", "/options_page"].iter().find_map(|p| m.pointer(p)?.as_str())?;
    Some(format!("chrome-extension://{id}/{}", page.trim_start_matches('/')))
}
pub fn version(id: &str) -> Option<String> {
    manifest(&folder(id)).filter(|_| is_id(id))?["version"].as_str().map(String::from)
}
/// Image of the button, at least 32 pixels wide when there is one.
pub fn icon(id: &str) -> Option<Vec<u8>> {
    let dir = folder(id);
    let m = manifest(&dir).filter(|_| is_id(id))?;
    let best = |v: &Value| -> Option<String> {
        if let Some(one) = v.as_str() {
            return Some(one.into());
        }
        let mut sizes: Vec<(u32, &str)> =
            v.as_object()?.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?))).collect();
        sizes.sort();
        sizes.iter().find(|s| s.0 >= 32).or(sizes.last()).map(|s| s.1.into())
    };
    let path = best(&m["icons"]).or_else(|| best(&m["action"]["default_icon"]))?;
    let path = dir.join(path.trim_start_matches('/')).canonicalize().ok()?;
    // The manifest could name a file outside of the folder.
    if path.starts_with(dir.canonicalize().ok()?) { fs::read(path).ok() } else { None }
}

/// Everything that the manifest asks for, most important first.
fn access(m: &Value) -> Vec<Access> {
    let list = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
    };
    let permissions = list(&m["permissions"]);
    let mut sites = list(&m["host_permissions"]);
    for script in m["content_scripts"].as_array().into_iter().flatten() {
        sites.extend(list(&script["matches"]));
    }
    let site = |s: &String| -> Option<String> {
        if s == "<all_urls>" {
            return Some("*".into());
        }
        let (scheme, rest) = s.split_once("://")?;
        let host = rest.split('/').next()?.trim_start_matches("*.");
        (["http", "https", "*"].contains(&scheme) && !host.is_empty()).then(|| host.into())
    };
    let mut hosts: Vec<_> = sites.iter().filter_map(site).collect();
    hosts.sort();
    hosts.dedup();
    let mut v = vec![];
    if hosts.iter().any(|h| h == "*") {
        v.push(Access("access_all_sites", String::new()));
    } else {
        v.extend(hosts.into_iter().map(|h| Access("access_site", h)));
        if ["tabs", "webNavigation", "history", "topSites"].iter().any(|p| permissions.iter().any(|x| x == p)) {
            v.push(Access("access_history", String::new()));
        }
    }
    for (permission, text) in [
        ("nativeMessaging", "access_programs"),
        ("clipboardRead", "access_clipboard"),
        ("downloads", "access_downloads"),
        ("privacy", "access_privacy"),
        ("proxy", "access_proxy"),
        ("management", "access_extensions"),
        ("debugger", "access_debugger"),
    ] {
        if permissions.iter().any(|p| p == permission) {
            v.push(Access(text, String::new()));
        }
    }
    v
}
/// Whether a new version can do more than what the user accepted.
fn more_access(new: &[Access], old: &[Access]) -> bool {
    let all = old.iter().any(|a| a.0 == "access_all_sites");
    new.iter().any(|a| !(old.contains(a) || all && ["access_site", "access_history"].contains(&a.0)))
}

// Store
pub fn is_store(url: &str) -> bool {
    url.starts_with("https://chromewebstore.google.com/")
}
/// Id of the extension shown by this page of the Chrome Web Store.
pub fn id_in_store(url: &str) -> Option<&str> {
    let path = url.strip_prefix("https://chromewebstore.google.com/")?;
    let mut parts = path.split(['?', '#']).next()?.split('/');
    let is_detail = parts.by_ref().any(|p| p == "detail");
    parts.filter(|_| is_detail).find(|p| is_id(p))
}
fn query(store: &str, kind: &str, engine: &str) -> String {
    format!("{store}?response={kind}&acceptformat=crx3&prodversion={engine}")
}
/// `to` must not exist yet.
fn fetch(url: &str, id: &str, to: &Path) -> Result<(), &'static str> {
    let package = root().join(format!("{id}.crx"));
    let _ = fs::create_dir_all(root());
    let received =
        unsafe { URLDownloadToFileW(None, &HSTRING::from(url), &HSTRING::from(package.as_os_str()), 0, None) };
    let content = fs::read(&package);
    let _ = fs::remove_file(&package);
    let content = content.ok().filter(|_| received.is_ok()).ok_or("extension_not_received")?;
    // The folder only gets its final name once it is complete.
    let part = root().join(format!("{id}.part"));
    let _ = fs::remove_dir_all(&part);
    let done = crx::extract(&content, id, &part)
        .and_then(|key| prepare(&part, Some(&key)))
        .ok_or("extension_failed")
        .and_then(|_| {
            let _ = fs::remove_dir_all(to);
            fs::rename(&part, to).map_err(|_| "extension_failed")
        });
    let _ = fs::remove_dir_all(&part);
    done
}
/// Downloads an extension from the Chrome Web Store. Slow, so it runs on its own thread.
pub fn download(id: &str, engine: &str, language: &str) -> Result<Pending, &'static str> {
    let url = format!("{}&x=id%3D{id}%26installsource%3Dondemand%26uc", query(CHROME_STORE, "redirect", engine));
    let to = root().join(format!("{id}.new"));
    fetch(&url, id, &to)?;
    let m = manifest(&to).ok_or("extension_failed")?;
    match usable_name(&m, &to, language) {
        Some(name) => Ok(Pending { id: id.into(), name, access: access(&m), source: None }),
        None => {
            let _ = fs::remove_dir_all(&to);
            Err("extension_not_supported")
        }
    }
}
/// The user accepted the extension. Returns its folder, ready for the engine.
pub fn accept(p: &Pending) -> Option<PathBuf> {
    delete(&p.id);
    let to = folder(&p.id);
    fs::rename(root().join(format!("{}.new", p.id)), &to).ok()?;
    if let Some(from) = &p.source {
        let from = from.to_string_lossy();
        // Written the way Windows shows it, except on a network.
        let shown = from.strip_prefix(r"\\?\").filter(|f| !f.starts_with("UNC"));
        let _ = fs::write(source_file(&p.id), shown.unwrap_or(&from));
    }
    Some(to)
}
pub fn refuse(p: &Pending) {
    let _ = fs::remove_dir_all(root().join(format!("{}.new", p.id)));
}

// Updates
/// What the waiting version can do, if the user has to accept it first.
pub fn new_access(id: &str) -> Option<Vec<Access>> {
    let waiting = manifest(&update_folder(id)).filter(|_| !update_folder(id).join(ALLOWED).exists())?;
    let (new, old) = (access(&waiting), access(&manifest(&folder(id))?));
    more_access(&new, &old).then_some(new)
}
/// Replaces the files of an extension by its waiting version.
fn use_update(id: &str) {
    let (to, new, old) = (folder(id), update_folder(id), root().join(format!("{id}.old")));
    let _ = fs::remove_dir_all(&old);
    if fs::rename(&to, &old).is_ok() {
        if fs::rename(&new, &to).is_err() {
            let _ = fs::rename(&old, &to);
        }
        let _ = fs::remove_dir_all(&old);
    }
}
/// The user agrees with everything that the waiting version can do.
pub fn allow_update(id: &str) {
    if is_id(id) {
        let _ = fs::write(update_folder(id).join(ALLOWED), b"");
    }
}
/// Puts everything in order before the engine reads the folders. Nothing to do on most starts.
pub fn tidy() {
    for e in fs::read_dir(root()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        match name.split_once('.') {
            Some((id, "old")) if is_id(id) && !folder(id).exists() => drop(fs::rename(e.path(), folder(id))),
            Some((id, "new" | "part" | "old")) if is_id(id) => drop(fs::remove_dir_all(e.path())),
            Some((id, "update")) if !is_installed(id) => drop(fs::remove_dir_all(e.path())),
            Some((id, "update")) if new_access(id).is_none() => use_update(id),
            _ => {}
        }
    }
    for e in fs::read_dir(root()).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        // Added by an earlier version of Lys.
        if is_id(&id) && !is_prepared(&e.path()) {
            let _ = prepare(&e.path(), None);
        }
    }
}
/// Once a day, downloads the new versions on its own thread. They are used at the next start.
pub fn look_for_updates(engine: String) {
    let mark = root().join("checked");
    let age = fs::metadata(&mark).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if !root().is_dir() || age.is_some_and(|a| a < Duration::from_secs(86400)) {
        return;
    }
    std::thread::spawn(move || {
        let mut complete = true;
        for store in [CHROME_STORE, EDGE_STORE] {
            let mut installed = vec![];
            for e in fs::read_dir(root()).into_iter().flatten().flatten() {
                let id = e.file_name().to_string_lossy().into_owned();
                let m = manifest(&e.path()).filter(|m| is_id(&id) && m["update_url"] == store);
                // A version that already waits is the one to compare with.
                let m = m.map(|m| manifest(&update_folder(&id)).unwrap_or(m));
                if let Some(version) = m.and_then(|m| m["version"].as_str().map(String::from)) {
                    installed.push((id, version));
                }
            }
            for some in installed.chunks(20) {
                complete &= update(store, some, &engine).is_some();
            }
        }
        if complete {
            let _ = fs::write(mark, b"");
        }
    });
}
/// Returns `None` when the store does not answer.
fn update(store: &str, installed: &[(String, String)], engine: &str) -> Option<()> {
    let mut url = query(store, "updatecheck", engine);
    for (id, version) in installed {
        url += &format!("&x=id%3D{id}%26v%3D{version}%26uc");
    }
    let file = root().join("updates.xml");
    let received = unsafe { URLDownloadToFileW(None, &HSTRING::from(url), &HSTRING::from(file.as_os_str()), 0, None) };
    let answer = fs::read_to_string(&file);
    let _ = fs::remove_file(&file);
    let answer = answer.ok().filter(|_| received.is_ok())?;
    for (id, package, version) in read_updates(&answer) {
        let newer = |old: &str| number(&version) > number(old);
        if installed.iter().any(|x| x.0 == id && newer(&x.1)) {
            let _ = fetch(&package, &id, &update_folder(&id));
        }
    }
    Some(())
}
/// Id, address and version of each package in the answer of a store.
fn read_updates(xml: &str) -> Vec<(String, String, String)> {
    let attribute = |tag: &str, name: &str| -> Option<String> {
        let value = tag.split_once(&format!(" {name}=\""))?.1.split_once('"')?.0;
        Some(value.replace("&amp;", "&"))
    };
    let app = |x: &str| {
        let check = x.split_once("<updatecheck")?.1.split_once('>')?.0;
        let package = attribute(check, "codebase").filter(|u| u.starts_with("https://"))?;
        Some((attribute(x, "appid")?, package, attribute(check, "version")?))
    };
    xml.split("<app").skip(1).filter_map(app).collect()
}
/// Compares versions such as `1.10.2`.
pub fn number(version: &str) -> Vec<u32> {
    version.split(['.', '_']).map(|x| x.parse().unwrap_or(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_extensions() {
        let root = std::env::temp_dir().join(format!("lys-extensions-{}", std::process::id()));
        let id = "abcdefghijklmnopabcdefghijklmnop";
        for (version, name) in [("1.9.0_0", "Old"), ("1.10.0_0", "__MSG_name__")] {
            let d = root.join("Extensions").join(id).join(version);
            fs::create_dir_all(d.join("_locales/en")).unwrap();
            let m = format!(r#"{{"manifest_version":3,"name":"{name}","default_locale":"en"}}"#);
            fs::write(d.join("manifest.json"), m).unwrap();
            fs::write(d.join("_locales/en/messages.json"), r#"{"Name":{"message":"New"}}"#).unwrap();
        }
        let v = found([("Chrome", root.as_path())].into_iter(), "en-US");
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].name.as_str(), v[0].id.as_str()), ("New", id));
    }
    #[test]
    fn gives_an_id_to_folders() {
        let id = |m: Value, folder: &str| crx::id_of(&key_of(&m, Path::new(folder)));
        let none = serde_json::json!({});
        assert!(is_id(&id(none.clone(), r"C:\a")));
        assert_eq!(id(none.clone(), r"C:\a"), id(none.clone(), r"c:\A"));
        assert_ne!(id(none.clone(), r"C:\a"), id(none.clone(), r"C:\b"));
        // The key of the extension goes first, unless it cannot be read.
        let own = serde_json::json!({ "key": "AAEC\nAwQ=" });
        assert_eq!(id(own, r"C:\a"), crx::id_of(&[0, 1, 2, 3, 4]));
        assert_eq!(id(serde_json::json!({ "key": "?" }), r"C:\a"), id(none, r"C:\a"));
    }
    #[test]
    fn reads_store_addresses() {
        let id = "abcdefghijklmnopabcdefghijklmnop";
        let url = format!("https://chromewebstore.google.com/detail/a-name/{id}?hl=fr");
        assert_eq!(id_in_store(&url), Some(id));
        assert_eq!(id_in_store(&format!("https://chromewebstore.google.com/detail/{id}")), Some(id));
        assert_eq!(id_in_store(&format!("https://chromewebstore.google.com/reviews/{id}")), None);
        assert_eq!(id_in_store(&format!("https://evil.com/detail/a/{id}")), None);
    }
    #[test]
    fn reads_side_panels() {
        let id = "abcdefghijklmnopabcdefghijklmnop";
        let page = format!("chrome-extension://{id}/side.html?tabId=4");
        assert_eq!(side_page(id, &format!("1{page}")), Some((true, page.as_str())));
        assert_eq!(side_page(id, &format!("0{page}")), Some((false, page.as_str())));
        assert_eq!(side_page(id, "1https://a.fr/"), None);
        assert_eq!(side_page(id, &format!("1chrome-extension://{id}a/side.html")), None);
        assert_eq!(side_page(id, ""), None);
    }
    #[test]
    fn reads_updates() {
        let xml = r#"<gupdate><app appid="aa" status="ok"><updatecheck codebase="https://x/a?b=1&amp;c=2" version="2.0"/>
            </app><app appid="bb" status="ok"><updatecheck status="noupdate"/></app>
            <app appid="cc"><updatecheck codebase="http://x" version="2"/></app></gupdate>"#;
        assert_eq!(read_updates(xml), [("aa".into(), "https://x/a?b=1&c=2".into(), "2.0".into())]);
        assert!(number("1.10.0") > number("1.9.9"));
    }
    #[test]
    fn compares_access() {
        let read = |json: &str| access(&serde_json::from_str(json).unwrap());
        let some = read(r#"{"permissions":["tabs","storage"],"host_permissions":["https://*.a.fr/*"]}"#);
        assert_eq!(some, [Access("access_site", "a.fr".into()), Access("access_history", String::new())]);
        let all = read(r#"{"content_scripts":[{"matches":["<all_urls>"]}]}"#);
        assert!(more_access(&all, &some) && !more_access(&some, &all) && !more_access(&some, &some));
    }
}
