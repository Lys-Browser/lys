//! The place of Lys in the desktop: its entry in the list of apps, the default browser, and the settings that Lys
//! follows.
use crate::{
    bus,
    i18n::t,
    place::{self, Entry, ID},
    store::{self, Favorite},
    window,
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, mpsc},
    time::Duration,
};

/// What the user chose for every app.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub dark: bool,
    pub contrast: bool,
    pub animated: bool,
    pub text: f32,
}
static LOOK: Mutex<Look> = Mutex::new(Look { dark: false, contrast: false, animated: true, text: 1.0 });
pub fn look() -> Look {
    *LOOK.lock().unwrap()
}
fn read_look() -> Look {
    let number = |space, name| bus::setting(space, name).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
    const COMMON: &str = "org.freedesktop.appearance";
    const GNOME: &str = "org.gnome.desktop.interface";
    let animated = bus::setting(GNOME, "enable-animations").and_then(|v| bool::try_from(v).ok()).unwrap_or(true);
    let text = bus::setting(GNOME, "text-scaling-factor").and_then(|v| f64::try_from(v).ok()).unwrap_or(1.0);
    Look {
        dark: number(COMMON, "color-scheme") == 1,
        contrast: number(COMMON, "contrast") == 1 || std::env::var_os("LYS_TEST_CONTRAST").is_some(),
        animated: animated && number(COMMON, "reduced-motion") != 1,
        text: text as f32,
    }
}
/// Reads the settings of the desktop, then calls `changed` each time the user changes one.
pub fn follow(changed: impl Fn() + Send + 'static) {
    let (ready, first) = mpsc::channel();
    std::thread::spawn(move || {
        *LOOK.lock().unwrap() = read_look();
        let _ = ready.send(());
        for _ in bus::listen("org.freedesktop.portal.Settings", None).into_iter().flatten() {
            let now = read_look();
            if std::mem::replace(&mut *LOOK.lock().unwrap(), now) != now {
                changed();
            }
        }
    });
    // The window opens in the right colors, unless the desktop is slow.
    let _ = first.recv_timeout(Duration::from_millis(400));
}

fn entry() -> PathBuf {
    place::programs().join(format!("{ID}.desktop"))
}
/// The entry that the package of Lys installed.
fn is_installed() -> bool {
    let folders = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    folders.split(':').any(|d| Path::new(d).join(format!("applications/{ID}.desktop")).is_file())
}
fn write_entry(more: Vec<(String, Vec<String>)>) {
    let icon = store::profile_dir().join("lys.png");
    if !icon.is_file() {
        let _ = std::fs::write(&icon, include_bytes!("../../assets/lys.png"));
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let e = Entry { name: "Lys", arguments: &[], icon: &icon, class: ID, more, is_browser: true };
    let _ = place::write_entry(&entry(), &exe, &e);
}
/// Adds Lys to the list of apps, unless its package did.
pub fn claim_name(first_run: bool) {
    if first_run && !is_installed() && !entry().is_file() {
        write_entry(vec![]);
    }
}
thread_local!(static SHOWN: RefCell<Option<Vec<String>>> = const { RefCell::new(None) });
/// Menu of the icon of Lys: new window, private window and frequent sites. Does nothing while it stays the same.
pub fn update_menu(sites: &[Favorite]) {
    let names = [t("new_window"), t("new_private_window")];
    let key: Vec<_> = sites.iter().map(|f| f.url.clone()).chain(names.clone()).collect();
    if SHOWN.with_borrow(|s| s.as_ref() == Some(&key)) || !entry().is_file() {
        return;
    }
    SHOWN.set(Some(key));
    // The menu must open the profile in use, when it is not the usual one.
    let custom = std::env::args().any(|a| a == "--profile");
    let profile = store::profile_dir().to_string_lossy().into_owned();
    let start = |more: &[&str]| -> Vec<String> {
        let first = custom.then(|| ["--profile".to_string(), profile.clone()]).into_iter().flatten();
        first.chain(more.iter().map(|s| s.to_string())).collect()
    };
    let [window, private] = names;
    let mut v = vec![(window, start(&["--new-window"])), (private, start(&["--private-window"]))];
    v.extend(sites.iter().take(6).map(|f| (f.title.clone(), start(&["--", &f.url]))));
    write_entry(v);
}

fn ask(program: &str, arguments: &[&str]) -> Option<String> {
    let o = Command::new(program).args(arguments).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}
/// Whether the desktop opens web links with Lys.
pub fn is_default_browser() -> bool {
    if let Some(file) = std::env::var_os("LYS_TEST_DEFAULT") {
        return Path::new(&file).exists();
    }
    ask("xdg-settings", &["get", "default-web-browser"]).is_some_and(|name| name == format!("{ID}.desktop"))
}
/// Here programs can do it themselves.
pub fn choose_default_browser() {
    if window::is_test("default-browser", "") {
        return;
    }
    if !is_installed() && !entry().is_file() {
        write_entry(vec![]);
    }
    std::thread::spawn(|| {
        let name = format!("{ID}.desktop");
        let _ = ask("update-desktop-database", &[&place::programs().to_string_lossy()]);
        if ask("xdg-settings", &["set", "default-web-browser", &name]).is_none() {
            for kind in ["x-scheme-handler/http", "x-scheme-handler/https", "text/html"] {
                let _ = ask("xdg-mime", &["default", &name, kind]);
            }
        }
        window::default_changed();
    });
}
/// Opens a file, a folder or an address with the app that the user chose for it.
pub fn open(what: &str) -> bool {
    let program = Command::new("xdg-open").arg(what).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
    program.is_ok_and(|mut p| {
        std::thread::spawn(move || p.wait());
        true
    })
}
/// The desktop gives the path of a file, where Lys needs an address.
pub fn address_of(argument: &str) -> String {
    let path = Path::new(argument);
    if argument.contains("://") || !path.is_file() {
        return argument.into();
    }
    let path = std::path::absolute(path).ok();
    path.and_then(|p| url::Url::from_file_path(p).ok()).map_or_else(|| argument.into(), String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_files_by_their_address() {
        let file = std::env::temp_dir().join(format!("lys {} é.html", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let url = address_of(&file.to_string_lossy());
        assert!(url.starts_with("file:///") && url.ends_with("%20%C3%A9.html"), "{url}");
        assert_eq!(store::parse_address(&url), Some(url.clone()));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(address_of("https://example.com/a b"), "https://example.com/a b");
        assert_eq!(address_of("example.com"), "example.com");
    }
}
