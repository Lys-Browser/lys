//! The files of the engine, which can only be changed while it is not running: what it reads when it starts,
//! and what it leaves behind.
use crate::{
    engine::Shared,
    store::{self, Settings},
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Services that find addresses over an encrypted connection.
const DNS: [(&str, &str); 5] = [
    ("cloudflare", "https://chrome.cloudflare-dns.com/dns-query"),
    ("quad9", "https://dns.quad9.net/dns-query"),
    ("mullvad", "https://dns.mullvad.net/dns-query"),
    ("adguard", "https://dns.adguard-dns.com/dns-query"),
    ("google", "https://dns.google/dns-query"),
];
fn dns(s: &Settings) -> Option<String> {
    let valid = s.dns_url.starts_with("https://") && s.dns_url.len() > 12 && !s.dns_url.contains([' ', '"']);
    match s.dns.as_str() {
        "custom" => valid.then(|| s.dns_url.clone()),
        name => DNS.iter().find(|d| d.0 == name).map(|d| d.1.into()),
    }
}
/// The text ends up in a command line.
fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || ".:/_-=;,@%[]?&~+".contains(c))
}
/// Options of the engine that follow the settings.
pub fn arguments(s: &Settings) -> Vec<String> {
    let mut v = vec![];
    if s.other_cookies == "all" {
        v.push("--test-third-party-cookie-phaseout".into());
    }
    match s.proxy_mode.as_str() {
        "none" => v.push("--no-proxy-server".into()),
        "manual" if is_plain(&s.proxy) => v.push(format!("--proxy-server={}", s.proxy)),
        "script" if is_plain(&s.proxy_script) => v.push(format!("--proxy-pac-url={}", s.proxy_script)),
        _ => {}
    }
    v
}
static RUNNING: Shared<String> = Shared::new(String::new());
fn state(s: &Settings) -> String {
    format!("{} {}", arguments(s).join(" "), dns(s).unwrap_or_default())
}
/// The engine still works with other settings than these.
pub fn needs_restart(s: &Settings) -> bool {
    RUNNING.with_borrow(|r| *r != state(s))
}

fn engine_dir() -> PathBuf {
    store::profile_dir().join("engine")
}
/// The program that uses the engine of this profile. A link in its folder names it.
fn user_of(profile: &Path) -> Option<u32> {
    let id =
        fs::read_link(profile.join("engine/SingletonLock")).ok()?.to_string_lossy().rsplit_once('-')?.1.parse().ok()?;
    Path::new(&format!("/proc/{id}")).exists().then_some(id)
}
pub fn is_used(profile: &Path) -> bool {
    user_of(profile).is_some()
}
/// The engine takes a moment to exit after Lys. Until then, a new one would join it and keep its options.
pub fn wait_for_exit(longest: u64) -> bool {
    let start = Instant::now();
    let is_used = || user_of(store::profile_dir()).is_some_and(|id| id != std::process::id());
    while is_used() {
        if start.elapsed() > Duration::from_secs(longest) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}
/// The folders of the engine, one of them for each of its profiles.
fn folders(d: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(d.join("engine")).into_iter().flatten().flatten().map(|f| f.path())
}
/// After a crash, the engine would open its own windows again. Lys brings the tabs back itself.
fn forget_windows(d: &Path) {
    // `Preferences` comes later than the windows, so it does not tell the profiles here.
    for p in folders(d) {
        let _ = fs::remove_dir_all(p.join("Sessions"));
    }
}
/// Runs before the engine starts.
pub fn prepare(s: &Settings) {
    if !is_used(store::profile_dir()) {
        forget_windows(store::profile_dir());
    }
    let (last, now) = (engine_dir().join("options.txt"), state(s));
    if fs::read_to_string(&last).unwrap_or(" ".into()) != now {
        wait_for_exit(10);
        let file = engine_dir().join("Local State");
        let _ = file.parent().map(fs::create_dir_all);
        let old = fs::read(&file).ok().and_then(|v| serde_json::from_slice::<serde_json::Value>(&v).ok());
        let mut all = old.filter(|o| o.is_object()).unwrap_or_else(|| serde_json::json!({}));
        all["dns_over_https"] = match dns(s) {
            Some(url) => serde_json::json!({ "mode": "secure", "templates": url }),
            None => serde_json::json!({}),
        };
        store::write_file(&file, all.to_string().as_bytes());
        store::write_file(&last, now.as_bytes());
    }
    RUNNING.set(now);
}

const MARK: &str = "clear";
/// Notes what must go away once Lys has closed, so that a crash does not keep it.
pub fn mark(kinds: &[String]) {
    let f = store::profile_dir().join(MARK);
    if kinds.is_empty() {
        let _ = fs::remove_file(f);
    } else {
        let _ = fs::write(f, kinds.join(" "));
    }
}
/// Deletes what was noted. The mark stays if the engine would not let go, for the next start.
pub fn clear_marked() {
    let f = store::profile_dir().join(MARK);
    let Ok(kinds) = fs::read_to_string(&f) else { return };
    let kinds: Vec<&str> = kinds.split_whitespace().collect();
    if wait_for_exit(15) && clear(store::profile_dir(), &kinds) {
        let _ = fs::remove_file(f);
    }
}

/// What the engine keeps in each profile, by kind.
const FILES: [(&str, &[&str]); 3] = [
    (
        "history",
        &[
            "History",
            "Visited Links",
            "Top Sites",
            "Favicons",
            "Network Action Predictor",
            "Shortcuts",
            "Sessions",
            "Media History",
            "DIPS",
        ],
    ),
    (
        "cookies",
        &[
            "Cookies",
            "Network/Cookies",
            "Trust Tokens",
            "Reporting and NEL",
            "Local Storage",
            "Session Storage",
            "Service Worker",
            "File System",
            "databases",
            "WebStorage",
            "blob_storage",
            "SharedStorage",
        ],
    ),
    (
        "cache",
        &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "Service Worker/CacheStorage"],
    ),
];
fn clear(d: &Path, kinds: &[&str]) -> bool {
    let has = |k| kinds.contains(&k);
    let mut ok = true;
    let mut remove = |f: &Path| {
        let gone = if f.is_dir() { fs::remove_dir_all(f) } else { fs::remove_file(f) };
        ok &= gone.is_ok() || !f.exists();
    };
    for kind in ["history", "downloads"].into_iter().filter(|k| has(k)) {
        remove(&d.join(format!("{kind}.json")));
    }
    for p in folders(d).filter(|p| p.join("Preferences").exists()) {
        for name in FILES.iter().filter(|l| has(l.0)).flat_map(|l| l.1) {
            remove(&p.join(name));
            remove(&p.join(format!("{name}-journal")));
        }
        if has("cookies") {
            // Extensions keep their data there too.
            for f in fs::read_dir(p.join("IndexedDB")).into_iter().flatten().flatten() {
                if !f.file_name().to_string_lossy().starts_with("chrome-extension_") {
                    remove(&f.path());
                }
            }
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_safe_options() {
        let s =
            |mode: &str, proxy: &str| Settings { proxy_mode: mode.into(), proxy: proxy.into(), ..Default::default() };
        assert!(arguments(&Settings::default()).is_empty());
        assert_eq!(arguments(&s("manual", "socks5://127.0.0.1:9050")), ["--proxy-server=socks5://127.0.0.1:9050"]);
        assert!(arguments(&s("manual", "a:1 --no-sandbox")).is_empty());
        let d = |name: &str, url: &str| {
            dns(&Settings { dns: name.into(), dns_url: url.into(), ..Default::default() }).is_some()
        };
        assert!(d("quad9", "") && d("custom", "https://a.fr/dns"));
        assert!(!d("custom", "http://a.fr/dns") && !d("", "https://a.fr/dns"));
    }
    #[test]
    fn clears_only_what_was_chosen() {
        let d = std::env::temp_dir().join(format!("lys-clear-{}", std::process::id()));
        let p = d.join("engine/Default");
        let files = [
            "Preferences",
            "Network/Cookies",
            "History",
            "Cache/data",
            "Sessions/Session_1",
            "IndexedDB/https_a.fr_0/x",
            "IndexedDB/chrome-extension_a_0/x",
        ];
        for f in files.map(|f| p.join(f)) {
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, "x").unwrap();
        }
        fs::write(d.join("history.json"), "[]").unwrap();
        assert!(clear(&d, &["cookies"]));
        assert_eq!(files.map(|f| p.join(f).exists()), [true, false, true, true, true, false, true]);
        let early = d.join("engine/Early/Sessions");
        fs::create_dir_all(&early).unwrap();
        forget_windows(&d);
        assert!(!early.exists());
        assert_eq!(files.map(|f| p.join(f).exists()), [true, false, true, true, false, false, true]);
        assert!(clear(&d, &["history", "cache"]));
        assert!(!p.join("History").exists() && !p.join("Cache").exists() && !d.join("history.json").exists());
        fs::remove_dir_all(d).unwrap();
    }
}
