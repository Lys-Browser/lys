//! New versions of an installed Lys. Once a day, a signed note on GitHub gives the last version and the hash of its
//! installer. The installer waits in a temporary folder until Lys closes, or until the user restarts it.
use crate::{crypto, extensions::number, store};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Foundation::Uri,
    Storage::Streams::DataReader,
    Web::Http::{
        Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior, HttpCookieUsageBehavior},
        HttpClient,
    },
    core::HSTRING,
};

const RELEASES: &str = "https://github.com/Lys-Browser/lys/releases/latest/download";
/// Only the publisher of Lys has the private half.
const KEY: &[u8] = include_bytes!("../assets/update-key.der");
const SETUP: &str = "Lys-setup.exe";
const NOTE: &str = "update.json";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Without an answer, the next try waits this long.
const RETRY: Duration = Duration::from_secs(3600);

static BUSY: AtomicBool = AtomicBool::new(false);
static TRIED: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Debug, PartialEq)]
pub enum Found {
    Latest,
    /// This version is downloaded and checked.
    Ready(String),
}

fn releases() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("LYS_TEST_UPDATES") {
        return url;
    }
    RELEASES.into()
}
fn key() -> Vec<u8> {
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os("LYS_TEST_UPDATE_KEY") {
        return fs::read(file).unwrap_or_default();
    }
    KEY.to_vec()
}
fn folder() -> PathBuf {
    std::env::temp_dir().join("Lys-update")
}

/// Only a copy that the installer put in place can be replaced by the next one.
pub fn installed() -> bool {
    std::env::current_exe().ok().and_then(|me| Some(me.parent()?.join("uninstall.exe"))).is_some_and(|f| f.is_file())
}

struct Note {
    version: String,
    sha256: Vec<u8>,
}
/// Returns the note only if the publisher signed it. The version is signed too, so that an old installer cannot pass
/// for a new one.
fn read_note(text: &str) -> Option<Note> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let (version, hash) = (v["version"].as_str()?, v["sha256"].as_str()?);
    let signature = BASE64_STANDARD.decode(v["signature"].as_str()?).ok()?;
    let signed = format!("Lys {version} {hash}");
    if !crypto::is_signed(&key(), &crypto::sha256(&[signed.as_bytes()]), &signature) {
        return None;
    }
    let sha256: Option<Vec<u8>> =
        (0..hash.len()).step_by(2).map(|i| u8::from_str_radix(hash.get(i..i + 2)?, 16).ok()).collect();
    Some(Note { version: version.into(), sha256: sha256.filter(|h| h.len() == 32)? })
}
fn is_newer(version: &str) -> bool {
    number(version) > number(VERSION)
}

/// Version of the installer that waits, checked again, as the folder can be written by anything on this computer.
pub fn waiting() -> Option<String> {
    let note = read_note(&fs::read_to_string(folder().join(NOTE)).ok()?)?;
    let setup = fs::read(folder().join(SETUP)).ok()?;
    (is_newer(&note.version) && crypto::sha256(&[&setup]) == note.sha256).then_some(note.version)
}

/// Whether the daily check is due. After a failure, it waits an hour.
pub fn is_due() -> bool {
    let mark = fs::metadata(folder().join("checked")).and_then(|m| m.modified()).ok();
    let checked = mark.and_then(|t| t.elapsed().ok()).is_some_and(|a| a < Duration::from_secs(86400));
    let tried = TRIED.lock().ok().and_then(|t| *t).is_some_and(|t| t.elapsed() < RETRY);
    !checked && !tried && !BUSY.load(Ordering::Relaxed)
}
/// Asks GitHub, then downloads the installer of a newer version. `Err` when something did not answer as it should.
/// Only one check runs at a time: the others get `Err`.
pub fn check() -> Result<Found, ()> {
    if BUSY.swap(true, Ordering::Relaxed) {
        return Err(());
    }
    if let Ok(mut t) = TRIED.lock() {
        *t = Some(Instant::now());
    }
    let found = look();
    BUSY.store(false, Ordering::Relaxed);
    if found.is_ok() {
        let _ = fs::create_dir_all(folder()).and_then(|_| fs::write(folder().join("checked"), b""));
    }
    found
}
fn look() -> Result<Found, ()> {
    let text = get(&format!("{}/{NOTE}", releases()))?;
    let text = String::from_utf8(text).map_err(|_| ())?;
    let note = read_note(&text).ok_or(())?;
    if !is_newer(&note.version) {
        // Installed since, or never newer: the installer that waits has no use.
        let _ = fs::remove_file(folder().join(SETUP));
        let _ = fs::remove_file(folder().join(NOTE));
        return Ok(Found::Latest);
    }
    if waiting().as_deref() == Some(note.version.as_str()) {
        return Ok(Found::Ready(note.version));
    }
    let setup = get(&format!("{}/{SETUP}", releases()))?;
    if crypto::sha256(&[&setup]) != note.sha256 {
        return Err(());
    }
    let (dir, part) = (folder(), folder().join(format!("{SETUP}.part")));
    let written = fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&part, &setup))
        .and_then(|_| fs::rename(&part, dir.join(SETUP)))
        .and_then(|_| fs::write(dir.join(NOTE), text));
    written.map(|_| Found::Ready(note.version)).map_err(|_| ())
}
/// Downloads a file, without cookies. GitHub sends its files from another address.
pub fn get(url: &str) -> Result<Vec<u8>, ()> {
    let sent = || -> windows::core::Result<(i32, Vec<u8>)> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        filter.SetCookieUsageBehavior(HttpCookieUsageBehavior::NoCookies)?;
        filter.CacheControl()?.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        filter.CacheControl()?.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        let r = client.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?.join()?;
        let buffer = r.Content()?.ReadAsBufferAsync()?.join()?;
        let mut bytes = vec![0; buffer.Length()? as usize];
        DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
        Ok((r.StatusCode()?.0, bytes))
    };
    match sent() {
        Ok((200, bytes)) => Ok(bytes),
        _ => Err(()),
    }
}

/// Starts the installer that waits, after this process. Quiet, it installs without a window and does not open Lys:
/// that is for when the user closes Lys. Otherwise Lys opens again on this profile.
pub fn install(quiet: bool) -> bool {
    if waiting().is_none() {
        return false;
    }
    let mut setup = std::process::Command::new(folder().join(SETUP));
    setup.args(["--update", "--after", &std::process::id().to_string()]);
    if quiet {
        setup.arg("--quiet");
    } else {
        setup.arg("--").arg("--profile").arg(store::profile_dir());
    }
    setup.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_signed_notes() {
        // Signed with the key of the tests in `assets/tests`, with `openssl dgst -sha256 -sign`.
        let key = fs::read("assets/tests/update-key.der").unwrap();
        let signed = fs::read_to_string("assets/tests/update.json").unwrap();
        unsafe { std::env::set_var("LYS_TEST_UPDATE_KEY", "assets/tests/update-key.der") };
        assert!(!key.is_empty());
        let note = read_note(&signed).unwrap();
        assert_eq!((note.version.as_str(), note.sha256.len()), ("9.0.0", 32));
        // Another version, or another installer, with the same signature.
        assert!(read_note(&signed.replace("9.0.0", "9.0.1")).is_none());
        assert!(read_note(&signed.replacen("a", "b", 1)).is_none());
        unsafe { std::env::remove_var("LYS_TEST_UPDATE_KEY") };
        // The key of the publisher did not sign the one of the tests.
        assert!(read_note(&signed).is_none());
        assert!(is_newer("0.10.0") && !is_newer(VERSION) && !is_newer("0.1.9"));
    }
}
