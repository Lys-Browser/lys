//! Chromium, through CEF. Everything engine specific lives here.
//! Its callbacks run on its own threads and only post events. `App` handles them later, on the thread of the windows.
mod client;
mod extend;
mod render;
mod serve;
pub use serve::{dress, dress_script};

use crate::{
    app::{Event, post},
    blocker::{BLOCKER, Look},
    extensions::Extension,
    i18n::{is_rtl, t},
    store::{self, DownloadState, SavedDownload},
    webtools, window,
    x11::{self, Handle, Rect},
};
use cef::{args::Args, *};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub fn text(s: &str) -> CefString {
    CefString::from(s)
}
pub fn string(s: Option<&CefString>) -> String {
    s.map(CefString::to_string).unwrap_or_default()
}
/// What CEF gives away.
pub fn taken(s: CefStringUserfree) -> String {
    CefString::from(&s).to_string()
}

/// A value that the windows and Chromium both use, from their own threads.
#[derive(Default)]
pub struct Shared<T>(Mutex<T>);
impl<T> Shared<T> {
    pub const fn new(v: T) -> Self {
        Shared(Mutex::new(v))
    }
    fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn with_borrow<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.lock())
    }
    pub fn with_borrow_mut<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.lock())
    }
    pub fn set(&self, v: T) {
        self.replace(v);
    }
    pub fn replace(&self, v: T) -> T {
        std::mem::replace(&mut self.lock(), v)
    }
    pub fn take(&self) -> T
    where
        T: Default,
    {
        std::mem::take(&mut self.lock())
    }
    pub fn get(&self) -> T
    where
        T: Copy,
    {
        *self.lock()
    }
}

// Work for the thread of Chromium
type Job = Box<dyn FnOnce() + Send>;
wrap_task! {
    struct Run {
        job: Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            let job = self.job.lock().ok().and_then(|mut j| j.take());
            if let Some(f) = job {
                f();
            }
        }
    }
}
/// Runs on the main thread of Chromium, after what was asked before.
pub fn on_chromium(f: impl FnOnce() + Send + 'static) {
    post_task(ThreadId::UI, Some(&mut Run::new(Arc::new(Mutex::new(Some(Box::new(f)))))));
}
fn on_chromium_in(ms: i64, f: impl FnOnce() + Send + 'static) {
    post_delayed_task(ThreadId::UI, Some(&mut Run::new(Arc::new(Mutex::new(Some(Box::new(f)))))), ms);
}

// Answers for the thread of the windows
type Waiting = Box<dyn FnOnce(Option<Value>)>;
thread_local! {
    /// What to do with the answers of Chromium, on the thread of the windows.
    static ASKED: RefCell<HashMap<u64, Waiting>> = RefCell::default();
}
enum Mail {
    /// Work for the thread of the windows.
    Task(Box<dyn FnOnce() + Send>),
    Answer(u64, Option<Value>),
    /// The page of this window is there, and may not have the right size.
    Made(Handle),
    /// Nothing uses this window any more.
    Gone(Handle),
}
static MAIL: Mutex<Vec<Mail>> = Mutex::new(vec![]);
fn mail(m: Mail) {
    MAIL.lock().unwrap().push(m);
    window::wake_ui();
}
/// A question that Chromium will answer. Without any answer, it gives nothing.
struct Ticket(u64);
impl Ticket {
    fn new(done: impl FnOnce(Option<Value>) + 'static) -> Self {
        static NUMBER: AtomicU64 = AtomicU64::new(1);
        let n = NUMBER.fetch_add(1, Ordering::Relaxed);
        ASKED.with_borrow_mut(|v| v.insert(n, Box::new(done)));
        Ticket(n)
    }
    fn give(mut self, v: Option<Value>) {
        mail(Mail::Answer(std::mem::take(&mut self.0), v));
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if self.0 != 0 {
            mail(Mail::Answer(self.0, None));
        }
    }
}
/// Hands over what Chromium has sent to the thread of the windows.
pub fn deliver() {
    let all = std::mem::take(&mut *MAIL.lock().unwrap());
    for m in all {
        match m {
            Mail::Answer(n, v) => {
                let done = ASKED.with_borrow_mut(|a| a.remove(&n));
                if let Some(f) = done {
                    f(v);
                }
            }
            Mail::Task(f) => f(),
            Mail::Made(h) => window::page_made(h),
            Mail::Gone(h) => window::page_gone(h),
        }
    }
}

// Permissions
/// Permissions that a site can ask for: the name of its text, its icon and the name of the engine for it.
pub const PERMISSIONS: &[(ContentSettingTypes, &str, &str, &str)] = &[
    (ContentSettingTypes::MEDIASTREAM_CAMERA, "camera", "\u{E722}", "media_stream_camera"),
    (ContentSettingTypes::MEDIASTREAM_MIC, "microphone", "\u{E720}", "media_stream_mic"),
    (ContentSettingTypes::GEOLOCATION, "location", "\u{E81D}", "geolocation"),
    (ContentSettingTypes::NOTIFICATIONS, "notifications", "\u{EA8F}", "notifications"),
    (ContentSettingTypes::CLIPBOARD_READ_WRITE, "clipboard", "\u{E77F}", "clipboard"),
    (ContentSettingTypes::AUTOMATIC_DOWNLOADS, "many_downloads", "\u{E896}", "automatic_downloads"),
    (ContentSettingTypes::FILE_SYSTEM_WRITE_GUARD, "edit_files", "\u{E8B7}", "file_system_write_guard"),
    (ContentSettingTypes::SENSORS, "sensors", "\u{E957}", "sensors"),
    (ContentSettingTypes::MIDI_SYSEX, "midi", "\u{E8D6}", "midi_sysex"),
    (ContentSettingTypes::WINDOW_MANAGEMENT, "screens", "\u{E7F4}", "window_placement"),
    (ContentSettingTypes::LOCAL_FONTS, "fonts", "\u{E8D2}", "local_fonts"),
];
/// Index in `PERMISSIONS`.
pub type Permission = usize;

/// A choice saved in the engine for one site.
pub struct SavedPermission {
    pub origin: String,
    pub kind: Permission,
    pub allowed: bool,
}
/// A page that waits for an answer. Dropping the request refuses it, without saving the choice.
pub struct PermissionRequest {
    pub origin: String,
    pub kind: Permission,
    /// Everything that was asked at once.
    all: Vec<Permission>,
    tab: Arc<Tab>,
    callback: Option<PermissionPromptCallback>,
}
impl PermissionRequest {
    pub fn answer(mut self, allow: bool, remember: bool) {
        self.finish(Some(allow), remember);
    }
    fn finish(&mut self, allow: Option<bool>, remember: bool) {
        let Some(callback) = self.callback.take() else { return };
        let (tab, origin, all) = (self.tab.clone(), self.origin.clone(), std::mem::take(&mut self.all));
        on_chromium(move || {
            callback.cont(match allow {
                Some(true) => PermissionRequestResult::ACCEPT,
                Some(false) => PermissionRequestResult::DENY,
                None => PermissionRequestResult::DISMISS,
            });
            // Chromium keeps every answer, so the others are forgotten once the page is left.
            if !remember && allow.is_some() {
                tab.lock().borrowed.push((origin, all));
            }
        });
    }
}
impl Drop for PermissionRequest {
    fn drop(&mut self) {
        self.finish(None, false);
    }
}

/// Cookies, accounts and files that pages share.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub enum Profile {
    #[default]
    Shared,
    /// Kept in memory, and deleted by the engine with the last of its pages.
    Private,
    Named(String),
}

/// Sites that belong to a space, with its id.
pub static ROUTES: Shared<Vec<(String, u64)>> = Shared::new(vec![]);
fn route(url: &str) -> Option<u64> {
    let host = store::host(url);
    let covers = |site: &str| host == site || host.strip_suffix(site).is_some_and(|x| x.ends_with('.'));
    ROUTES.with_borrow(|v| v.iter().find(|r| covers(&r.0)).map(|r| r.1))
}
/// What a page follows from the space of its tab.
#[derive(Default, Clone)]
struct Place {
    /// Zero when its sites do not go to other spaces.
    space: u64,
    /// Where its downloads go, empty for the folder of the profile.
    folder: String,
}

/// When it is on, pages without encryption are stopped before anything is sent.
#[derive(Default)]
pub struct HttpsOnly {
    pub enabled: bool,
    /// Sites that the user opened anyway, until Lys closes.
    pub allowed: HashSet<String>,
}
pub static HTTPS_ONLY: LazyLock<Shared<HttpsOnly>> = LazyLock::new(Shared::default);
/// Server of the account, whose shared links Lys opens itself like those of `account::SERVER`. Empty without an account.
pub static SHARE_SERVER: Shared<String> = Shared::new(String::new());
/// The user picks the place of each download.
pub static ASK_DOWNLOAD: Shared<bool> = Shared::new(false);
/// When the engine was told to show its own dialog, whose file must not be asked for again.
pub static SAVING: Shared<Option<Instant>> = Shared::new(None);

/// Sites without a dark theme that the engine darkens.
#[derive(Default)]
pub struct DarkSites {
    pub enabled: bool,
    /// Hosts left as they are.
    pub except: Vec<String>,
}
pub static DARK_SITES: Shared<DarkSites> = Shared::new(DarkSites { enabled: false, except: vec![] });
fn darkens(url: &str) -> bool {
    url.starts_with("http") && DARK_SITES.with_borrow(|d| d.enabled && !d.except.iter().any(|h| h == store::host(url)))
}

/// What Lys changes in every page, for privacy.
#[derive(Default)]
pub struct Privacy {
    /// Sends the signal that asks not to sell or share data.
    pub gpc: bool,
    pub clean_links: bool,
    /// Runs before the scripts of every page.
    script: String,
    /// Grows with each change, so that pages know when they must replace the script.
    version: u32,
}
pub static PRIVACY: Shared<Privacy> =
    Shared::new(Privacy { gpc: false, clean_links: false, script: String::new(), version: 0 });
impl Privacy {
    pub fn follow(&mut self, gpc: bool, clean_links: bool, fingerprint: bool) {
        (self.gpc, self.clean_links) = (gpc, clean_links);
        let mut script = String::new();
        if gpc {
            script += "Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{configurable:true,enumerable:true,get:()=>true});\n";
        }
        if fingerprint {
            // The same for the whole session, so that a site sees one steady computer.
            let seed = session_seed();
            script += &format!("({})({seed})", webtools::script(include_str!("../../pages/fingerprint.js")));
        }
        if script != self.script || self.version == 0 {
            self.script = script;
            self.version += 1;
        }
    }
}
fn session_seed() -> u32 {
    use std::hash::{BuildHasher, RandomState};
    static SEED: OnceLock<u32> = OnceLock::new();
    *SEED.get_or_init(|| RandomState::new().hash_one(0) as u32)
}

/// A script can reach a page in two ways, so that one of them is in time. The mark on the page keeps the first.
fn once(name: &str, js: &str) -> String {
    format!(
        "(()=>{{const k=Symbol.for('lys'),d=document;\
         if(!d[k])Object.defineProperty(d,k,{{value:new Set}});\
         if(d[k].has('{name}'))return;d[k].add('{name}');\n{js}\n}})()"
    )
}

// Tools for developers. All of this runs on the thread of Chromium.
type Reply = Box<dyn FnOnce(Option<Value>)>;
thread_local! {
    static PENDING: RefCell<HashMap<(i32, i32), Reply>> = RefCell::default();
    static LAST: Cell<i32> = const { Cell::new(0) };
}
fn devtools(b: &Browser, method: &str, parameters: &Value, done: impl FnOnce(Option<Value>) + 'static) {
    let n = LAST.get() + 1;
    LAST.set(n);
    let key = (b.identifier(), n);
    PENDING.with_borrow_mut(|v| v.insert(key, Box::new(done)));
    let message = json!({ "id": n, "method": method, "params": parameters }).to_string();
    if b.host().is_none_or(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 0) {
        reply(key, None);
    }
}
fn reply(key: (i32, i32), v: Option<Value>) {
    let done = PENDING.with_borrow_mut(|p| p.remove(&key));
    if let Some(f) = done {
        f(v);
    }
}
/// The page is gone: nothing will answer any more.
fn forget_replies(browser: i32) {
    let keys: Vec<_> = PENDING.with_borrow(|p| p.keys().filter(|k| k.0 == browser).copied().collect());
    keys.into_iter().for_each(|k| reply(k, None));
}
fn evaluate(b: &Browser, js: &str, done: impl FnOnce(Option<Value>) + 'static) {
    let v = json!({ "expression": js, "awaitPromise": true, "returnByValue": true, "userGesture": true });
    devtools(b, "Runtime.evaluate", &v, move |r| done(r.filter(|r| r.get("exceptionDetails").is_none()).map(value_of)));
}
fn value_of(mut answer: Value) -> Value {
    answer["result"]["value"].take()
}

// Tabs
/// What a page is for.
#[derive(Clone, Default)]
enum Kind {
    #[default]
    Site,
    /// Written by Lys.
    Internal,
    /// The window of an extension: its address, and what runs before its scripts.
    Panel(String, String),
    /// Nobody sees it. Its messages go there.
    Worker(Arc<dyn Fn(&Arc<Tab>, Value) + Send + Sync>),
    /// A page of Chromium that Lys drives, and the folders that it gives when the page asks for one.
    Tool(Arc<Mutex<Vec<String>>>),
}
/// Where the engine keeps the number of a script, which it gives later. Empty until then.
type ScriptId = Arc<Mutex<String>>;
/// A script for all the pages of a tab.
struct Always {
    number: u64,
    js: String,
    id: ScriptId,
}
type Task1 = Box<dyn FnOnce(&Browser) + Send>;

#[derive(Default)]
struct State {
    kind: Kind,
    browser: Option<Browser>,
    /// The browser was asked for.
    opened: bool,
    closed: bool,
    /// The first page of a tool has loaded.
    ready: bool,
    waiting: Vec<Task1>,
    after_load: Vec<Task1>,
    /// Address on screen.
    address: String,
    has_content: bool,
    /// Numbers of the processes that draw it.
    processes: HashSet<u32>,
    /// What `lys://` shows in this tab, with its number.
    html: Arc<str>,
    page: u32,
    back: bool,
    forward: bool,
    muted: bool,
    /// What the page looks for, then the place of the current match and their number.
    words: String,
    found: (i32, i32),
    /// Whether the page went to one of them.
    sought: bool,
    /// Darkened by the engine.
    darkened: bool,
    place: Place,
    zoom: f64,
    /// Color behind the page, for the pictures of it, which the engine leaves see-through there.
    backdrop: Option<u32>,
    /// Choices that must go away with the page.
    borrowed: Vec<(String, Vec<Permission>)>,
    presses: Presses,
    // What the blocker and the privacy settings follow.
    url: String,
    blocked: u32,
    /// `App` was told about the last count, and has not read it yet.
    told: bool,
    /// Scripts by host, for the page and its frames.
    looks: Vec<(Arc<Look>, ScriptId)>,
    privacy: Option<(u32, ScriptId)>,
    always: Vec<Always>,
    /// The last address that was cleaned. A site that adds its trackers again gets its way.
    cleaned: Option<(String, Instant)>,
    /// Files that take the place of blocked ones, by request.
    replaced: HashMap<u64, (String, Vec<u8>)>,
    /// Numbers of the frames, by the name that Chromium gives them.
    frames: Vec<String>,
}
/// How long a press counts. The engine also gives a page 5 seconds to open a tab after one.
const PRESS: Duration = Duration::from_secs(5);
/// What the user pressed in a page.
#[derive(Default)]
struct Presses {
    /// What `click.js` adds to its messages, because a site can send messages too. Without it, none is believed.
    key: Option<String>,
    /// The link that was pressed last, or nothing if it was something else, and when.
    last: Option<(String, Instant)>,
    /// That link has opened its tab.
    opened: bool,
}
impl Presses {
    fn with_key() -> Self {
        let key = crate::crypto::random::<16>().map(|v| format!("{:032x}", u128::from_le_bytes(v)));
        Presses { key, ..Default::default() }
    }
    /// The script that tells about the presses.
    fn script(&self) -> String {
        let key = self.key.as_deref().unwrap_or_default();
        format!("({})('{key}');", webtools::script(include_str!("../../pages/click.js")))
    }
    /// Reads a message of `click.js`. Returns whether it was about a press, even when it is not believed.
    fn hears(&mut self, message: &str) -> bool {
        let Some(m) = message.strip_prefix("nav-link") else { return false };
        // After the key, 1 starts a press and 0 goes on with it. The link comes next.
        match self.key.as_ref().and_then(|k| m.strip_prefix(k.as_str())).and_then(|m| m.split_at_checked(1)) {
            Some(("1", link)) => self.press(link),
            Some(("0", link)) => self.follow(link),
            _ => {}
        }
        true
    }
    /// The link may have changed since the press started. If it has already opened its tab, it does not open another.
    fn follow(&mut self, link: &str) {
        let goes_on = self.last.as_ref().is_some_and(|p| p.1.elapsed() < PRESS);
        let opened = goes_on && self.opened;
        self.press(link);
        self.opened = opened;
    }
    fn press(&mut self, link: &str) {
        (self.last, self.opened) = (Some((link.into(), Instant::now())), false);
    }
    /// The link that was just pressed, empty when it was something else or too long ago.
    fn link(&self) -> &str {
        self.last.as_ref().filter(|p| p.1.elapsed() < PRESS).map_or("", |p| &p.0)
    }
    /// Whether this is the link that was just pressed, which then counts as opened.
    fn takes(&mut self, url: &str) -> bool {
        store::is_web(url) && self.link() == url && !std::mem::replace(&mut self.opened, true)
    }
}
/// One page, known by both threads.
pub(crate) struct Tab {
    id: u64,
    host: Handle,
    profile: Profile,
    state: Mutex<State>,
}
static DARK: AtomicBool = AtomicBool::new(false);
/// Every tab that has a page, by the number of Chromium.
static TABS: Mutex<Vec<(i32, Arc<Tab>)>> = Mutex::new(vec![]);
fn tab_of(browser: &Browser) -> Option<Arc<Tab>> {
    let id = browser.identifier();
    TABS.lock().unwrap().iter().find(|t| t.0 == id).map(|t| t.1.clone())
}
/// Comes before the number of a process that draws pages, in the name of its main thread.
pub const RENDERER: &str = "lys-";
/// Number, processes and address of every page.
pub fn processes() -> Vec<(u32, HashSet<u32>, String)> {
    let tabs: Vec<_> = TABS.lock().unwrap().iter().map(|t| (t.0 as u32, t.1.clone())).collect();
    tabs.into_iter().map(|(id, t)| (id, t.lock().processes.clone(), String::new())).collect()
}

impl Tab {
    fn new(id: u64, parent: Handle, profile: &Profile, kind: Kind) -> x11::Outcome<Arc<Self>> {
        let state = Mutex::new(State { kind, zoom: 1.0, presses: Presses::with_key(), ..Default::default() });
        Ok(Arc::new(Tab { id, host: x11::page(parent)?, profile: profile.clone(), state }))
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn is_site(&self) -> bool {
        matches!(self.lock().kind, Kind::Site)
    }
    /// Does something with the page, once it is there.
    fn run(self: &Arc<Self>, f: impl FnOnce(&Browser) + Send + 'static) {
        let t = self.clone();
        on_chromium(move || t.run_now(f));
    }
    fn run_now(&self, f: impl FnOnce(&Browser) + Send + 'static) {
        let browser = {
            let mut s = self.lock();
            if s.closed {
                return;
            }
            let Some(b) = s.browser.clone() else {
                s.waiting.push(Box::new(f));
                return;
            };
            b
        };
        f(&browser);
    }
    fn ask(self: &Arc<Self>, method: &'static str, parameters: Value, ticket: Ticket) {
        self.run(move |b| devtools(b, method, &parameters, move |v| ticket.give(v)));
    }
    fn tell(self: &Arc<Self>, method: &'static str, parameters: Value) {
        self.run(move |b| devtools(b, method, &parameters, |_| ()));
    }
    /// Opens an address, in a new page the first time.
    fn load(self: &Arc<Self>, url: &str, size: (i32, i32)) {
        let (url, t) = (url.to_string(), self.clone());
        on_chromium(move || {
            let first = {
                let mut s = t.lock();
                !s.closed && !std::mem::replace(&mut s.opened, true)
            };
            if first {
                return client::create(&t, &url, size);
            }
            t.run_now(move |b| {
                if let Some(f) = b.main_frame() {
                    f.load_url(Some(&text(&url)));
                }
            });
        });
    }
    fn close(self: &Arc<Self>) {
        x11::show(self.host, false);
        let t = self.clone();
        on_chromium(move || {
            let (browser, opened) = {
                let mut s = t.lock();
                s.closed = true;
                (s.browser.clone(), s.opened)
            };
            // What waits may hold tickets, which answer when they are dropped.
            let left = std::mem::take(&mut t.lock().waiting);
            drop(left);
            match browser.and_then(|b| b.host()) {
                Some(h) => h.close_browser(1),
                None if !opened => mail(Mail::Gone(t.host)),
                None => {}
            }
        });
    }

    // Scripts that run in each new page before those of the site, and in its frames. On the thread of Chromium.
    fn add_script(b: &Browser, name: &str, js: &str) -> ScriptId {
        let id = ScriptId::default();
        let slot = id.clone();
        // Without it, the script is forgotten when the page changes process.
        devtools(b, "Page.enable", &json!({}), |_| ());
        let v = json!({ "source": once(name, js), "runImmediately": true });
        devtools(b, "Page.addScriptToEvaluateOnNewDocument", &v, move |r| {
            *slot.lock().unwrap() = r.and_then(|r| Some(r["identifier"].as_str()?.into())).unwrap_or_default();
        });
        id
    }
    fn remove_script(b: &Browser, id: &ScriptId) {
        let id = std::mem::take(&mut *id.lock().unwrap());
        if !id.is_empty() {
            devtools(b, "Page.removeScriptToEvaluateOnNewDocument", &json!({ "identifier": id }), |_| ());
        }
    }
    /// The page is about to open this address.
    fn guard(&self, b: &Browser, url: &str) {
        {
            let mut s = self.lock();
            s.url = url.into();
            (s.blocked, s.told) = (0, false);
        }
        let look = BLOCKER.with_borrow_mut(|b| b.look(url));
        self.add_look(b, look);
        let (version, script) = PRIVACY.with_borrow(|p| (p.version, p.script.clone()));
        let old = {
            let mut s = self.lock();
            if s.privacy.as_ref().map_or(0, |m| m.0) == version {
                return;
            }
            s.privacy.take()
        };
        old.iter().for_each(|o| Self::remove_script(b, &o.1));
        let id = Self::add_script(b, &format!("p{version}"), &script);
        self.lock().privacy = Some((version, id));
    }
    /// What a frame needs. The choices of the user are about the page, not about its frames.
    fn look_of_frame(&self, url: &str) -> Option<Arc<Look>> {
        let page = self.lock().url.clone();
        BLOCKER.with_borrow_mut(|b| b.look(&page).and_then(|_| b.look(url)))
    }
    fn add_look(&self, b: &Browser, look: Option<Arc<Look>>) {
        let old = {
            let mut s = self.lock();
            let Some(l) = look.as_ref().filter(|l| !s.looks.iter().any(|x| Arc::ptr_eq(l, &x.0))) else { return };
            let _ = l;
            // The frames of the next page are often on the same sites.
            if s.looks.len() > 8 { Some(s.looks.remove(0)) } else { None }
        };
        old.iter().for_each(|o| Self::remove_script(b, &o.1));
        if let Some(l) = look {
            let id = Self::add_script(b, &l.number.to_string(), &l.script);
            self.lock().looks.push((l, id));
        }
    }
    /// The address without its trackers, when the page must go there instead. `sends` is for a form, whose content
    /// would be lost.
    fn cleaner(&self, url: &str, sends: bool) -> Option<String> {
        if !PRIVACY.with_borrow(|p| p.clean_links) {
            return None;
        }
        let clean = crate::links::without_trackers(url)?;
        let last = &mut self.lock().cleaned;
        let again = last.as_ref().is_some_and(|l| l.0 == clean && l.1.elapsed() < Duration::from_secs(20));
        if sends || again {
            return None;
        }
        *last = Some((clean.clone(), Instant::now()));
        Some(clean)
    }
    fn count(&self) {
        let mut s = self.lock();
        s.blocked += 1;
        if !std::mem::replace(&mut s.told, true) {
            drop(s);
            post(Event::Blocked(self.id));
        }
    }
}
/// Rules about the classes and ids that the script of `guard.js` found in a page or in one of its frames.
fn hide_names(url: &str, message: &str) -> Option<String> {
    let names = message.strip_prefix("nav-names").filter(|m| m.len() < 400_000)?;
    let names: Vec<String> = serde_json::from_str(names).ok()?;
    let css = BLOCKER.with_borrow_mut(|b| b.hide_names(url, &names))?;
    Some(format!("lys-hide{css}"))
}
/// Takes the scripts of the pages back after a change of the settings or of the lists. They come again with the
/// next page: during the navigation, the old ones would still have run once.
pub fn forget_scripts() {
    let tabs: Vec<_> = TABS.lock().unwrap().iter().map(|t| t.1.clone()).collect();
    for t in tabs {
        let tab = t.clone();
        t.run(move |b| {
            let (looks, privacy) = {
                let mut s = tab.lock();
                (std::mem::take(&mut s.looks), s.privacy.take())
            };
            looks.iter().map(|l| &l.1).chain(privacy.as_ref().map(|p| &p.1)).for_each(|id| Tab::remove_script(b, id));
        });
    }
}

// Languages
/// Those that Chromium has a spelling dictionary for. It downloads them when they are needed.
const DICTIONARIES: [&str; 49] = [
    "af", "bg", "ca", "cs", "cy", "da", "de", "el", "en-AU", "en-CA", "en-GB", "en-US", "es", "es-419", "es-AR",
    "es-ES", "es-MX", "es-US", "et", "fa", "fo", "fr", "he", "hi", "hr", "hu", "hy", "id", "it", "ko", "lt", "lv",
    "nb", "nl", "pl", "pt-BR", "pt-PT", "ro", "ru", "sh", "sk", "sl", "sq", "sr", "sv", "ta", "tr", "uk", "vi",
];
pub fn dictionaries() -> Vec<String> {
    DICTIONARIES.map(String::from).into()
}
fn dictionary(language: &str) -> Option<&'static str> {
    let short = |l: &str| l.split('-').next().unwrap_or_default().to_string();
    let same = DICTIONARIES.iter().find(|x| **x == language);
    same.or_else(|| DICTIONARIES.iter().find(|x| short(x) == short(language))).copied()
}
/// What Chromium proposed for the last wrong word that was clicked.
static PROPOSED: Mutex<(String, Vec<String>)> = Mutex::new((String::new(), vec![]));
pub fn corrections(word: &str, _languages: &[&str]) -> Vec<String> {
    let p = PROPOSED.lock().unwrap();
    if p.0 == word { p.1.iter().take(5).cloned().collect() } else { vec![] }
}
/// What the pages follow from the settings, in every profile.
#[derive(Default, Clone)]
struct Wishes {
    /// What `videos.js` shows, in the language of Lys.
    video_note: String,
    /// Languages that the sites are told, the best first.
    languages: String,
    spelling: Vec<&'static str>,
    /// Cookies of other sites are refused.
    own_cookies: bool,
}
static WISHES: LazyLock<Shared<Wishes>> = LazyLock::new(Shared::default);
/// Language of the menus and dialogs of the engine, which it only takes when it starts.
static SPOKEN: OnceLock<String> = OnceLock::new();

pub fn speaks(language: &str) -> bool {
    SPOKEN.get().is_some_and(|s| s == language)
}
fn usual_order(language: &str) -> Vec<String> {
    let mut v = vec![language.to_string()];
    for l in [language.split('-').next().unwrap_or_default(), "en-US", "en"] {
        if !v.iter().any(|x| x == l) {
            v.push(l.to_string());
        }
    }
    v
}
fn video_note(language: &str) -> String {
    json!({
        "title": t("video_title"), "text": t("video_text"), "close": t("close"), "rtl": is_rtl(),
        "language": language, "logo": include_str!("../../assets/lys.svg"),
    })
    .to_string()
}
/// `spelling` is the second language of the spell checker.
pub fn announce(language: &str, spelling: &str) {
    WISHES.with_borrow_mut(|w| {
        w.video_note = video_note(language);
        w.languages = usual_order(language).join(",");
        w.spelling = [language, spelling].into_iter().filter(|l| !l.is_empty()).filter_map(dictionary).collect();
        w.spelling.dedup();
    });
    on_chromium(client::apply_wishes);
}

// Start
/// Chromium starts this same program again for its other processes.
pub fn run_helper() -> Option<i32> {
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let code = execute_process(Some(args.as_main_args()), Some(&mut client::Lys::new(vec![])), std::ptr::null_mut());
    (code >= 0).then_some(code)
}
/// Returns false when Lys already runs: it was told to show itself, and this program has nothing left to do.
pub fn prepare(language: &str, spelling: &str, arguments: Vec<String>, own_cookies: bool) -> bool {
    let args = Args::new();
    let data = store::profile_dir().join("engine");
    let _ = std::fs::create_dir_all(&data);
    let _ = SPOKEN.set(language.into());
    WISHES.with_borrow_mut(|w| w.own_cookies = own_cookies);
    WISHES.with_borrow_mut(|w| {
        w.video_note = video_note(language);
        w.languages = usual_order(language).join(",");
        w.spelling = [language, spelling].into_iter().filter(|l| !l.is_empty()).filter_map(dictionary).collect();
        w.spelling.dedup();
    });
    let settings = Settings {
        root_cache_path: text(&data.to_string_lossy()),
        cache_path: text(&data.join("Default").to_string_lossy()),
        locale: text(language),
        persist_session_cookies: 1,
        // For the tests.
        remote_debugging_port: std::env::var("LYS_DEBUG_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(0),
        ..Default::default()
    };
    let mut app = client::Lys::new(arguments);
    initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) == 1
}
/// Zero when another Lys took over.
pub fn exit_code() -> i32 {
    let code = get_exit_code();
    if code == sys::cef_resultcode_t::CEF_RESULT_CODE_NORMAL_EXIT_PROCESS_NOTIFIED as i32 { 0 } else { code.max(1) }
}
pub fn run() {
    run_message_loop();
    shutdown();
}
/// Waits for the pages to close, since Chromium writes its files then.
pub fn quit() {
    fn end(tries: u32) {
        if tries > 0 && !TABS.lock().unwrap().is_empty() {
            on_chromium_in(20, move || end(tries - 1));
        } else {
            quit_message_loop();
        }
    }
    on_chromium(|| end(150));
}

/// The engine, once it runs.
#[derive(Clone)]
pub struct Chromium;
/// Chromium started before the windows, so it only has to say that it is there.
pub fn start(_language: &str, _spelling: &str, _arguments: Vec<String>) -> x11::Outcome {
    on_chromium(|| post(Event::EnvironmentReady(Some(Chromium))));
    Ok(())
}
pub fn engine_version(_env: &Chromium) -> String {
    let (a, b, c, d) =
        (sys::CHROME_VERSION_MAJOR, sys::CHROME_VERSION_MINOR, sys::CHROME_VERSION_BUILD, sys::CHROME_VERSION_PATCH);
    format!("{a}.{b}.{c}.{d}")
}

/// A page that is ready to open something.
pub struct View(Option<Arc<Tab>>);
impl Drop for View {
    fn drop(&mut self) {
        self.0.iter().for_each(Tab::close);
    }
}
pub fn create_controller(_env: &Chromium, parent: Handle, id: u64, profile: &Profile) -> x11::Outcome {
    let tab = Tab::new(id, parent, profile, Kind::Site)?;
    post(Event::ControllerReady(id, Some(View(Some(tab)))));
    Ok(())
}

/// A window that a page wants to open. Dropping it refuses it.
pub struct Popup {
    pub url: String,
    /// Address of the frame that asks for it.
    from: String,
    /// Chromium waits for the tab that takes the window. Without it, the tab only opens the address.
    answer: Option<mpsc::Sender<Arc<Tab>>>,
}

/// A loaded tab. Dropping it closes the page and frees its memory.
pub struct Page {
    tab: Arc<Tab>,
    autoplay: Cell<u64>,
}
impl Drop for Page {
    fn drop(&mut self) {
        self.tab.close();
    }
}

impl Page {
    fn with(mut view: View, kind: Kind) -> Self {
        let tab = view.0.take().expect("a view is used once");
        tab.lock().kind = kind;
        Page { tab, autoplay: Cell::new(0) }
    }
    pub fn new(view: View, _env: &Chromium, _id: u64, is_internal: bool) -> Self {
        Self::with(view, if is_internal { Kind::Internal } else { Kind::Site })
    }
    /// The window of an extension, which is not a tab. `script` runs before the scripts of its pages.
    pub fn for_extension(view: View, _id: u64, extension: &str, script: &str) -> Self {
        let home = format!("chrome-extension://{extension}/");
        let p = Self::with(view, Kind::Panel(home.clone(), script.into()));
        p.navigate(&format!("{home}lys-open.html"));
        p
    }
    /// Number of requests stopped since the page opened.
    pub fn blocked(&self) -> u32 {
        let mut s = self.tab.lock();
        s.told = false;
        s.blocked
    }
    /// Whether this page may not open this tab. Counted with what the blocker stops.
    pub fn stops_popup(&self, popup: &Popup) -> bool {
        let (page, link) = {
            let s = self.tab.lock();
            (s.url.clone(), s.presses.link().to_string())
        };
        let stops = BLOCKER.with_borrow(|b| b.stops_popup(&popup.url, &page, &popup.from, &link));
        if stops {
            self.tab.count();
        }
        stops
    }
    /// The user chose something about this link in the menu, maybe long after the press that opened it.
    pub fn press(&self, link: &str) {
        self.tab.lock().presses.press(link);
    }
    /// Follows the space of the tab.
    pub fn place(&self, space: u64, folder: &str) {
        let place = &mut self.tab.lock().place;
        place.space = space;
        if place.folder != folder {
            place.folder = folder.into();
        }
    }
    /// Address of the page on screen, if something was ever loaded.
    pub fn address(&self) -> Option<String> {
        let s = self.tab.lock();
        s.has_content.then(|| s.address.clone())
    }
    pub fn navigate(&self, url: &str) {
        self.tab.load(url, x11::size(self.tab.host));
    }
    pub fn html(&self, h: &str) {
        let number = {
            let mut s = self.tab.lock();
            s.html = serve::dress(h).into();
            s.page += 1;
            s.page
        };
        self.navigate(&serve::address(self.tab.id, number));
    }
    pub fn go(&self, back: bool) {
        self.tab.run(move |b| if back { b.go_back() } else { b.go_forward() });
    }
    pub fn stop(&self) {
        self.tab.run(|b| b.stop_load());
    }
    pub fn reload(&self) {
        self.tab.run(|b| b.reload());
    }
    pub fn can_go(&self, back: bool) -> bool {
        let s = self.tab.lock();
        if back { s.back } else { s.forward }
    }
    /// The window has moved on the screen.
    pub fn moved(&self) {
        self.tab.run(|b| {
            if let Some(h) = b.host() {
                h.notify_move_or_resize_started();
            }
        });
    }
    pub fn set_bounds(&self, r: Rect) {
        x11::place_page(self.tab.host, r);
    }
    /// Size of the text, for the pages of Lys.
    pub fn zoom(&self, v: f64) {
        self.tab.lock().zoom = v;
        self.tab.run(move |b| {
            if let Some(h) = b.host() {
                h.set_zoom_level(v.ln() / 1.2f64.ln());
            }
        });
    }
    /// The languages are a setting of Chromium, which every page follows.
    pub fn announce_languages(&self) {}
    /// Stops what would play before the user touches a page, from the next page on.
    pub fn block_autoplay(&self, on: bool) {
        match self.autoplay.get() {
            0 if on => self.autoplay.set(self.add_script(include_str!("../../pages/autoplay.js"))),
            n if n != 0 && !on => {
                self.remove_script(n);
                self.autoplay.set(0);
            }
            _ => {}
        }
    }
    /// Adds a script to the next pages, and gives the number to take it back with.
    pub fn add_script(&self, js: &str) -> u64 {
        static NUMBER: AtomicU64 = AtomicU64::new(1);
        let (number, js, tab) = (NUMBER.fetch_add(1, Ordering::Relaxed), js.to_string(), self.tab.clone());
        self.tab.run(move |b| {
            let id = Tab::add_script(b, &format!("a{number}"), &js);
            tab.lock().always.push(Always { number, js, id });
        });
        number
    }
    pub fn remove_script(&self, number: u64) {
        let tab = self.tab.clone();
        self.tab.run(move |b| {
            let found = {
                let mut s = tab.lock();
                s.always.iter().position(|a| a.number == number).map(|i| s.always.remove(i))
            };
            found.iter().for_each(|a| Tab::remove_script(b, &a.id));
        });
    }
    pub fn backdrop(&self) -> u32 {
        self.tab.lock().backdrop.unwrap_or(0xffff_ffff)
    }
    /// Takes a picture of the page, then calls `done` with a PNG file, see-through where the page has no color.
    pub fn capture(&self, done: impl FnOnce(Vec<u8>) + 'static) {
        let ticket = Ticket::new(|v| {
            if let Some(v) = webtools::picture(v) {
                done(v);
            }
        });
        self.tab.ask("Page.captureScreenshot", json!({ "format": "png" }), ticket);
    }
    /// Sends data to an internal page.
    pub fn send(&self, json: &str) {
        let m = json.to_string();
        self.tab.run(move |b| hear(b, &m, true));
    }
    /// A word for the script that Lys adds to every site.
    pub fn tell(&self, text: &str) {
        let m = text.to_string();
        self.tab.run(move |b| hear(b, &m, false));
    }
    pub fn visible(&self, v: bool) {
        x11::show(self.tab.host, v);
        self.tab.run(move |b| client::show(b, v));
    }
    /// Asks the engine to drop caches while scripts keep running.
    pub fn low_memory(&self, low: bool) {
        if low {
            // The commands of `Memory` go further, and leave a blank page behind.
            self.tab.tell("HeapProfiler.collectGarbage", json!({}));
        }
    }
    pub fn focus(&self) {
        window::keys_to_page(self.tab.host);
    }
    /// Comes into the page with the Tab key.
    pub fn enter(&self, forward: bool) {
        self.focus();
        // The next Tab starts from the first element, or from the last one.
        let js = if forward {
            "document.activeElement?.blur()"
        } else {
            "[...document.querySelectorAll('a[href],button,input,select,textarea,[tabindex]')].filter(e=>e.tabIndex>=0&&e.getClientRects().length).pop()?.focus()"
        };
        self.run_script(js);
    }
    pub fn suspend(&self, id: u64) -> Result<(), ()> {
        self.tab.run(move |b| {
            devtools(b, "Page.setWebLifecycleState", &json!({ "state": "frozen" }), move |r| {
                post(Event::Suspended(id, r.is_some()));
            });
        });
        Ok(())
    }
    pub fn mute(&self) {
        self.set_muted(true);
    }
    fn set_muted(&self, on: bool) {
        self.tab.lock().muted = on;
        self.tab.run(move |b| {
            if let Some(h) = b.host() {
                h.set_audio_muted(on as _);
            }
        });
    }
    /// Returns the new state.
    pub fn toggle_mute(&self) -> bool {
        let muted = !self.tab.lock().muted;
        self.set_muted(muted);
        muted
    }
    pub fn content_loading(&self) {
        self.tab.lock().has_content = true;
    }
    /// Sets the page color scheme, and a dark background until the first content to avoid a white flash.
    pub fn theme(&self, scheme: &str, dark: bool) {
        let dark = match scheme {
            "light" => false,
            "dark" => true,
            _ => dark,
        };
        DARK.store(dark, Ordering::Relaxed);
        if !self.tab.lock().has_content {
            x11::set_background(self.tab.host, if dark { 0xff20_2020 } else { 0xffff_ffff });
        }
        let profile = self.tab.profile.clone();
        on_chromium(move || client::set_theme(&profile, dark));
        self.tab.run(client::ask_backdrop);
    }
    /// Follows `DARK_SITES` without loading the page again.
    pub fn refresh_darkening(&self) {
        let on = self.address().is_some_and(|u| darkens(&u));
        if std::mem::replace(&mut self.tab.lock().darkened, on) != on {
            self.tab.run(move |b| client::darken(b, on));
        }
    }
    /// Changes a setting of the profile of this page.
    fn set_preference(&self, name: &'static str, v: Value) {
        let profile = self.tab.profile.clone();
        on_chromium(move || {
            if let Some(c) = client::context(&profile) {
                client::set_preference(&c, name, &v);
            }
        });
    }
    /// Lys keeps the passwords itself, because the engine would give no access to them.
    pub fn autofill(&self, forms: bool) {
        self.set_preference("autofill.profile_enabled", forms.into());
        self.set_preference("autofill.credit_card_enabled", false.into());
    }
    /// The lists of the blocker stop the trackers here.
    pub fn stop_trackers(&self, _on: bool) {}
    /// Number of the page, which tells it apart in the list of processes.
    pub fn frame(&self) -> Option<u32> {
        self.tab.lock().browser.as_ref().map(|b| b.identifier() as u32)
    }
    /// Posts `PermissionsRead` with the choices of every site.
    pub fn read_permissions(&self, id: u64) {
        let profile = self.tab.profile.clone();
        on_chromium(move || client::read_permissions(&profile, id));
    }
    /// `None` makes the site ask again. Posts `PermissionsRead` afterwards.
    pub fn set_permission(&self, id: u64, origin: &str, kind: Permission, allow: Option<bool>) {
        let (profile, origin) = (self.tab.profile.clone(), origin.to_string());
        on_chromium(move || {
            client::set_permission(&profile, &origin, kind, allow);
            client::read_permissions(&profile, id);
        });
    }
    /// Posts `CookiesCounted`.
    pub fn count_cookies(&self, id: u64, url: &str) {
        let (profile, url) = (self.tab.profile.clone(), url.to_string());
        on_chromium(move || client::count_cookies(&profile, id, &url));
    }
    /// Deletes the cookies, storage and cached files of one site. Posts `SiteCleared`.
    pub fn clear_site(&self, id: u64, url: &str) {
        let (profile, url) = (self.tab.profile.clone(), url.to_string());
        self.tab.run(move |b| {
            client::delete_cookies(&profile, &url);
            let v = json!({ "origin": store::origin(&url), "storageTypes": "all" });
            devtools(b, "Storage.clearDataForOrigin", &v, move |_| post(Event::SiteCleared(id)));
        });
    }
    pub fn run_script(&self, js: &str) {
        let js = js.to_string();
        self.tab.run(move |b| {
            let v = json!({ "expression": js, "userGesture": true });
            devtools(b, "Runtime.evaluate", &v, |_| ());
        });
    }
    /// Goes back to the last page before this address, or posts `NothingBefore`.
    pub fn leave_site(&self, id: u64, url: &str) {
        let name = |u: &str| u.split_once("://").map_or("", |x| x.1).trim_end_matches('/').to_string();
        let site = name(url);
        self.tab.run(move |b| {
            let browser = b.clone();
            devtools(b, "Page.getNavigationHistory", &json!({}), move |j| {
                let j = j.unwrap_or_default();
                let last = j["currentIndex"].as_u64().unwrap_or(0) as usize;
                // The failed attempts to open the site are in the history too.
                let is_before = |e: &&Value| {
                    let u = e["url"].as_str().unwrap_or("");
                    u.starts_with("http") && name(u) != site
                };
                let entries = j["entries"].as_array().into_iter().flatten().take(last + 1).collect::<Vec<_>>();
                let Some(entry) = entries.into_iter().rev().find(is_before) else {
                    return post(Event::NothingBefore(id));
                };
                devtools(&browser, "Page.navigateToHistoryEntry", &json!({ "entryId": entry["id"] }), |_| ());
            });
        });
    }
    /// Posts `IconsListed` with the icons that the page and its manifest offer.
    pub fn list_icons(&self, id: u64) {
        self.tab.run(move |b| {
            let browser = b.clone();
            evaluate(b, crate::sharing::LIST_ICONS, move |page| {
                devtools(&browser, "Page.getAppManifest", &json!({}), move |answer| {
                    let write = |v: Option<Value>| v.unwrap_or_default().to_string();
                    post(Event::IconsListed(id, write(page), write(answer)));
                });
            });
        });
    }
    /// Posts `PanelWindow` with the number that extensions know this page by.
    pub fn read_window(&self, panel: u64) {
        self.tab.run(move |b| {
            devtools(b, "Browser.getWindowForTarget", &json!({}), move |j| {
                post(Event::PanelWindow(panel, j.and_then(|j| j["windowId"].as_i64()).unwrap_or(0)));
            });
        });
    }
    /// Posts `ExtensionsRead`.
    pub fn list_extensions(&self, id: u64) {
        extend::list(&self.tab, id);
    }
    pub fn add_extension(&self, id: u64, folder: &Path) {
        extend::add(&self.tab, id, folder);
    }
    /// Gives this profile the extensions in `wanted`, and takes those in `gone` away.
    pub fn match_extensions(&self, wanted: Vec<Extension>, gone: Vec<String>) {
        extend::follow(&self.tab, &wanted, &gone);
    }
    /// Switches an extension on or off, or removes it.
    pub fn change_extension(&self, id: u64, extension: String, enable: Option<bool>) {
        extend::change(&self.tab, id, extension, enable);
    }
    /// Moves the page to another window.
    pub fn set_parent(&self, parent: Handle) {
        x11::set_parent(self.tab.host, parent);
    }
    pub fn download_folder(&self) -> String {
        let folder = FOLDER.with_borrow(Clone::clone);
        if folder.is_empty() { window::downloads_folder() } else { folder }
    }
    pub fn set_download_folder(&self, path: &str) {
        FOLDER.set(path.into());
    }
    /// Clears what the engine keeps since the given time, zero meaning everything. Posts `DataCleared`.
    pub fn clear_data(&self, id: u64, since: u64, history: bool, cookies: bool, cache: bool) -> Result<(), ()> {
        extend::clear(&self.tab, id, since, history, cookies, cache);
        Ok(())
    }
    pub fn adopt(&self, mut popup: Popup) {
        if let Some(a) = popup.answer.take() {
            self.tab.lock().opened = true;
            // Chromium may have given up in the meantime.
            if a.send(self.tab.clone()).is_ok() {
                return;
            }
            self.tab.lock().opened = false;
        }
        self.navigate(&popup.url);
    }
    /// Window of the page.
    pub fn host(&self) -> Handle {
        self.tab.host
    }
    /// Asks the tools for developers something. Without an answer, `done` gets nothing.
    pub fn devtools(&self, method: &'static str, parameters: Value, done: impl FnOnce(Option<Value>) + 'static) {
        self.remote().devtools(method, parameters, done);
    }
    /// The page for a question that comes after another one.
    pub fn remote(&self) -> Remote {
        Remote(self.tab.clone())
    }
    pub fn with_host(&self, f: impl FnOnce(&BrowserHost) + Send + 'static) {
        self.tab.run(move |b| {
            if let Some(h) = b.host() {
                f(&h);
            }
        });
    }
    /// What Chromium calls once from its thread, for `done` on this one.
    pub fn later(&self, done: impl FnOnce(Option<Value>) + 'static) -> Arc<dyn Fn(bool) + Send + Sync> {
        let ticket = Mutex::new(Some(Ticket::new(done)));
        Arc::new(move |ok| {
            let t = ticket.lock().unwrap().take();
            t.into_iter().for_each(|t| t.give(ok.then_some(Value::Null)));
        })
    }
    /// Notes what the page looks for.
    pub fn start_finding(&self, words: &str) {
        let mut s = self.tab.lock();
        (s.words, s.found, s.sought) = (words.into(), (0, 0), false);
    }
    pub fn words(&self) -> String {
        self.tab.lock().words.clone()
    }
    /// Place of the current match, from one, and their number.
    pub fn found(&self) -> (i32, i32) {
        let (at, n) = self.tab.lock().found;
        (at.min(n), n)
    }
}
pub struct Remote(Arc<Tab>);
impl Remote {
    pub fn devtools(&self, method: &'static str, parameters: Value, done: impl FnOnce(Option<Value>) + 'static) {
        self.0.ask(method, parameters, Ticket::new(done));
    }
}

/// Gives a message to the listeners of `chrome.webview` in the main frame.
fn hear(b: &Browser, m: &str, is_json: bool) {
    if let Some(f) = b.main_frame() {
        hear_in(&f, m, is_json);
    }
}
fn hear_in(f: &Frame, m: &str, is_json: bool) {
    let message = process_message_create(Some(&text(render::MESSAGE)));
    if let (Some(mut message), Some(v)) = (message.clone(), message.and_then(|m| m.argument_list())) {
        v.set_bool(0, is_json as _);
        v.set_string(1, Some(&text(m)));
        f.send_process_message(ProcessId::RENDERER, Some(&mut message));
    }
}

/// A page that nobody sees, which works for Lys. It says `ready` when it takes messages.
pub struct Worker {
    tab: Arc<Tab>,
    /// Messages until the page is ready.
    waiting: Arc<Mutex<Option<Vec<String>>>>,
}
impl Worker {
    pub fn new(parent: Handle, html: String, heard: impl Fn(Value) + Send + Sync + 'static) -> x11::Outcome<Self> {
        let waiting = Arc::new(Mutex::new(Some(vec![])));
        let list: Arc<Mutex<Option<Vec<String>>>> = waiting.clone();
        let listen = move |tab: &Arc<Tab>, v: Value| {
            if v == "ready" {
                let left = list.lock().unwrap().take().unwrap_or_default();
                left.into_iter().for_each(|m| tab.run_now(move |b| hear(b, &m, true)));
            } else {
                heard(v);
            }
        };
        let tab = Tab::new(0, parent, &Profile::Shared, Kind::Worker(Arc::new(listen)))?;
        tab.lock().html = html.into();
        tab.load(&serve::address(0, 1), (1, 1));
        Ok(Worker { tab, waiting })
    }
    pub fn tell(&self, m: &Value) {
        let m = m.to_string();
        if let Some(v) = &mut *self.waiting.lock().unwrap() {
            return v.push(m);
        }
        self.tab.run(move |b| hear(b, &m, true));
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.tab.close();
    }
}

// Downloads
/// Where files go, unless their space has a folder of its own.
static FOLDER: Shared<String> = Shared::new(String::new());
#[derive(Default)]
struct Progress {
    received: i64,
    total: i64,
    path: String,
    url: String,
    state: Option<DownloadState>,
    callback: Option<DownloadItemCallback>,
    /// Number that Lys gave to this download.
    watcher: Option<u64>,
    refused: bool,
    last: Option<Instant>,
}
/// A download in progress.
#[derive(Clone, Default)]
pub struct Transfer(Arc<Mutex<Progress>>);
impl Transfer {
    fn lock(&self) -> MutexGuard<'_, Progress> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn act(&self, f: impl FnOnce(&DownloadItemCallback) + Send + 'static) {
        let t = self.clone();
        on_chromium(move || {
            let callback = t.lock().callback.clone();
            if let Some(c) = callback {
                f(&c);
            }
        });
    }
}
/// By the number of Chromium.
static TRANSFERS: Mutex<Vec<(u32, Transfer)>> = Mutex::new(vec![]);

/// A download that waits for its place. Dropping it gives up the download.
pub struct AskedDownload {
    pub usual: PathBuf,
    transfer: Transfer,
    callback: Option<BeforeDownloadCallback>,
}
impl AskedDownload {
    /// Gives up the download without a path.
    pub fn answer(mut self, path: Option<&str>) -> Option<Transfer> {
        let (path, callback) = (path?.to_string(), self.callback.take()?);
        self.transfer.lock().path = path.clone();
        on_chromium(move || callback.cont(Some(&text(&path)), 0));
        Some(self.transfer.clone())
    }
}
impl Drop for AskedDownload {
    fn drop(&mut self) {
        if self.callback.take().is_some() {
            self.transfer.lock().refused = true;
            cancel_download(&self.transfer);
        }
    }
}
/// A free name in this folder for a file that the engine wanted to put elsewhere.
fn path_in(folder: &str, usual: &str) -> Option<PathBuf> {
    let (folder, usual) = (Path::new(folder), Path::new(usual));
    if folder.as_os_str().is_empty() || !folder.is_dir() {
        return None;
    }
    let path = folder.join(usual.file_name()?);
    let (stem, end) = (usual.file_stem()?.to_string_lossy(), usual.extension());
    let end = end.map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    let others = (1..1000).map(|n| folder.join(format!("{stem} ({n}){end}")));
    std::iter::once(path).chain(others).find(|p| !p.exists())
}
/// Posts `DownloadChanged` when the state changes, and a few times per second while data comes in.
pub fn watch_download(o: &Transfer, id: u64) {
    o.lock().watcher = Some(id);
}
pub fn cancel_download(o: &Transfer) {
    o.act(|c| c.cancel());
}
pub fn pause_download(o: &Transfer, pause: bool) {
    o.act(move |c| if pause { c.pause() } else { c.resume() });
}
/// Copies path, size and state from the engine.
pub fn read_download(o: &Transfer, d: &mut SavedDownload) {
    let p = o.lock();
    (d.received, d.total) = (p.received as _, p.total as _);
    d.path.clone_from(&p.path);
    if d.url.is_empty() && p.url.starts_with("http") {
        d.url.clone_from(&p.url);
    }
    d.state = p.state.unwrap_or(DownloadState::Running);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_dictionary() {
        assert_eq!(
            ["fr", "fr-CH", "en-US", "pt", "zz"].map(dictionary),
            [Some("fr"), Some("fr"), Some("en-US"), Some("pt-BR"), None]
        );
        assert_eq!(usual_order("fr"), ["fr", "en-US", "en"]);
        assert_eq!(usual_order("pt-BR"), ["pt-BR", "pt", "en-US", "en"]);
    }
    #[test]
    fn finds_a_free_name() {
        let d = std::env::temp_dir().join(format!("lys-names-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let folder = d.to_string_lossy().into_owned();
        assert_eq!(path_in(&folder, "/x/a.tar"), Some(d.join("a.tar")));
        std::fs::write(d.join("a.tar"), "x").unwrap();
        assert_eq!(path_in(&folder, "/x/a.tar"), Some(d.join("a (1).tar")));
        assert_eq!(path_in("", "/x/a.tar"), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    const LINK: &str = "https://b.example/x";
    #[test]
    fn believes_only_its_own_script_about_presses() {
        let mut presses = Presses::with_key();
        let key = presses.key.clone().unwrap();
        assert_eq!(key.len(), 32);
        assert_ne!(Some(&key), Presses::with_key().key.as_ref());
        // What a script of the site can send. None of it is a press, nor any other message.
        for forged in [LINK.into(), format!("{}{LINK}", "0".repeat(32)), format!("{}{LINK}", &key[..31]), "".into()] {
            assert!(presses.hears(&format!("nav-link{forged}")));
            assert!(presses.link().is_empty() && !presses.takes(LINK), "{forged}");
        }
        assert!(!presses.hears("nav-login"));
        presses.hears(&format!("nav-link{key}"));
        presses.hears(&format!("nav-link{key}{LINK}"));
        assert!(presses.link().is_empty());
        assert!(presses.hears(&format!("nav-link{key}1{LINK}")));
        assert_eq!(presses.link(), LINK);
        // A forged message does not replace the real press either.
        presses.hears("nav-linkhttps://ad.example/");
        assert!(!presses.takes("https://ad.example/"));
        assert!(presses.takes(LINK) && !presses.takes(LINK));
        // Without a key, nothing is believed.
        let mut none = Presses::default();
        none.hears(&format!("nav-link1{LINK}"));
        assert!(!none.takes(LINK));
    }
    #[test]
    fn opens_a_link_once_for_each_press() {
        let mut presses = Presses::with_key();
        let key = presses.key.clone().unwrap();
        let hears = |p: &mut Presses, starts: u8, link: &str| p.hears(&format!("nav-link{key}{starts}{link}"));
        hears(&mut presses, 1, LINK);
        hears(&mut presses, 0, LINK);
        assert!(presses.takes(LINK));
        // The end of the same click, even if the site has changed the link.
        hears(&mut presses, 0, LINK);
        assert!(!presses.takes(LINK));
        hears(&mut presses, 0, "https://ad.example/");
        assert!(!presses.takes("https://ad.example/"));
        // A new press on the same link.
        hears(&mut presses, 1, LINK);
        assert!(presses.takes(LINK));
        // A click that nothing announced, long after the last press.
        presses.last.as_mut().unwrap().1 -= PRESS;
        hears(&mut presses, 0, LINK);
        assert!(presses.takes(LINK));
    }
    #[test]
    fn forgets_a_press_after_a_while() {
        let mut presses = Presses::with_key();
        presses.press(LINK);
        let age = |p: &mut Presses, by| p.last.as_mut().unwrap().1 -= by;
        age(&mut presses, PRESS / 2);
        assert_eq!(presses.link(), LINK);
        age(&mut presses, PRESS / 2);
        assert!(presses.link().is_empty() && !presses.takes(LINK));
    }
}
