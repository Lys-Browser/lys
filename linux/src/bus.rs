//! What Lys asks the desktop over D-Bus. Everything here waits for the answer, so it runs on threads of its own.
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use zbus::{
    blocking::{Connection, MessageIterator, Proxy},
    message::Type,
    zvariant::{OwnedValue, Value},
};

pub type Options<'a> = HashMap<&'a str, Value<'a>>;
pub type Outcome<T = ()> = Result<T, zbus::Error>;

pub fn session() -> Option<&'static Connection> {
    static BUS: OnceLock<Option<Connection>> = OnceLock::new();
    BUS.get_or_init(|| Connection::session().ok()).as_ref()
}
/// Messages of a kind that come from now on.
pub fn listen(interface: &'static str, path: Option<&str>) -> Option<MessageIterator> {
    let rule = zbus::MatchRule::builder().msg_type(Type::Signal).interface(interface).ok()?;
    let rule = match path {
        Some(p) => rule.path(p.to_string()).ok()?,
        None => rule,
    };
    MessageIterator::for_match_rule(rule.build(), session()?, Some(64)).ok()
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
pub fn setting(space: &str, name: &str) -> Option<OwnedValue> {
    let p = Proxy::new(session()?, PORTAL, PORTAL_PATH, "org.freedesktop.portal.Settings").ok()?;
    let v: OwnedValue = p.call("Read", &(space, name)).ok()?;
    // The value comes in two wrappings.
    match &*v {
        Value::Value(inside) => inside.try_to_owned().ok(),
        _ => Some(v),
    }
}

/// Whether a screen reader runs. A desktop that does not answer in time has none.
pub fn has_reader() -> bool {
    let (tell, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let ask = || Proxy::new(session()?, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status").ok();
        let _ = tell.send(ask().and_then(|p| p.get_property::<bool>("ScreenReaderEnabled").ok()));
    });
    answer.recv_timeout(Duration::from_millis(400)).ok().flatten().unwrap_or(false)
}

pub enum Ask<'a> {
    Folder,
    /// Name of the files, then their patterns.
    File(&'a str, &'a [&'a str]),
    /// Usual name and folder.
    Save(&'a str, &'a str),
}
/// Shows the dialog of the desktop over a window. Fails when the desktop has none, and gives nothing when the user
/// leaves it.
pub fn choose(owner: u32, title: &str, ask: &Ask) -> Outcome<Option<String>> {
    let bus = session().ok_or(zbus::Error::InterfaceNotFound)?;
    let p = Proxy::new(bus, PORTAL, PORTAL_PATH, "org.freedesktop.portal.FileChooser")?;
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let token = format!("lys{}_{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
    let mut o: Options = HashMap::from([("handle_token", token.as_str().into())]);
    let method = match ask {
        Ask::Folder => {
            o.insert("directory", true.into());
            "OpenFile"
        }
        Ask::File(name, patterns) => {
            let list: Vec<(u32, String)> = patterns.iter().map(|p| (0, p.to_string())).collect();
            o.insert("filters", Value::from(vec![(name.to_string(), list)]));
            "OpenFile"
        }
        Ask::Save(name, folder) => {
            o.insert("current_name", (*name).into());
            o.insert("current_folder", Value::from([folder.as_bytes(), &[0]].concat()));
            "SaveFile"
        }
    };
    // The answer could come before we listen to it, so its path is made out first.
    let own = bus.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let path = format!("/org/freedesktop/portal/desktop/request/{own}/{token}");
    let answers = listen("org.freedesktop.portal.Request", Some(&path)).ok_or(zbus::Error::InterfaceNotFound)?;
    let _: zbus::zvariant::OwnedObjectPath = p.call(method, &(format!("x11:{owner:x}"), title, o))?;
    for m in answers.flatten() {
        let body = m.body();
        let (code, results): (u32, HashMap<String, OwnedValue>) = body.deserialize()?;
        let list = results.get("uris").and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok());
        let first = list.filter(|_| code == 0).and_then(|v| v.into_iter().next());
        return Ok(first
            .and_then(|u| url::Url::parse(&u).ok()?.to_file_path().ok())
            .map(|p| p.to_string_lossy().into()));
    }
    Ok(None)
}

/// Opens the folder of a file, with the file selected.
pub fn show_file(uri: &str) -> bool {
    const NAME: &str = "org.freedesktop.FileManager1";
    session().is_some_and(|bus| {
        bus.call_method(Some(NAME), "/org/freedesktop/FileManager1", Some(NAME), "ShowItems", &(vec![uri], "")).is_ok()
    })
}

/// Asks the user for their password, or their finger. `None` when the desktop cannot ask.
pub fn verify() -> Option<bool> {
    const NAME: &str = "org.freedesktop.PolicyKit1";
    let bus = Connection::system().ok()?;
    let p = Proxy::new(&bus, NAME, "/org/freedesktop/PolicyKit1/Authority", format!("{NAME}.Authority")).ok()?;
    let me = std::process::id();
    let start: u64 = {
        let stat = std::fs::read_to_string(format!("/proc/{me}/stat")).ok()?;
        // The name of the program can hold spaces, and ends with the last parenthesis.
        stat.rsplit_once(") ")?.1.split(' ').nth(19)?.parse().ok()?
    };
    // The first one comes with the package of Lys, and asks for the password of the user. The other one is on
    // every system, and asks for the one of the administrator.
    for action in ["io.github.lys_browser.verify", "org.freedesktop.policykit.exec"] {
        let who: Options = HashMap::from([("pid", me.into()), ("start-time", start.into())]);
        let details: HashMap<&str, &str> = HashMap::new();
        let r: Outcome<(bool, bool, HashMap<String, String>)> =
            p.call("CheckAuthorization", &(("unix-process", who), action, details, 1u32, ""));
        match r {
            // Nothing on the desktop could show the question.
            Ok((false, true, _)) => return None,
            Ok((yes, _, _)) => return Some(yes),
            Err(_) => continue,
        }
    }
    None
}
