//! Notifications of Lys itself. Those of the sites are shown by Chromium.
use crate::{
    bus::{self, Options},
    i18n::t,
    store, window,
};
use std::{
    collections::HashMap,
    sync::{Mutex, Once},
};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

enum Kind {
    Download(String),
    /// A tab that another computer has sent.
    Tab(u64),
}
/// Those on screen, by the number that the desktop gave them.
static SHOWN: Mutex<Option<HashMap<u32, Kind>>> = Mutex::new(None);

/// Waits for the clicks.
fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Some(signals) = bus::listen(NAME, Some(PATH)) else { return };
        std::thread::spawn(move || {
            for m in signals.flatten() {
                let (header, body) = (m.header(), m.body());
                let kind = |id: u32| SHOWN.lock().unwrap().as_mut().and_then(|v| v.remove(&id));
                if header.member().is_some_and(|m| m == "ActionInvoked") {
                    let Ok((id, action)) = body.deserialize::<(u32, String)>() else { continue };
                    match kind(id) {
                        Some(Kind::Download(path)) => window::download_clicked(path, action == "open"),
                        Some(Kind::Tab(tab)) => window::sent_clicked(tab),
                        None => {}
                    }
                } else if let Ok((id, _)) = body.deserialize::<(u32, u32)>() {
                    kind(id);
                }
            }
        });
    });
}
fn show(title: String, text: String, actions: Vec<(&'static str, String)>, private: bool, kind: Kind) {
    let picture = store::profile_dir().join("lys.png");
    if !picture.is_file() {
        let _ = std::fs::write(&picture, include_bytes!("../../assets/lys.png"));
    }
    std::thread::spawn(move || {
        listen();
        let Some(bus) = bus::session() else { return };
        // Some desktops read the text as a page.
        let text: String = text.chars().filter(|c| *c >= ' ').take(500).collect();
        let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let actions: Vec<&str> = actions.iter().flat_map(|a| [a.0, a.1.as_str()]).collect();
        let mut hints: Options =
            HashMap::from([("desktop-entry", crate::place::ID.into()), ("suppress-sound", true.into())]);
        if private {
            // Nothing of a private window may stay in a list.
            hints.insert("transient", true.into());
        }
        let icon = picture.to_string_lossy();
        let body = ("Lys", 0u32, &*icon, title.as_str(), text.as_str(), actions, hints, -1i32);
        let r = bus.call_method(Some(NAME), PATH, Some(NAME), "Notify", &body);
        if let Some(id) = r.ok().and_then(|r| r.body().deserialize::<u32>().ok()) {
            SHOWN.lock().unwrap().get_or_insert_default().insert(id, kind);
        }
    });
}

/// Says that a file is ready, with buttons to open it and to see its folder.
pub fn download_ended(path: &str, name: &str, private: bool) {
    if window::is_test("notification", path) {
        return;
    }
    let actions = vec![("default", String::new()), ("open", t("open")), ("show", t("show_in_folder"))];
    show(t("download_ended"), name.into(), actions, private, Kind::Download(path.into()));
}
/// Says that another computer has sent a tab. A click shows it.
pub fn tab_received(title: &str, tab: u64) {
    if window::is_test("sent", title) {
        return;
    }
    show(t("tab_received"), title.into(), vec![("default", String::new())], false, Kind::Tab(tab));
}
/// Called when Lys closes: nobody could answer a click any more.
pub fn clear() {
    let left: Vec<u32> = SHOWN.lock().unwrap().take().into_iter().flat_map(HashMap::into_keys).collect();
    if let Some(bus) = bus::session().filter(|_| !left.is_empty()) {
        for id in left {
            let _ = bus.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &id);
        }
    }
}
