//! The windows of Lys and their events. Everything that `App` asks of the desktop goes through here.
use crate::{
    accessibility, account,
    app::{
        self, Action, App, BAR_HEAD, Data, Event, Kind, LinkPlace, MenuEntry, Tab, Target, UpdateStep, Windows, Zone,
        post, post_to,
    },
    backup,
    blocker::{self, BLOCKER},
    bus::{self, Ask},
    census,
    colors::Color,
    desktop,
    draw::{self, Canvas, Painter, R, contains},
    engine, engine_files,
    extensions::{self, Pending},
    feeds::{self, Feed},
    field::Field,
    i18n,
    import::{self, Choice, Imported, Source},
    keys::{self, *},
    links,
    menu::{self, Item},
    notifications, pdf, place, sharing, shortcuts,
    store::{self, SavedWindow, SearchEngine, Session},
    sync, translate,
    updates::{self, Installed},
    x11::{self, Handle, Keyboard, Outcome, Rect},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    rc::Rc,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use x11rb::protocol::{Event as XEvent, xproto::*};

pub const APP_NAME: &str = "Lys";
/// Timers of a main window.
pub const PREVIEW_TIMER: usize = 2;
pub const RECENT_TIMER: usize = 3;
/// Looks at the mouse while a hidden bar is on screen.
pub const PEEK_TIMER: usize = 4;
/// Looks for the mouse at the edges while a bar hides.
pub const EDGE_TIMER: usize = 5;
/// The caret of the text field appears and goes.
const CARET_TIMER: usize = 6;
const BLINK: u32 = 530;
/// The timer that belongs to no window.
const HUB: (Handle, usize) = (Handle(0), 1);
const NOBODY: Handle = Handle(0);
/// Time between two pictures of a moving interface.
const FRAME: Duration = Duration::from_millis(8);

/// What a window does once no `App` is borrowed.
#[derive(Clone, Copy)]
enum Note {
    /// The window has the attention of the user, or loses it.
    Entered,
    Left,
    Relayout,
    Announce,
    Close,
    /// Closes the window, or all of them, without asking about the downloads.
    Leave(bool),
    PickPicture,
    AskDownload,
}

thread_local! {
    static APPS: RefCell<Vec<App>> = const { RefCell::new(vec![]) };
    static DATA: RefCell<Data> = RefCell::default();
    static PAINTER: RefCell<Option<Rc<Painter>>> = const { RefCell::new(None) };
    /// Last main window that was active.
    static FRONT: Cell<Handle> = const { Cell::new(NOBODY) };
    /// The window that the user is in: a main one, or one of those over it.
    static ACTIVE: Cell<Handle> = const { Cell::new(NOBODY) };
    /// The main window or the page that gets the keys.
    static KEYS: Cell<Handle> = const { Cell::new(NOBODY) };
    /// The state of Control, Alt and Shift at the last event.
    static HELD: Cell<(bool, bool, bool)> = const { Cell::new((false, false, false)) };
    static NOTES: RefCell<VecDeque<(Handle, Note)>> = const { RefCell::new(VecDeque::new()) };
    static TIMERS: RefCell<HashMap<(Handle, usize), (Duration, Instant)>> = RefCell::default();
    static EDITS: RefCell<HashMap<Handle, Edit>> = RefCell::default();
    /// Closed windows whose pages are not gone yet.
    static LEAVING: RefCell<Vec<Handle>> = const { RefCell::new(vec![]) };
    static TEXT_SCALE: Cell<f32> = const { Cell::new(1.0) };
    static IS_OVER: Cell<bool> = const { Cell::new(false) };
    /// Place and time of the last press, to know a double click.
    static LAST_PRESS: Cell<Option<(Instant, i32, i32)>> = const { Cell::new(None) };
}
static FILTERS: Mutex<Option<blocker::Rules>> = Mutex::new(None);
/// Results of work done on other threads.
static DONE: Mutex<Vec<Done>> = Mutex::new(vec![]);

enum Done {
    Imported(u64, Imported),
    Verified(u64, Option<bool>),
    ExtensionReceived(u64, std::result::Result<Pending, &'static str>),
    ExtensionLoaded(u64, std::result::Result<Pending, &'static str>),
    SiteIcon(u64, String, String, Vec<Vec<u8>>),
    Picture(u64, Vec<u8>),
    Feed(u64, Option<Feed>),
    Suggested(String, Vec<String>),
    Pdf(u64, pdf::Answer),
    Language(u64, String, String, translate::Step),
    HomePicture(u64, bool),
    /// The notification of a file was clicked, on the button that opens it or elsewhere.
    DownloadClicked(String, bool),
    /// Time to see whether the engine holds the file of a download.
    DownloadCheck(u64),
    DownloadKept(u64, bool),
    /// Number of this computer, and what the exchange with the server gave.
    Synced(i64, Box<account::Answer<sync::Outcome>>),
    Account(u64, &'static str, account::Answer<app::Reply>),
    SentClicked(u64),
    /// Answer of a check for a new version, asked by this settings page or not.
    Update(Option<u64>, std::result::Result<updates::Found, ()>),
    Installed(Installed),
    /// The files that the user picked, or where one goes.
    Folder(Handle, String),
    Extension(Handle, String),
    Passwords(Handle, String),
    HomePicked(u64, String),
    Place(u64, Option<String>),
    /// The user changed the look of the desktop.
    Look,
    /// The default browser may be another one.
    Default,
}

fn done(x: Done) {
    if let Ok(mut v) = DONE.lock() {
        v.push(x);
    }
    wake_ui();
}

/// Wakes the thread of the windows.
fn bell() -> &'static (UnixStream, UnixStream) {
    static BELL: OnceLock<(UnixStream, UnixStream)> = OnceLock::new();
    BELL.get_or_init(|| {
        let pair = UnixStream::pair().expect("no memory");
        let _ = (pair.0.set_nonblocking(true), pair.1.set_nonblocking(true));
        pair
    })
}
pub fn wake_ui() {
    let _ = (&bell().0).write(&[1]);
}
/// Set when the system asks Lys to end, as it does when the user logs out.
static IS_ENDING: AtomicBool = AtomicBool::new(false);
extern "C" fn end(_: libc::c_int) {
    IS_ENDING.store(true, Ordering::Relaxed);
    wake_ui();
}
/// Takes the place of what Chromium does then, which is to close the pages before Lys can save them.
fn listen_to_the_system() {
    // The bell must exist before a signal rings it.
    bell();
    for s in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        unsafe { libc::signal(s, end as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
}
fn post_message(h: Handle, m: Note) {
    NOTES.with_borrow_mut(|v| v.push_back((h, m)));
}

/// Runs `f` on the window that owns `h`, then updates the others if it changed something they share.
/// Returns `None` while an `App` is already borrowed.
pub fn with_app<T>(h: Handle, f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APPS.with(|apps| {
        let mut apps = apps.try_borrow_mut().ok()?;
        let i = apps.iter().position(|a| a.owns(h))?;
        DATA.with(|d| {
            let data = &mut *d.borrow_mut();
            let r = lend(data, &mut apps[i], f);
            let changed = std::mem::take(&mut data.changed);
            if changed.any() {
                for (_, a) in apps.iter_mut().enumerate().filter(|x| x.0 != i) {
                    lend(data, a, |a| a.refresh(&changed));
                }
                data.changed = Default::default();
            }
            Some(r)
        })
    })
}
/// `App` reads the shared data as one of its fields, so it is swapped in for the time of the call.
fn lend<T>(data: &mut Data, a: &mut App, f: impl FnOnce(&mut App) -> T) -> T {
    std::mem::swap(data, &mut a.data);
    let r = f(a);
    std::mem::swap(data, &mut a.data);
    r
}
/// Must not be called while an `App` is borrowed.
fn with_data<T>(f: impl FnOnce(&mut Data) -> T) -> T {
    DATA.with(|d| f(&mut d.borrow_mut()))
}
/// Main windows, oldest first.
fn windows() -> Vec<(Handle, Kind)> {
    APPS.with(|a| a.try_borrow().map(|a| a.iter().map(|a| (a.hwnd, a.kind())).collect()).unwrap_or_default())
}
/// Last window used, of any kind.
fn front() -> Option<Handle> {
    let v = windows();
    v.iter().find(|w| w.0 == FRONT.get()).or(v.last()).map(|w| w.0)
}
fn front_normal() -> Option<Handle> {
    let v: Vec<_> = windows().into_iter().filter(|w| w.1 == Kind::Normal).collect();
    v.iter().find(|w| w.0 == FRONT.get()).or(v.last()).map(|w| w.0)
}
pub fn is_visible(h: Handle) -> bool {
    x11::is_shown(h)
}
pub fn is_front(h: Handle) -> bool {
    FRONT.get() == h
}

fn dispatch(target: Target, e: Event) {
    match e {
        Event::NewWindow(private) => {
            let kind = if private { Kind::Private } else { Kind::Normal };
            if open_window(kind, None, vec![], place::ID).is_err() {
                show_error(&i18n::t("engine_error"));
            }
        }
        Event::ReopenWindow(mut w) => {
            // Its active tab can be an essential, which stayed in another window.
            if !w.tabs.iter().any(|o| o.id == w.active) {
                w.active = w.tabs.last().map_or(0, |o| o.id);
            }
            let last = with_data(|d| d.space_count()) - 1;
            for o in &mut w.tabs {
                o.space = o.space.min(last);
            }
            let _ = open_window(Kind::Normal, Some(w), vec![], place::ID);
        }
        Event::MoveTab(id, target, at) => {
            if let Some(from) = owner(id) {
                let group = with_app(from, |a| a.targets(id)).unwrap_or_default();
                move_tabs(from, group, target, Some(at));
            }
        }
        Event::LeaveSmall => {
            let Target::Window(from) = target else { return };
            let to = front_normal().or_else(|| open_window(Kind::Normal, None, vec![], place::ID).ok());
            let tabs = with_app(from, |a| a.tab_ids()).unwrap_or_default();
            move_tabs(from, tabs, to, None);
        }
        Event::OpenUrl(url) if with_data(|d| d.settings.small_window) && store::parse_address(&url).is_some() => {
            open_small(url, place::ID);
        }
        Event::OpenApp(url) => open_site(url),
        Event::LinkOpened(_, url, LinkPlace::Private) => open_private(url),
        Event::Quit => {
            // Asked by the user from a command line.
            if !ask_to_leave(None) {
                close_all();
            }
        }
        Event::SyncNow => {
            save();
            start_sync();
        }
        Event::Synced(device, r) => {
            if let Some(o) = with_data(|d| d.sync_ended(device, *r)) {
                apply_sync(o);
            }
            for (h, _) in windows() {
                with_app(h, |a| a.send_account());
            }
        }
        Event::AccountAnswer(id, what, r) => {
            // The settings can be closed while the server answers.
            if let Some(h) = owner(id).or_else(front_normal) {
                with_app(h, |a| a.account_answered(id, what, r));
            }
        }
        Event::Erase => {
            if store::request_erase() {
                with_data(|d| d.settings.site_apps.drain(..).for_each(|a| sharing::remove_site(&a)));
                close_all();
                restart();
            }
        }
        Event::Restart => {
            if !ask_to_leave(None) {
                close_all();
                restart();
            }
        }
        Event::Update => {
            let step = with_data(|d| d.update_step);
            if step == UpdateStep::Installed {
                if !ask_to_leave(None) {
                    close_all();
                    restart();
                }
            } else if step == UpdateStep::Ready {
                show_update(UpdateStep::Installing);
                std::thread::spawn(|| done(Done::Installed(updates::install())));
            }
        }
        Event::CheckUpdate(id) => look_for_update(Some(id)),
        Event::UpdateFound(id, found) => {
            if let Ok(updates::Found::Ready(v)) = &found {
                // A version that arrives while another one takes its place comes back at the next start.
                with_data(|d| {
                    if d.update_step == UpdateStep::Ready {
                        d.update = Some(v.clone());
                    }
                });
            }
            for (h, _) in windows() {
                with_app(h, |a| a.update_found(id, &found));
            }
        }
        Event::UpdateInstalled(Installed::Done) => {
            show_update(UpdateStep::Installed);
            // The files of the engine are already the new ones, so Lys starts again at once.
            post(Event::Update);
        }
        Event::UpdateInstalled(how) => {
            show_update(UpdateStep::Ready);
            if let Some(h) = front().filter(|_| how == Installed::Failed) {
                with_app(h, |a| a.update_refused());
            }
        }
        Event::Restore(v) => {
            if !ask_to_leave(None) {
                close_all();
                store::write(backup::WAITING, v.to_string().as_bytes());
                restart();
            }
        }
        Event::RestartEngine(id) => {
            // Downloads would stop, and private windows would lose their accounts.
            let busy = with_data(|d| !d.running_downloads(|_| true).is_empty());
            if busy || windows().iter().any(|w| w.1 == Kind::Private) {
                if let Some(h) = owner(id) {
                    with_app(h, |a| a.engine_is_busy(id));
                }
            } else {
                // Chromium lives in this process, and cannot start twice in it.
                close_all();
                restart();
            }
        }
        Event::Measured(v) => {
            with_data(|d| d.measured(v));
            let windows = windows();
            let tabs: Vec<_> = windows.iter().filter_map(|w| with_app(w.0, |a| a.task_rows())).flatten().collect();
            for (h, _) in windows {
                with_app(h, |a| a.measured(&tabs));
            }
        }
        Event::Export(id) => {
            let saved: Vec<_> = windows().into_iter().filter_map(|w| saved_window(w.0)).collect();
            if let Some(h) = owner(id) {
                with_app(h, |a| a.export(id, &saved));
            }
        }
        Event::EnvironmentReady(None) => show_error(&i18n::t("engine_error")),
        Event::EnvironmentReady(env) => {
            let version = env.as_ref().map(engine::engine_version).unwrap_or_default();
            if with_data(|d| std::mem::replace(&mut d.env, env).is_none() && d.settings.update_extensions) {
                extensions::look_for_updates(version);
            }
            look_for_update(None);
            for (h, _) in windows() {
                with_app(h, |a| a.start());
                with_app(h, |a| a.greet());
            }
        }
        e => {
            let h = match target {
                Target::Window(h) => Some(h),
                // The tab may have been closed since.
                Target::Tab(id) => owner(id).or_else(front),
                Target::Front => front(),
                Target::Normal => front_normal().or_else(|| open_window(Kind::Normal, None, vec![], place::ID).ok()),
            };
            let Some(h) = h else { return };
            if matches!(target, Target::Normal) {
                bring_to_front(h);
            }
            with_app(h, |a| a.handle(e));
        }
    }
}
/// Opens a link from another app in a window of its own, over the others.
fn open_small(url: String, class: &str) -> Option<Handle> {
    let place = front().and_then(normal_rect).map(|[x, y, w, h]| {
        let (width, height) = (w * 3 / 4, h * 4 / 5);
        [x + (w - width) / 2, y + (h - height) / 2, width, height]
    });
    let space = front_normal().and_then(|h| with_app(h, |a| a.space())).unwrap_or(0);
    let saved = SavedWindow { window: place, space, ..Default::default() };
    let h = open_window(Kind::Small, Some(saved), vec![], class).ok()?;
    bring_to_front(h);
    with_app(h, |a| a.handle(Event::OpenUrl(url)));
    Some(h)
}

/// Opens a link of a page in a new private window.
fn open_private(url: String) {
    let Ok((h, maximized)) = create_window(Kind::Private, None, vec![], place::ID) else {
        return show_error(&i18n::t("engine_error"));
    };
    // Before the window starts, so that it has no other tab.
    with_app(h, |a| a.handle(Event::OpenUrl(url)));
    show_window(h, maximized);
    with_app(h, |a| a.start());
}

/// Opens a site that the user added to the menu of the desktop, with its own icon.
fn open_site(url: String) {
    let icon = std::fs::read(sharing::app_icon(&url)).ok();
    let Some(h) = open_small(url.clone(), &sharing::identity(&url)) else { return };
    if let Some(pictures) = icon.and_then(|v| draw::window_icons(&v).ok()) {
        x11::set_icon(h, &pictures);
    }
}

/// Moves tabs to another window, or to a new one when there is no target.
fn move_tabs(from: Handle, ids: Vec<u64>, target: Option<Handle>, at: Option<(i32, i32)>) {
    if target == Some(from) {
        return;
    }
    let taken = with_app(from, |a| {
        // The active tab leaves last, so that the pages of the others are not loaded for nothing.
        let active = a.active_id();
        let (last, first): (Vec<_>, Vec<_>) = ids.iter().copied().partition(|id| *id == active);
        let mut v: Vec<_> = first.into_iter().chain(last).filter_map(|id| a.take_tab(id).map(|o| (id, o))).collect();
        v.sort_by_key(|x| ids.iter().position(|id| *id == x.0));
        (v.into_iter().map(|x| x.1).collect::<Vec<_>>(), a.kind(), a.space())
    });
    let Some((tabs, kind, space)) = taken.filter(|x| !x.0.is_empty()) else { return };
    if let Some(h) = target {
        let at = at.map(|(x, y)| to_client(h, x, y));
        bring_to_front(h);
        with_app(h, |a| {
            let at = at.map(|(x, y)| if a.tabs_on_top() { x } else { y });
            a.receive_tabs(tabs, at);
        });
    } else {
        // The new window opens with its tab list near the cursor.
        let [left, top, w, h] = normal_rect(from).unwrap_or([0, 0, 1280, 820]);
        let d = (60.0 * scale(from)) as i32;
        let (x, y) = at.map_or((left, top), |(x, y)| (x - d, y - d));
        let saved = SavedWindow { window: Some([x, y, w, h]), space, ..Default::default() };
        let _ = open_window(kind, Some(saved), tabs, place::ID);
    }
    if with_app(from, |a| a.tab_count()) == Some(0) {
        close(from);
    }
}
/// Where a tab dropped at this point of the screen goes: nowhere, to another window, or to a new one.
fn drop_target(h: Handle, (x, y): (i32, i32)) -> Option<Option<Handle>> {
    let under = x11::window_at((x, y)).unwrap_or_default();
    let (kind, tabs) = with_app(h, |a| (a.kind(), a.tab_count()))?;
    // The window of another app can lie over the tabs, so only Lys windows matter here.
    if under != h && windows().contains(&(under, kind)) {
        return Some(Some(under));
    }
    let (x, y) = to_client(h, x, y);
    let outside = with_app(h, |a| a.is_far_from_tabs(x, y)) == Some(true);
    // A window with a single tab would only be replaced by the same one.
    (outside && tabs > 1).then_some(None)
}
/// Shows where the dragged tab would go. Without a target, the marks go away.
fn show_drop(target: Option<Handle>, (x, y): (i32, i32)) {
    for (h, _) in windows() {
        let (x, y) = to_client(h, x, y);
        with_app(h, |a| {
            let at = (target == Some(h)).then_some(if a.tabs_on_top() { x } else { y });
            if a.drop_at != at {
                a.drop_at = at;
                a.invalidate();
            }
        });
    }
}
fn owner(tab: u64) -> Option<Handle> {
    APPS.with(|a| a.try_borrow().ok().and_then(|a| a.iter().find(|a| a.has_page(tab)).map(|a| a.hwnd)))
}

pub fn bring_to_front(h: Handle) {
    x11::activate(h);
}
pub fn is_profile_open(profile: &Path) -> bool {
    engine_files::is_used(profile)
}
/// Name and version of the system, then the version of its kernel.
pub fn system_version() -> String {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).unwrap_or("Linux").trim_matches('"');
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!("{name} {}", kernel.trim())
}

/// What the command line asks for.
#[derive(Default)]
pub struct Request {
    pub urls: Vec<String>,
    pub quit: bool,
    pub after: Option<u32>,
    new_window: bool,
    private_window: bool,
    site_app: Option<String>,
}
impl Request {
    pub fn read(args: impl Iterator<Item = String>) -> Self {
        let (mut r, mut args) = (Request::default(), args);
        while let Some(x) = args.next() {
            if x == "--profile" {
                args.next();
            } else if x == "--" {
                r.urls.extend(args.by_ref().map(|x| desktop::address_of(&x)));
            } else if x == "--after" {
                r.after = args.next().and_then(|x| x.parse().ok());
            } else if x == "--quit" {
                r.quit = true;
            } else if let Some(url) = x.strip_prefix("--app=") {
                r.site_app = Some(url.to_string());
            } else if x == "--new-window" {
                r.new_window = true;
            } else if x == "--private-window" {
                r.private_window = true;
            } else if !x.starts_with("--") {
                r.urls.push(desktop::address_of(&x));
            }
        }
        r
    }
}
/// A second launch gives its request to the first one, on the thread of Chromium.
pub fn opened_again(args: Vec<String>) {
    let r = Request::read(args.into_iter());
    if r.quit {
        return post(Event::Quit);
    }
    if r.private_window {
        post(Event::NewWindow(true));
    } else if let Some(url) = r.site_app {
        post(Event::OpenApp(url));
    } else if r.new_window || r.urls.is_empty() {
        // A desktop starts Lys again when its icon gets a middle click, to have another window.
        post(Event::NewWindow(false));
    }
    for u in r.urls {
        post(Event::OpenUrl(u));
    }
}
/// Waits for the Lys that asked for this one to exit.
pub fn wait_for_exit(id: u32) {
    let start = Instant::now();
    while Path::new(&format!("/proc/{id}")).exists() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(30));
    }
}

pub fn run(r: Request, s: Session, first_run: bool) -> Outcome {
    let mut keyboard = Keyboard::new()?;
    let (mut urls, site_app) = (r.urls, r.site_app);
    i18n::set_language(&s.settings.language);
    let painter = Painter::new();
    painter.follow_direction();
    PAINTER.set(Some(Rc::new(painter)));
    desktop::follow(|| done(Done::Look));
    read_text_size(s.settings.text_size);
    let (mut data, mut saved) = Data::load(s);
    data.is_default = desktop::is_default_browser();
    data.counted = census::answer();
    // Only the window of the app opens. The others come back with the browser.
    if site_app.is_some() && saved.len() == 1 {
        data.last_window = saved.pop();
    }
    DATA.set(data);
    extensions::tidy();
    with_data(|d| start_engine(&d.settings));
    // The main window comes last, so that it ends up in front.
    let mut left = saved.len();
    for w in saved.into_iter().rev() {
        let (h, maximized) = create_window(Kind::Normal, Some(w), vec![], place::ID)?;
        left -= 1;
        if left == 0 && site_app.is_none() {
            FRONT.set(h);
            with_app(h, |a| a.first_run = first_run);
            with_app(h, |a| a.open_first_link(&mut urls));
        }
        show_window(h, maximized);
        with_app(h, |a| a.greet());
    }
    if first_run {
        // The first save also writes the menu of the icon.
        with_data(|d| d.dirty = true);
    }
    if let Some(url) = site_app {
        open_site(url);
    }
    for u in urls {
        post(Event::OpenUrl(u));
    }
    if r.private_window {
        post(Event::NewWindow(true));
    }
    with_data(|d| prepare_filters(&d.settings));
    let delay = if std::env::var_os("LYS_TEST_FAST_SLEEP").is_some() { 1000 } else { 15_000 };
    set_timer(HUB.0, HUB.1, delay);

    listen_to_the_system();
    let mut painted = Instant::now() - FRAME;
    while !IS_OVER.get() {
        while let Some(e) = x11::next_event() {
            handle_event(e, &mut keyboard);
            settle();
        }
        if x11::is_lost() {
            // The session of the user ends.
            save();
            break;
        }
        while let Ok(1..) = (&bell().1).read(&mut [0; 256]) {}
        if IS_ENDING.swap(false, Ordering::Relaxed) {
            close_all();
        }
        settle();
        let next = run_timers();
        settle();
        if painted.elapsed() >= FRAME {
            let dirty = x11::take_dirty();
            if !dirty.is_empty() {
                painted = Instant::now();
                dirty.into_iter().for_each(paint);
            }
        }
        if IS_OVER.get() || x11::has_events() {
            continue;
        }
        let frame = x11::is_any_dirty().then(|| painted + FRAME);
        let until = [next, frame].into_iter().flatten().min();
        let wait = until.map(|t| t.saturating_duration_since(Instant::now()));
        let wait = wait.map(|d| Timespec { tv_sec: d.as_secs() as _, tv_nsec: d.subsec_nanos() as _ });
        // What was just painted must not wait for the next event.
        x11::flush();
        let _ = poll(
            &mut [PollFd::new(&x11::server().c, PollFlags::IN), PollFd::new(&bell().1, PollFlags::IN)],
            wait.as_ref(),
        );
    }
    x11::is_lost();
    notifications::clear();
    let forgets_history = with_data(|d| d.settings.clear_on_close.iter().any(|k| k == "history"));
    if forgets_history {
        desktop::update_menu(&[]);
    }
    DATA.take();
    PAINTER.take();
    Ok(())
}
fn start_engine(s: &store::Settings) {
    if engine::start(&i18n::engine_tag(&s.language), &s.spelling, engine_files::arguments(s)).is_err() {
        post(Event::EnvironmentReady(None));
    }
}
/// Reads the lists of the blocker, or downloads those that are missing.
pub fn prepare_filters(s: &store::Settings) {
    blocker::prepare(s, |o| {
        if let Ok(mut f) = FILTERS.lock() {
            *f = Some(o);
        }
        wake_ui();
    });
}

/// Does everything that waits, now that no `App` is borrowed.
fn settle() {
    // Work that asks for itself again must not hold the events back.
    for _ in 0..10_000 {
        let note = NOTES.with_borrow_mut(|v| v.pop_front());
        if let Some((h, m)) = note {
            handle_note(h, m);
            continue;
        }
        if let Some((target, e)) = app::next_event() {
            dispatch(target, e);
            continue;
        }
        let results = DONE.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
        if results.is_empty() {
            break;
        }
        results.into_iter().for_each(handle_done);
    }
    engine::deliver();
    accessibility::settle();
    let filters = FILTERS.lock().ok().and_then(|mut f| f.take());
    if let Some(o) = filters {
        BLOCKER.with_borrow_mut(|b| {
            b.load(&o.all);
            b.load_popups(&o.popups);
        });
        engine::forget_scripts();
    }
}
fn handle_done(x: Done) {
    post(match x {
        Done::Imported(id, v) => Event::Imported(id, v),
        Done::Verified(id, answer) => Event::Verified(id, answer),
        Done::ExtensionReceived(id, r) => Event::ExtensionReceived(id, r),
        Done::ExtensionLoaded(id, r) => Event::ExtensionLoaded(id, r),
        Done::SiteIcon(id, url, name, icon) => Event::SiteIcon(id, url, name, icon),
        Done::Picture(id, picture) => Event::PreviewTaken(id, picture),
        Done::Feed(id, feed) => Event::FeedRead(id, feed),
        Done::Suggested(text, list) => Event::Suggested(text, list),
        Done::Pdf(id, answer) => Event::PdfAnswered(id, answer),
        Done::HomePicture(id, ok) => Event::HomePicture(id, ok),
        Done::DownloadCheck(id) => Event::DownloadCheck(id),
        Done::DownloadKept(id, ok) => Event::DownloadKept(id, ok),
        Done::SentClicked(id) => Event::SentClicked(id),
        Done::Update(id, found) => Event::UpdateFound(id, found),
        Done::Installed(how) => Event::UpdateInstalled(how),
        Done::Account(id, what, r) => Event::AccountAnswer(id, what, r),
        Done::Synced(device, r) => Event::Synced(device, r),
        Done::Language(id, from, to, step) => Event::LanguageStep(id, from, to, step),
        Done::Folder(h, path) => return post_to(h, Event::FolderPicked(path)),
        Done::Extension(h, path) => return post_to(h, Event::ExtensionPicked(path)),
        Done::Passwords(h, path) => return post_to(h, Event::PasswordsPicked(path)),
        Done::HomePicked(tab, path) => return copy_home_picture(tab, path),
        Done::Place(tab, path) => return place_chosen(tab, path),
        Done::DownloadClicked(path, open) => {
            if !open || !open_file(&path) {
                show_in_folder(&path);
            }
            return;
        }
        Done::Look => return look_changed(),
        Done::Default => {
            let now = desktop::is_default_browser();
            with_data(|d| d.is_default = now);
            for (h, _) in windows() {
                post_to(h, Event::WindowActive);
            }
            return;
        }
    });
}
fn look_changed() {
    for (h, _) in windows() {
        update_icon(h);
        with_app(h, |a| {
            a.refresh_theme();
            a.rescale();
        });
        relayout(h);
    }
}
fn handle_note(h: Handle, m: Note) {
    match m {
        Note::Entered => entered(h),
        Note::Left => match part(h) {
            Some(Part::Main) => {
                with_app(h, |a| {
                    a.watch_edges(false);
                    a.hide_preview();
                });
            }
            Some(Part::Bar) => {
                stop_timer(h, CARET_TIMER);
                x11::redraw(h);
                post_to(h, Event::BarDismissed);
            }
            Some(Part::Popover) => post_to(h, Event::PopoverDismissed),
            Some(Part::Panel) => post_to(h, Event::PanelDismissed),
            _ => {}
        },
        Note::Relayout => relayout(h),
        Note::Announce => accessibility::announce(h),
        Note::Close => {
            if x11::exists(h) && !ask_to_leave(Some(h)) {
                close(h);
            }
        }
        Note::Leave(false) => close(h),
        Note::Leave(true) => close_all(),
        Note::PickPicture => {
            let test = std::env::var("LYS_TEST_PICTURE").ok().filter(|_| cfg!(debug_assertions));
            let Some(tab) = with_app(h, |a| a.active_id()) else { return };
            if let Some(path) = test {
                return copy_home_picture(tab, path);
            }
            let patterns = vec!["*.jpg", "*.jpeg", "*.png", "*.webp", "*.bmp", "*.gif"];
            pick(h, Wanted::File("JPG, PNG, WebP", patterns), move |path| {
                if let Some(path) = path {
                    done(Done::HomePicked(tab, path));
                }
            });
        }
        Note::AskDownload => answer_downloads(),
    }
}

// Which window the user is in. X only knows about the main ones and the pages: those that lie over them borrow
// their keys.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Main,
    Host,
    Glance,
    Bar,
    Popover,
    Panel,
    Preview,
}
fn part(h: Handle) -> Option<Part> {
    APPS.with(|v| {
        let v = v.try_borrow().ok()?;
        let a = v.iter().find(|a| a.owns(h))?;
        Some(match h {
            _ if h == a.hwnd => Part::Main,
            _ if h == a.glance_hwnd => Part::Glance,
            _ if h == a.bar_hwnd || h == a.edit => Part::Bar,
            _ if h == a.popover_hwnd => Part::Popover,
            _ if h == a.panel_hwnd => Part::Panel,
            _ if h == a.preview_hwnd => Part::Preview,
            _ => Part::Host,
        })
    })
}
fn activate(h: Handle) {
    let old = ACTIVE.replace(h);
    if old != h {
        if old != NOBODY {
            post_message(old, Note::Left);
        }
        if h != NOBODY {
            post_message(h, Note::Entered);
        }
    }
}
fn entered(h: Handle) {
    if ACTIVE.get() != h {
        return;
    }
    match part(h) {
        Some(Part::Main) => {
            FRONT.set(h);
            with_app(h, |a| a.watch_edges(true));
            // Without a page to give them to, the keys stay here.
            take_keys(h);
            with_app(h, |a| {
                if !a.bar.open && a.focus.is_none() {
                    a.focus_shown();
                }
            });
            post_to(h, Event::WindowActive);
        }
        Some(Part::Bar) => {
            take_keys(h);
            blink(h);
        }
        Some(Part::Popover) => take_keys(h),
        _ => {}
    }
}
/// The keys go to the interface of the main window under this one.
fn take_keys(h: Handle) {
    let main = x11::top(h);
    x11::take_keys(main);
    KEYS.set(main);
}
/// Gives the keyboard to the interface, unless another program has it.
pub fn focus(h: Handle) {
    if ACTIVE.get() != NOBODY {
        take_keys(h);
    }
}
/// Gives the keyboard to a page, unless another program has it.
pub fn keys_to_page(h: Handle) {
    if ACTIVE.get() != NOBODY {
        x11::give_keys(h);
        KEYS.set(h);
    }
}
/// Chromium has made the window of this page.
pub fn page_made(h: Handle) {
    x11::fit(h);
    if KEYS.get() == h {
        x11::give_keys(h);
    }
}
/// The page is gone, and maybe the last one of a closed window.
pub fn page_gone(h: Handle) {
    x11::destroy(h);
    let empty: Vec<_> = LEAVING.with_borrow_mut(|v| v.extract_if(.., |h| !x11::has_pages(*h)).collect());
    empty.into_iter().for_each(x11::destroy);
}
/// The window over the others, or the main one, that holds this page.
fn holder(page: Handle) -> Handle {
    let mut h = x11::parent(page);
    while h != NOBODY && !matches!(part(h), Some(Part::Main | Part::Panel) | None) {
        h = x11::parent(h);
    }
    h
}
/// The keys went somewhere, maybe to another program.
fn keys_moved() {
    let Some(h) = x11::holder_of_keys() else {
        accessibility::focused(x11::top(ACTIVE.get()), false);
        KEYS.set(NOBODY);
        return activate(NOBODY);
    };
    let (main, active) = (x11::top(h), ACTIVE.get());
    let is_page = h != main;
    // A page that loads must not take the keyboard from the address bar.
    let owner = KEYS.get();
    if is_page && h != owner && owner != NOBODY && x11::top(owner) == main {
        return if owner == main { x11::take_keys(main) } else { x11::give_keys(owner) };
    }
    // The desktop gives them to the frame again when the window fills the screen, for instance.
    if h == main && owner != main && owner != NOBODY && x11::top(owner) == main && x11::has_frame_keys(main) {
        return x11::give_keys(owner);
    }
    KEYS.set(h);
    accessibility::focused(main, !is_page);
    if !is_page {
        // The desktop gives them to the frame, which does not read them.
        x11::take_keys(main);
    }
    if active == NOBODY || x11::top(active) != main || is_page && holder(h) != active {
        activate(if is_page { holder(h) } else { main });
    }
}
pub fn is_foreground(h: Handle) -> bool {
    ACTIVE.get() == h
}
pub fn is_active(h: Handle) -> bool {
    ACTIVE.get() == h
}
pub fn has_focus(h: Handle) -> bool {
    ACTIVE.get() == h && KEYS.get() == h
}

/// Opens a window, empty or with the tabs of `saved`. `moved` comes with its page. No `App` may be borrowed.
fn open_window(kind: Kind, saved: Option<SavedWindow>, moved: Vec<Tab>, class: &str) -> Outcome<Handle> {
    let (h, maximized) = create_window(kind, saved, moved, class)?;
    show_window(h, maximized);
    if with_data(|d| d.env.is_some()) {
        with_app(h, |a| a.start());
        with_app(h, |a| a.greet());
    }
    Ok(h)
}
fn show_window(h: Handle, maximized: bool) {
    if maximized {
        x11::open_maximized(h);
    }
    FRONT.set(h);
    paint(h);
    x11::show(h, true);
    x11::redraw(h);
}
/// The window is not on screen yet. The second value is true when it has to fill it.
fn create_window(kind: Kind, saved: Option<SavedWindow>, moved: Vec<Tab>, class: &str) -> Outcome<(Handle, bool)> {
    // The last normal window was closed while private or small ones were open.
    let previous = || with_data(|d| d.reopen_window()).filter(|_| kind == Kind::Normal);
    let saved = match saved {
        Some(w) => w,
        None if kind == Kind::Normal && front_normal().is_none() => previous().unwrap_or_default(),
        None => SavedWindow::default(),
    };
    let k = x11::scale();
    let on_screen = |f: &[i32; 4]| f[2] > 200 && f[3] > 200 && x11::is_on_screen(f);
    // A new window opens next to the current one, with the same size.
    let beside = || {
        let [x, y, l, h] = front().and_then(normal_rect)?;
        let d = (32.0 * k) as i32;
        Some([x + d, y + d, l, h])
    };
    let at = saved.window.or_else(beside).filter(on_screen);
    let screen = x11::screen_at((0, 0));
    let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
    let usual = (((1280.0 * k) as i32).min(width), ((820.0 * k) as i32).min(height));
    // With a large text, the window must still fit on the screen.
    let text = k * TEXT_SCALE.get();
    let least = (((640.0 * text) as i32).min(width * 9 / 10), ((420.0 * text) as i32).min(height * 9 / 10));
    let f = x11::main_window(at, usual, least, class)?;
    x11::set_title(f, APP_NAME);
    update_icon(f);
    let page_host = x11::child(f, false)?;
    let aside = x11::child(f, false)?;
    let glance = x11::child(f, true)?;
    let bar = x11::popup(f, true)?;
    let popover = x11::popup(f, true)?;
    let panel = x11::popup(f, true)?;
    let preview = x11::popup(f, false)?;
    let edit = new_edit();

    let Some(painter) = PAINTER.with_borrow(Clone::clone) else { return Err("no painter".into()) };
    let handles = Windows { main: f, page_host, bar, edit, popover, panel, glance, aside, preview };
    let maximized = saved.maximized;
    let a = App::new(handles, ui_dpi(f), painter, kind, saved);
    APPS.with_borrow_mut(|v| v.push(a));
    with_data(|d| d.windows += 1);
    with_app(f, |a| a.opened());
    if !moved.is_empty() {
        with_app(f, |a| a.receive_tabs(moved, None));
    }
    relayout(f);
    Ok((f, maximized))
}

fn scale(h: Handle) -> f32 {
    ui_dpi(h) / 96.0
}
/// Resolution of the interface: that of the screen, times the size chosen for the text.
pub fn ui_dpi(_: Handle) -> f32 {
    96.0 * x11::scale() * TEXT_SCALE.get()
}
/// Takes the setting of Lys, in percent, and the one of the desktop.
pub fn read_text_size(percent: u64) {
    TEXT_SCALE.set((percent as f32 / 100.0 * desktop::look().text).clamp(0.8, 2.0));
}
/// Width of the inside of a window, in pixels.
pub fn client_width(h: Handle) -> i32 {
    x11::size(h).0
}
/// The interface is mirrored in the languages that go from right to left.
pub fn turned(h: Handle, x: i32) -> i32 {
    if i18n::is_rtl() { client_width(h) - x } else { x }
}
/// From pixels of a window to units of the interface.
fn inside(h: Handle, (x, y): (i32, i32)) -> (f32, f32) {
    let k = scale(h);
    (turned(h, x) as f32 / k, y as f32 / k)
}
/// From pixels of the screen to units of the interface.
fn to_client(h: Handle, x: i32, y: i32) -> (f32, f32) {
    let (left, top) = x11::origin(h);
    inside(h, (x - left, y - top))
}
/// The mouse is no longer over the window.
fn left(h: Handle) {
    // Tests send messages while the real mouse is elsewhere.
    if !cfg!(debug_assertions) || std::env::var_os("LYS_TEST_HOVER").is_none() {
        set_hover(h, Zone::Nothing);
    }
}
fn set_hover(h: Handle, z: Zone) {
    with_app(h, |a| a.set_hover(z));
}

/// Position and size outside of full screen and of the maximized state.
fn normal_rect(h: Handle) -> Option<[i32; 4]> {
    x11::normal_rect(h)
}
/// `None` for a private or a small window, which is never saved.
fn saved_window(h: Handle) -> Option<SavedWindow> {
    let maximized = x11::is_maximized(h);
    with_app(h, |a| (a.kind() == Kind::Normal).then(|| a.to_saved(normal_rect(h), maximized))).flatten()
}

/// The window in front is saved first, so that the next start shows it on top.
fn save() {
    let first = front_normal();
    let mut v: Vec<_> = windows().into_iter().filter(|w| w.1 == Kind::Normal).map(|w| w.0).collect();
    if v.is_empty() && APPS.with(|a| a.try_borrow().is_err()) {
        return;
    }
    v.sort_by_key(|h| Some(*h) != first);
    let saved = v.into_iter().filter_map(saved_window).collect();
    with_data(|d| d.save(saved));
}

/// Pages must be released before their host window.
fn destroy(h: Handle) {
    let a = APPS.with(|v| {
        let mut v = v.try_borrow_mut().ok()?;
        v.iter().position(|a| a.hwnd == h).map(|i| v.remove(i))
    });
    let Some(a) = a else { return };
    accessibility::forget(h);
    for x in [a.bar_hwnd, a.popover_hwnd, a.panel_hwnd, a.preview_hwnd, h] {
        x11::show(x, false);
        TIMERS.with_borrow_mut(|v| v.retain(|t, _| t.0 != x));
    }
    EDITS.with_borrow_mut(|v| v.remove(&a.edit));
    drop(a);
    with_data(|d| d.windows -= 1);
    if x11::top(ACTIVE.get()) == h {
        ACTIVE.set(NOBODY);
    }
    // Chromium still works in the windows of the pages, for a moment.
    if x11::has_pages(h) {
        LEAVING.with_borrow_mut(|v| v.push(h));
    } else {
        x11::destroy(h);
    }
}

/// Asks first if closing this window, or all of them, would stop downloads. Returns false when nothing would stop.
fn ask_to_leave(h: Option<Handle>) -> bool {
    let others: Vec<_> = windows().into_iter().filter(|w| Some(w.0) != h).map(|w| w.1).collect();
    let kind = h.and_then(|h| with_app(h, |a| a.kind()));
    // The same rules as in `close`: the downloads go on in a window that stays.
    let stopped = with_data(|d| match kind {
        None => d.running_downloads(|_| true),
        Some(k) if others.contains(&k) || k == Kind::Small && others.contains(&Kind::Normal) => vec![],
        Some(k) => d.running_downloads(|private| private == (k == Kind::Private)),
    });
    let Some(shown) = h.or_else(front).filter(|_| !stopped.is_empty()) else { return false };
    bring_to_front(shown);
    with_app(shown, |a| a.ask_to_leave(h.is_none(), stopped)).is_some()
}
/// The user accepted to stop the downloads.
pub fn leave_now(h: Handle, all: bool) {
    post_message(h, Note::Leave(all));
}
/// Closes one window. Lys exits with the last one.
fn close(h: Handle) {
    let Some(kind) = with_app(h, |a| a.kind()) else { return };
    let saved = saved_window(h);
    with_app(h, |a| a.release_downloads());
    let others: Vec<_> = windows().into_iter().rev().filter(|w| w.0 != h).collect();
    let heir = others.iter().find(|w| w.1 == kind).map(|w| w.0);
    if kind == Kind::Small {
        // Its downloads go on in any window that is not private.
        match heir.or(others.iter().find(|w| w.1 == Kind::Normal).map(|w| w.0)) {
            Some(other) => drop(with_app(other, |a| a.host_downloads())),
            None => with_data(|d| d.lingering_ended()),
        }
        return leave(h);
    }
    match (heir, saved) {
        (Some(other), saved) => {
            with_app(other, |a| {
                a.host_downloads();
                if let Some(w) = saved {
                    a.inherit(w);
                }
            });
        }
        (None, None) => with_data(|d| d.end_private()),
        (None, Some(w)) => with_data(|d| {
            d.last_window = Some(w);
            d.lingering_ended();
        }),
    }
    leave(h);
}
/// Removes the window from the screen, and ends Lys if it was the last one.
fn leave(h: Handle) {
    destroy(h);
    save();
    if windows().is_empty() {
        finish_sync();
        IS_OVER.set(true);
    }
}
/// Closes everything. The next start opens the same windows.
fn close_all() {
    save();
    for (h, _) in windows() {
        destroy(h);
    }
    finish_sync();
    IS_OVER.set(true);
}

// Updates
fn show_update(step: UpdateStep) {
    with_data(|d| d.update_step = step);
    for (h, _) in windows() {
        with_app(h, |a| a.update_found(None, &Ok(updates::Found::Latest)));
    }
}
/// Looks for a new version on another thread. A settings page asks even when the daily check is off.
fn look_for_update(page: Option<u64>) {
    if !updates::installed() || page.is_none() && !with_data(|d| d.settings.updates) {
        if let Some(id) = page {
            done(Done::Update(Some(id), Err(())));
        }
        return;
    }
    std::thread::spawn(move || {
        let waiting = || updates::waiting().map(updates::Found::Ready);
        let found = if page.is_some() || updates::is_due() {
            // Without an answer, the package that waits is still good.
            updates::check().or_else(|_| waiting().ok_or(()))
        } else {
            let Some(found) = waiting() else { return };
            Ok(found)
        };
        done(Done::Update(page, found));
    });
}

// Account
/// Asks the server on another thread. `Event::AccountAnswer` follows.
pub fn ask_account(id: u64, what: &'static str, f: impl FnOnce() -> account::Answer<app::Reply> + Send + 'static) {
    std::thread::spawn(move || done(Done::Account(id, what, f())));
}
/// Exchanges changes with the server, if there is an account and a window to show them.
fn start_sync() {
    if front_normal().is_none() {
        return;
    }
    if with_data(|d| d.sync.items.is_empty()) {
        save();
    }
    if let Some(job) = with_data(|d| d.next_sync()) {
        std::thread::spawn(move || done(Done::Synced(job.device(), Box::new(job.run()))));
    }
}
/// Sends the last changes before Lys exits. A slow server does not hold it: the next start sends them again.
fn finish_sync() {
    if let Some(job) = with_data(|d| d.last_sync()) {
        let (end, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || end.send(job.run().is_ok()));
        let _ = wait.recv_timeout(std::time::Duration::from_secs(4));
    }
}
/// Brings in what the other computers have changed.
fn apply_sync(mut o: sync::Outcome) {
    // Without a window, the next start reads all of it again.
    let Some(front) = front_normal() else { return };
    let mut normal: Vec<_> = windows().into_iter().filter(|w| w.1 == Kind::Normal).map(|w| w.0).collect();
    normal.sort_by_key(|h| *h != front);
    if !o.renamed.is_empty() {
        for h in &normal {
            with_app(*h, |a| a.rename_items(&o.renamed));
        }
        with_data(|d| d.rename_spaces(&o.renamed));
    }
    let saved: Vec<_> = normal.iter().filter_map(|h| saved_window(*h)).collect();
    // What the user has changed in the meantime is sent next time.
    let now = with_data(|d| d.list_items(&saved));
    o.changes.retain(|key, _| sync::is_same(key, now.get(key), o.before.get(key)));
    if !o.changes.is_empty() {
        let c = &o.changes;
        with_app(front, |a| a.apply_shared(c));
        // One space at a time, because every window renumbers its tabs after each change.
        for _ in 0..1000 {
            if with_app(front, |a| a.apply_next_space(c)) != Some(true) {
                break;
            }
        }
        with_app(front, |a| a.apply_favorites(c));
        let mut known = app::Known::new(&saved);
        for h in &normal {
            with_app(*h, |a| a.apply_groups(c, *h == front, &mut known));
        }
    }
    if with_data(|d| d.dirty) || !o.renamed.is_empty() {
        save();
    }
    let applied: Vec<_> = o.changes.keys().collect();
    with_data(|d| d.sync_applied(o.shadow, &applied));
    for (_, message) in &o.messages {
        if let Some((id, title)) = with_app(front, |a| a.receive_sent(message)).flatten() {
            let _ = crate::notifications::tab_received(&title, id);
        }
    }
}
/// The notification of a tab that another computer has sent was clicked.
pub fn sent_clicked(id: u64) {
    done(Done::SentClicked(id));
}
/// Starts Lys again on the same profile. The new process waits for this one to exit.
fn restart() {
    let _ = std::process::Command::new(place::program())
        .arg("--profile")
        .arg(store::profile_dir())
        .args(["--after", &std::process::id().to_string()])
        .spawn();
}

fn relayout(h: Handle) {
    let done = with_app(h, |a| {
        if let Some(t) = &a.canvas {
            t.resize();
        }
        a.layout();
        if a.bar.open || a.is_searching_page() {
            resize_bar(a);
        }
        a.invalidate();
    });
    if done.is_none() && x11::exists(h) {
        post_message(h, Note::Relayout);
    }
}
fn paint(h: Handle) {
    if menu::owns(h) {
        return menu::paint(h);
    }
    let shown = part(h);
    with_app(h, |a| match shown {
        Some(Part::Main) => a.paint(),
        Some(Part::Glance) => a.paint_glance(),
        Some(Part::Bar) => a.paint_bar(),
        Some(Part::Popover) => a.paint_popover(),
        Some(Part::Preview) => a.paint_preview(),
        _ => {}
    });
    if matches!(shown, Some(Part::Main | Part::Glance | Part::Bar | Part::Popover)) {
        accessibility::changed(x11::top(h));
    }
}

/// Every fifteen seconds.
fn tick() {
    let v = windows();
    for (h, _) in &v {
        with_app(*h, |a| a.sleep_idle_tabs());
    }
    if !v.is_empty() && with_data(|d| d.dirty) {
        save();
    }
    if !v.is_empty() && with_data(|d| d.sync.is_due()) {
        start_sync();
    }
    if !v.is_empty() && with_data(|d| d.settings.backups) {
        backup::daily();
    }
    if !v.is_empty() && updates::is_due() {
        look_for_update(None);
    }
    if !v.is_empty() && with_data(|d| d.counted == Some(true)) && census::is_due() {
        let language = i18n::language();
        std::thread::spawn(move || census::visit(language));
    }
    if let Some(f) = std::env::var_os("LYS_TEST_STATS") {
        let r: Vec<_> = v.iter().filter_map(|(h, _)| with_app(*h, |a| a.stats())).collect();
        let _ = std::fs::write(f, r.join("\n"));
    }
}
pub fn set_timer(h: Handle, id: usize, delay: u32) {
    let delay = Duration::from_millis(delay as u64);
    TIMERS.with_borrow_mut(|v| v.insert((h, id), (delay, Instant::now() + delay)));
}
pub fn stop_timer(h: Handle, id: usize) {
    TIMERS.with_borrow_mut(|v| v.remove(&(h, id)));
}
/// Returns when the next one is due.
fn run_timers() -> Option<Instant> {
    let now = Instant::now();
    let due: Vec<_> = TIMERS.with_borrow_mut(|v| {
        let due = v.iter_mut().filter(|t| t.1.1 <= now);
        due.map(|(k, t)| {
            t.1 = now + t.0;
            *k
        })
        .collect()
    });
    for (h, id) in due {
        let mouse = || x11::mouse();
        match id {
            _ if (h, id) == HUB => tick(),
            PREVIEW_TIMER => drop(with_app(h, |a| a.preview_due())),
            RECENT_TIMER if !is_ctrl_held() => drop(with_app(h, |a| a.recent_chosen())),
            PEEK_TIMER => {
                let (x, y) = mouse().0;
                let at = to_client(h, x, y);
                with_app(h, |a| a.keep_peek(at));
            }
            EDGE_TIMER => {
                let ((x, y), held) = mouse();
                // A page that is being used with the button down keeps the mouse, as when selecting text.
                if !held.contains(KeyButMask::BUTTON1) && x11::window_at((x, y)) == Some(h) {
                    let (x, y) = to_client(h, x, y);
                    with_app(h, |a| a.look_at(x, y));
                }
            }
            CARET_TIMER => x11::redraw(h),
            _ => {}
        }
    }
    TIMERS.with_borrow(|v| v.values().map(|t| t.1).min())
}

fn handle_event(e: XEvent, keyboard: &mut Keyboard) {
    match &e {
        XEvent::KeyPress(e) | XEvent::KeyRelease(e) => held(e.state),
        XEvent::ButtonPress(e) | XEvent::ButtonRelease(e) => held(e.state),
        XEvent::MotionNotify(e) => held(e.state),
        _ => {}
    }
    if menu::take(&e, keyboard) {
        return;
    }
    match e {
        XEvent::Expose(e) => x11::damage(Handle(e.window)),
        XEvent::ConfigureNotify(e) if e.event == e.window => {
            let h = Handle(e.window);
            if part(h) != Some(Part::Main) {
                return;
            }
            let (moved, resized) = x11::configured(h, &e);
            if resized {
                relayout(h);
            }
            if moved {
                with_app(h, |a| {
                    a.hide_preview();
                    a.window_moved();
                });
            }
        }
        XEvent::PropertyNotify(e) => {
            let (h, atoms) = (Handle(e.window), &x11::server().atoms);
            if e.window == x11::server().root {
                if e.atom == u32::from(AtomEnum::RESOURCE_MANAGER) && x11::read_scale() {
                    look_changed();
                }
            } else if e.atom == atoms._NET_WM_STATE && x11::read_state(h) {
                relayout(h);
            }
        }
        XEvent::ClientMessage(e) if e.data.as_data32()[0] == x11::server().atoms.WM_DELETE_WINDOW => {
            post_message(Handle(e.window), Note::Close);
        }
        // A key held by the desktop only takes them for a moment.
        XEvent::FocusIn(e) | XEvent::FocusOut(e) if e.mode != NotifyMode::GRAB && e.mode != NotifyMode::UNGRAB => {
            keys_moved();
        }
        XEvent::KeyPress(e) => key_pressed(&e, keyboard),
        XEvent::ButtonPress(e) => button_pressed(&e),
        XEvent::ButtonRelease(e) => button_released(&e),
        XEvent::MotionNotify(e) => {
            mouse_moved(
                Handle(e.event),
                (e.event_x as i32, e.event_y as i32),
                (e.root_x as i32, e.root_y as i32),
                e.state,
            );
        }
        XEvent::LeaveNotify(e) if e.mode == NotifyMode::NORMAL && e.detail != NotifyDetail::INFERIOR => {
            left(Handle(e.event));
        }
        // From an empty part of the window to one of its pages.
        XEvent::LeaveNotify(e) if e.mode == NotifyMode::NORMAL => left(Handle(e.event)),
        XEvent::SelectionRequest(e) => x11::give(&e),
        XEvent::SelectionClear(e) => x11::forget_copied(e.selection),
        XEvent::XkbNewKeyboardNotify(_) | XEvent::XkbMapNotify(_) => keyboard.changed(),
        _ => {}
    }
}
fn held(state: KeyButMask) {
    HELD.set((
        state.contains(KeyButMask::CONTROL),
        state.contains(KeyButMask::MOD1),
        state.contains(KeyButMask::SHIFT),
    ));
}
pub fn is_shift_held() -> bool {
    HELD.get().2
}
fn is_ctrl_held() -> bool {
    // Tests hold the key with a file.
    #[cfg(debug_assertions)]
    if let Some(f) = std::env::var_os("LYS_TEST_CTRL") {
        return Path::new(&f).exists();
    }
    x11::mouse().1.contains(KeyButMask::CONTROL)
}

/// Tells screen readers about the element that now has the keyboard, once `App` is free again.
pub fn announce(h: Handle) {
    post_message(h, Note::Announce);
}
/// Presses an element of the interface, from the keyboard or a screen reader.
pub fn press(h: Handle, z: Zone) {
    let left = with_app(h, |a| (a.hwnd, a.press_node(h, z)));
    if let Some((h, Some(z))) = left {
        press_window_button(h, z);
    }
}
fn press_window_button(h: Handle, z: Zone) {
    match z {
        Zone::Minimize => x11::minimize(h),
        Zone::Maximize => x11::toggle_maximized(h),
        Zone::Close => post_message(h, Note::Close),
        _ => {}
    }
}
/// Fills a menu. The number of a command is its place in `actions`.
fn build_menu(entries: Vec<MenuEntry>, actions: &mut Vec<Action>) -> Vec<Item> {
    // Lines only go between two groups.
    let (mut v, mut line) = (vec![], false);
    for e in entries {
        if matches!(e, MenuEntry::Line) {
            line = !v.is_empty();
            continue;
        }
        if std::mem::take(&mut line) {
            v.push(Item::Line);
        }
        match e {
            MenuEntry::Command(a, text) => {
                actions.push(a);
                v.push(Item::Command(text, true));
            }
            MenuEntry::Menu(text, inside) => v.push(Item::Menu(text, build_menu(inside, actions))),
            MenuEntry::Line => {}
        }
    }
    v
}
/// Opens the menu of an element at this point of the screen. No `App` may be borrowed.
fn open_menu(h: Handle, z: Zone, at: (i32, i32)) {
    with_app(h, |a| a.hide_preview());
    let entries = with_app(h, |a| a.menu(z)).unwrap_or_default();
    let mut actions = vec![];
    let items = build_menu(entries, &mut actions);
    let Some(look) = with_app(h, |a| a.look_of_menus()) else { return };
    menu::open(h, at, items, look, move |i| {
        if let Some(a) = actions.get(i) {
            post_to(h, Event::Action(*a));
        }
    });
}
/// A key that is not a shortcut, while the interface has the keyboard.
fn interface_key(h: Handle, k: KeyCode) -> bool {
    let (ctrl, _, shift) = HELD.get();
    if let Some(z) = with_app(h, |a| a.focus).flatten() {
        if k == VK_APPS || k == VK_F10 && shift {
            if let Some(a) = with_app(h, |a| a.zone_rect(z)).flatten() {
                let ((left, top), k) = (x11::origin(h), scale(h));
                let x = turned(h, ((a.left + 12.0) * k) as i32);
                open_menu(h, z, (left + x, top + (a.bottom * k) as i32));
            }
            return true;
        }
        if (k == VK_RETURN || k == VK_SPACE) && !ctrl {
            press(h, z);
            return true;
        }
    }
    with_app(h, |a| a.focus_key(k.0, ctrl, shift)) == Some(true)
}
fn key_pressed(e: &KeyPressEvent, keyboard: &mut Keyboard) {
    let Some(main) = x11::window_of_keys(e.event).or(Some(Handle(e.event)).filter(|h| part(*h) == Some(Part::Main)))
    else {
        return;
    };
    let digit = keyboard.digit(e);
    let (sym, text) = keyboard.key(e);
    let (ctrl, alt, shift) = HELD.get();
    // On some keyboards the row of digits needs Shift, but its keys keep their numbers.
    let k = digit.map_or(keys::of_symbol(sym), |d| KeyCode(0x30 + d as u16));
    let active = ACTIVE.get();
    match part(active).filter(|_| x11::top(active) == main) {
        Some(Part::Bar) => return edit_key(active, k, &text),
        Some(Part::Popover) => return post_to(active, Event::PopoverKey(k.0)),
        _ => {}
    }
    if let Some(a) = shortcuts::pressed(ctrl, alt, shift, k.0 as u32) {
        return post_to(main, Event::Action(a));
    }
    if k.0 != 0 {
        interface_key(main, k);
    }
}

/// Whether this press follows another one at the same place.
fn is_double(x: i32, y: i32) -> bool {
    let near = |(at, a, b): (Instant, i32, i32)| {
        at.elapsed() < Duration::from_millis(400) && (a - x).abs() < 6 && (b - y).abs() < 6
    };
    let double = LAST_PRESS.get().is_some_and(near);
    LAST_PRESS.set((!double).then(|| (Instant::now(), x, y)));
    double
}
fn button_pressed(e: &ButtonPressEvent) {
    let (h, at, on_screen) =
        (Handle(e.event), (e.event_x as i32, e.event_y as i32), (e.root_x as i32, e.root_y as i32));
    if let Some((main, edge)) = x11::edge(e.event) {
        activate(main);
        settle();
        if e.detail == 1 {
            x11::drag(main, e, Some(edge));
        }
        return;
    }
    if (4..=7).contains(&e.detail) {
        return wheel(h, e.detail, on_screen);
    }
    let Some(shown) = part(h) else {
        // A page. It gets the click after the keyboard.
        if x11::exists(h) {
            activate(holder(h));
            settle();
            keys_to_page(h);
        }
        return x11::let_click(e);
    };
    let window = if shown == Part::Glance || shown == Part::Host { x11::top(h) } else { h };
    if KEYS.get() == NOBODY {
        // The desktop has not given the keyboard yet.
        x11::activate(x11::top(h));
        take_keys(h);
    }
    activate(window);
    settle();
    match shown {
        Part::Main | Part::Glance if e.detail == 1 => {
            let main = window;
            let (x, y) = to_client(main, on_screen.0, on_screen.1);
            if with_app(main, |a| a.hit_test(x, y) == Zone::Nothing && a.is_caption(x, y)) == Some(true) {
                with_app(main, |a| a.clear_selection());
                if is_double(on_screen.0, on_screen.1) {
                    x11::toggle_maximized(main);
                } else {
                    x11::drag(main, e, None);
                }
                return;
            }
            main_pressed(main, x, y);
        }
        Part::Bar => edit_pressed(h, at, e.detail),
        _ => {}
    }
}
fn button_released(e: &ButtonReleaseEvent) {
    let (h, at, on_screen) =
        (Handle(e.event), (e.event_x as i32, e.event_y as i32), (e.root_x as i32, e.root_y as i32));
    match part(h) {
        Some(Part::Main | Part::Glance) => {
            let main = x11::top(h);
            let (x, y) = to_client(main, on_screen.0, on_screen.1);
            match e.detail {
                1 => main_released(main, x, y, on_screen),
                2 => match with_app(main, |a| a.hit_test(x, y)) {
                    Some(Zone::Tab(i) | Zone::CloseTab(i) | Zone::Sound(i)) => {
                        post_to(main, Event::Action(Action::CloseTab(i)))
                    }
                    Some(Zone::Favorite(i)) => post_to(main, Event::Action(Action::OpenFavoriteInTab(i))),
                    Some(Zone::HomeTile(i)) => post_to(main, Event::Action(Action::OpenTileInTab(i))),
                    Some(Zone::Address) => paste_selection_in(main, Action::FocusAddress),
                    Some(Zone::HomeSearch) => paste_selection_in(main, Action::FocusSearch),
                    _ => {}
                },
                3 => match with_app(main, |a| (a.hit_test(x, y), a.is_caption(x, y))) {
                    Some((Zone::Nothing, true)) => x11::system_menu(main, on_screen),
                    Some((z, _)) => open_menu(main, z, on_screen),
                    None => {}
                },
                _ => {}
            }
        }
        Some(Part::Bar) => {
            let was_in =
                edit_of(h).is_some_and(|edit| with_edit(edit, |x| std::mem::take(&mut x.dragging)) == Some(true));
            if was_in {
                keep_selection(h);
            }
            if e.detail == 3 && edit_rect(h).is_some_and(|a| is_in(h, &a, at)) {
                open_edit_menu(h, on_screen);
            } else if e.detail == 1 && !was_in {
                let (x, y) = inside(h, at);
                post_to(h, Event::BarMouse(x, y, true));
            }
        }
        Some(Part::Popover) if e.detail == 1 => post_to(h, Event::PopoverMouse(inside(h, at), true)),
        _ => {}
    }
}
fn wheel(h: Handle, button: u8, (x, y): (i32, i32)) {
    if part(h) == Some(Part::Popover) && button <= 5 {
        let d = if button == 4 { 120.0 } else { -120.0 };
        return post_to(h, Event::PopoverWheel(inside(h, (x, y)), d * 0.64));
    }
    if !matches!(part(h), Some(Part::Main | Part::Glance)) {
        return;
    }
    let main = x11::top(h);
    if button <= 5 {
        let d = if button == 4 { 120.0 } else { -120.0 };
        with_app(main, |a| {
            a.hide_preview();
            a.scroll_by(d * 0.64)
        });
    } else {
        let (x, y) = to_client(main, x, y);
        let d = if button == 7 { 120.0 } else { -120.0 };
        with_app(main, |a| {
            if !a.is_far_from_tabs(x, y) {
                a.swipe(if i18n::is_rtl() { -d } else { d });
            }
        });
    }
}
fn main_pressed(h: Handle, x: f32, y: f32) {
    let (ctrl, _, shift) = HELD.get();
    with_app(h, |a| {
        a.pressed = a.hit_test(x, y);
        a.focus = None;
        a.hide_preview();
        if !matches!(a.pressed, Zone::Tab(_) | Zone::Pinned(_)) {
            a.clear_selection();
        }
        a.invalidate();
    });
    with_app(h, |a| match a.pressed {
        // Tabs activate on press, not on release.
        Zone::Tab(id) => {
            a.drag = Some((id, if a.tabs_on_top() { x } else { y }, false));
            a.press_tab(id, ctrl, shift);
        }
        Zone::Pinned(id) => a.press_tab(id, ctrl, shift),
        Zone::Edge if !a.collapsed() => a.resizing = true,
        Zone::AsideEdge => a.resizing_aside = true,
        Zone::Space(i) => a.space_drag = Some((i, x, false)),
        Zone::HomeTile(i) => a.tile_drag = Some((i, (x, y), false)),
        Zone::Splitter(i) => a.splitting = Some(i),
        _ => {}
    });
}
fn main_released(h: Handle, x: f32, y: f32, at: (i32, i32)) {
    let (ctrl, _, shift) = HELD.get();
    match with_app(h, |a| a.drag).flatten() {
        Some((id, _, true)) => match drop_target(h, at) {
            Some(target) => post(Event::MoveTab(id, target, at)),
            None => drop(with_app(h, |a| a.gather(id))),
        },
        // A click on one of the selected tabs, without moving it.
        Some(_) if !ctrl && !shift => drop(with_app(h, |a| a.clear_selection())),
        _ => {}
    }
    let pressed = with_app(h, |a| {
        let moved = a.tile_drag.take().is_some_and(|d| d.2);
        let held = a.space_drag.take().is_some_and(|d| d.2) || moved;
        let free = a.drag.take().is_none() && !held && !a.resizing && !a.resizing_aside && a.splitting.is_none();
        let z = if free { a.hit_test(x, y) } else { Zone::Nothing };
        (z, a.action_of(z))
    });
    show_drop(None, (0, 0));
    with_app(h, |a| {
        (a.drag, a.space_drag, a.tile_drag) = (None, None, None);
        (a.resizing, a.resizing_aside, a.splitting) = (false, false, None);
        a.pressed = Zone::Nothing;
        a.invalidate();
    });
    x11::set_cursor(h, "left_ptr");
    match pressed {
        Some((_, Some(action))) => post_to(h, Event::Action(action)),
        Some((z, None)) => press_window_button(h, z),
        _ => {}
    }
}
fn mouse_moved(h: Handle, at: (i32, i32), on_screen: (i32, i32), buttons: KeyButMask) {
    match part(h) {
        Some(Part::Main) => main_moved(h, on_screen),
        Some(Part::Glance) if buttons.contains(KeyButMask::BUTTON1) => main_moved(x11::top(h), on_screen),
        Some(Part::Glance) => {
            let main = x11::top(h);
            let (x, y) = to_client(main, on_screen.0, on_screen.1);
            let z = with_app(h, |a| a.hit_test(x, y));
            set_hover(h, z.unwrap_or(Zone::Nothing));
        }
        Some(Part::Bar) => {
            let over = edit_rect(h).is_some_and(|a| is_in(h, &a, at));
            x11::set_cursor(h, if over { "xterm" } else { "left_ptr" });
            let dragging = edit_of(h).is_some_and(|edit| with_edit(edit, |x| x.dragging) == Some(true));
            if dragging {
                return edit_dragged(h, at);
            }
            if !over {
                let (x, y) = inside(h, at);
                post_to(h, Event::BarMouse(x, y, false));
            }
        }
        Some(Part::Popover) => post_to(h, Event::PopoverMouse(inside(h, at), false)),
        _ => {}
    }
}
fn main_moved(h: Handle, at: (i32, i32)) {
    let (x, y) = to_client(h, at.0, at.1);
    let z = with_app(h, |a| {
        a.look_at(x, y);
        if a.resizing {
            a.resize_sidebar(x);
        }
        if a.resizing_aside {
            a.resize_aside(x);
        }
        if let Some(i) = a.splitting {
            a.move_splitter(i, x, y);
        }
        a.drag_space(x, y);
        a.drag_tile(x, y);
        if let Some((id, start, moved)) = a.drag {
            let at = if a.tabs_on_top() { x } else { y };
            if moved || (at - start).abs() > 6.0 {
                a.drag = Some((id, start, true));
                a.drag_tab(id, at);
            }
        }
        a.hit_test(x, y)
    });
    set_hover(h, z.unwrap_or(Zone::Nothing));
    let mut cursor = "left_ptr";
    if with_app(h, |a| a.drag.is_some_and(|d| d.2)) == Some(true) {
        let target = drop_target(h, at);
        show_drop(target.flatten(), at);
        if target.is_some() {
            cursor = "fleur";
        }
    } else if let Some(Some(sideways)) = with_app(h, |a| a.resizes_sideways()) {
        cursor = if sideways { "col-resize" } else { "row-resize" };
    }
    x11::set_cursor(h, cursor);
}

// The text field of the bar
struct Edit {
    field: Field,
    /// Color of the text, of the hint, and of what is selected.
    colors: [Color; 3],
    placeholder: String,
    area: R,
    /// Last change, after which the caret shows.
    since: Instant,
    /// The mouse selects.
    dragging: bool,
}
fn new_edit() -> Handle {
    // Numbers that X never gives.
    static NUMBER: AtomicU64 = AtomicU64::new(0xf000_0000);
    let h = Handle(NUMBER.fetch_add(1, Ordering::Relaxed) as u32);
    let clear = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let e = Edit {
        field: Field::default(),
        colors: [clear; 3],
        placeholder: String::new(),
        area: R::default(),
        since: Instant::now(),
        dragging: false,
    };
    EDITS.with_borrow_mut(|v| v.insert(h, e));
    h
}
fn with_edit<T>(h: Handle, f: impl FnOnce(&mut Edit) -> T) -> Option<T> {
    EDITS.with_borrow_mut(|v| v.get_mut(&h).map(f))
}
/// The field of this bar.
fn edit_of(bar: Handle) -> Option<Handle> {
    APPS.with(|v| v.try_borrow().ok()?.iter().find(|a| a.bar_hwnd == bar).map(|a| a.edit))
}
fn edit_rect(bar: Handle) -> Option<R> {
    with_edit(edit_of(bar)?, |e| e.area)
}
fn is_in(bar: Handle, a: &R, at: (i32, i32)) -> bool {
    let (x, y) = inside(bar, at);
    // A little more than the text, which is easier to reach.
    contains(&R { top: a.top - 6.0, bottom: a.bottom + 6.0, ..*a }, x, y)
}
/// The caret stays on screen for a moment after each change.
fn blink(bar: Handle) {
    if let Some(edit) = edit_of(bar) {
        with_edit(edit, |e| e.since = Instant::now());
    }
    set_timer(bar, CARET_TIMER, BLINK);
    x11::redraw(bar);
}
/// The text of a field was changed by the user or by Lys.
fn edited(bar: Handle) {
    post_to(bar, Event::BarInput);
    blink(bar);
}
pub fn text(h: Handle) -> String {
    with_edit(h, |e| e.field.text.clone()).unwrap_or_default()
}
/// Left end of the text, in the units of the interface.
fn text_left(d: &Painter, e: &Edit, a: &R) -> f32 {
    let width = d.measure(&e.field.text, &d.text);
    let room = a.right - a.left;
    let end = if i18n::is_rtl() { (room - width - 1.0).max(0.0) } else { 0.0 };
    a.left + end - e.field.scroll
}
/// Paints the field over the bar that holds it. `is_active` shows the caret.
pub fn paint_edit(h: Handle, tl: &Canvas, d: &Painter, is_active: bool) {
    EDITS.with_borrow_mut(|v| {
        let Some(e) = v.get_mut(&h) else { return };
        tl.unturned(e.area, |a| {
            let room = a.right - a.left;
            let (caret, width) = (d.caret(&e.field.text, &d.text, e.field.caret), d.measure(&e.field.text, &d.text));
            // The caret stays in sight, and no room is lost on the right.
            let most = (width + 2.0 - room).max(0.0);
            e.field.scroll = e.field.scroll.min(caret).max(caret + 2.0 - room).clamp(0.0, most);
            let left = text_left(d, e, &a);
            tl.clip(Some(R { left: a.left - 1.0, right: a.right + 1.0, ..a }));
            let line = |x: f32, right: f32| R { left: x, right, ..a };
            if e.field.text.is_empty() {
                tl.text(&e.placeholder, a, &d.text, e.colors[1]);
            }
            let (from, to) = e.field.range();
            if from != to {
                let (x, y) = (d.caret(&e.field.text, &d.text, from), d.caret(&e.field.text, &d.text, to));
                let light = Color { a: 0.35, ..e.colors[2] };
                tl.fill(line(left + x.min(y), left + x.max(y)), 2.0, light);
            }
            tl.text(&e.field.text, line(left, left + width + 1.0), &d.text, e.colors[0]);
            let is_on = e.since.elapsed().as_millis() / BLINK as u128 % 2 == 0;
            if is_active && is_on {
                let x = (left + caret).round();
                tl.fill(R { left: x, right: x + 1.0, top: a.top + 1.0, bottom: a.bottom - 1.0 }, 0.0, e.colors[0]);
            }
            tl.clip(None);
        });
    });
}
/// The place in the text under the mouse.
fn edit_at(bar: Handle, (x, _): (i32, i32)) -> Option<(Handle, usize)> {
    let (edit, d) = (edit_of(bar)?, PAINTER.with_borrow(Clone::clone)?);
    let k = scale(bar);
    let at = with_edit(edit, |e| {
        // As on the screen, where the field has changed side.
        let width = client_width(bar) as f32 / k;
        let a = if i18n::is_rtl() {
            R { left: width - e.area.right, right: width - e.area.left, ..e.area }
        } else {
            e.area
        };
        d.place_in(&e.field.text, &d.text, x as f32 / k - text_left(&d, e, &a))
    })?;
    Some((edit, at))
}
fn edit_pressed(bar: Handle, at: (i32, i32), button: u8) {
    if !edit_rect(bar).is_some_and(|a| is_in(bar, &a, at)) {
        return;
    }
    let Some((edit, place)) = edit_at(bar, at) else { return };
    let double = button == 1 && is_double(at.0, at.1);
    let pasted = if button == 2 { selected_text() } else { None };
    with_edit(edit, |e| {
        let (from, to) = e.field.range();
        // The whole address, selected when the field opens, is replaced.
        if button == 2 && (from, to) != (0, e.field.text.len()) {
            e.field.go(place, false);
        }
        if double {
            e.field.select_word(place);
        } else if button == 1 {
            e.field.go(place, is_shift_held());
            e.dragging = true;
        } else if button == 3 && (place < from || place > to) {
            e.field.go(place, false);
        }
    });
    if double {
        keep_selection(bar);
    }
    match pasted {
        Some(text) => write_edit(bar, edit, &text),
        None => blink(bar),
    }
}
/// What the user selects in a field can be pasted with the middle button.
fn keep_selection(bar: Handle) {
    let text = edit_of(bar).and_then(|edit| with_edit(edit, |e| e.field.selected().to_string()));
    if let Some(text) = text.filter(|t| !t.is_empty()) {
        x11::select_text(x11::top(bar), &text);
    }
}
/// Opens the field with this action, and writes the last selected text in it.
fn paste_selection_in(main: Handle, open: Action) {
    let Some(text) = selected_text() else { return };
    let bar = with_app(main, |a| {
        a.handle(Event::Action(open));
        (a.bar_hwnd, a.edit)
    });
    if let Some((bar, edit)) = bar.filter(|b| x11::is_shown(b.0)) {
        write_edit(bar, edit, &text);
    }
}
fn edit_dragged(bar: Handle, at: (i32, i32)) {
    if let Some((edit, place)) = edit_at(bar, at) {
        with_edit(edit, |e| e.field.go(place, true));
        blink(bar);
    }
}
fn edit_key(bar: Handle, k: KeyCode, text: &str) {
    let (ctrl, alt, shift) = HELD.get();
    if matches!(k, VK_TAB | VK_RETURN | VK_ESCAPE | VK_UP | VK_DOWN) {
        return post_to(bar, Event::BarKey(k.0));
    }
    let Some(edit) = edit_of(bar) else { return };
    let before = with_edit(edit, |e| e.field.range());
    let letter = if ctrl && !alt { k.0 as u8 as char } else { ' ' };
    match k {
        _ if letter == 'A' => select_all(edit),
        _ if letter == 'C' || ctrl && k == VK_INSERT => copy_edit(bar, edit, false),
        _ if letter == 'X' || shift && k == VK_DELETE => copy_edit(bar, edit, true),
        _ if letter == 'V' || shift && k == VK_INSERT => paste_edit(bar, edit),
        _ if letter == 'Z' => {
            if with_edit(edit, |e| e.field.undo()) == Some(true) {
                edited(bar);
            }
        }
        VK_LEFT | VK_RIGHT => {
            let forward = (k == VK_RIGHT) != i18n::is_rtl();
            with_edit(edit, |e| e.field.step(forward, ctrl, shift));
        }
        VK_HOME => drop(with_edit(edit, |e| e.field.go(0, shift))),
        VK_END => drop(with_edit(edit, |e| e.field.go(e.field.text.len(), shift))),
        VK_BACK | VK_DELETE => {
            with_edit(edit, |e| e.field.delete(k == VK_DELETE, ctrl));
            edited(bar);
        }
        _ if !text.is_empty() && (!ctrl || alt) && !text.starts_with(char::is_control) => {
            with_edit(edit, |e| e.field.insert(text));
            edited(bar);
        }
        _ => {}
    }
    if with_edit(edit, |e| e.field.range()) != before {
        keep_selection(bar);
    }
    blink(bar);
}
fn copy_edit(bar: Handle, edit: Handle, cut: bool) {
    let selected = with_edit(edit, |e| e.field.selected().to_string()).filter(|s| !s.is_empty());
    let Some(text) = selected else { return };
    copy_text(bar, &text);
    if cut {
        with_edit(edit, |e| e.field.delete(true, false));
        edited(bar);
    }
}
fn paste_edit(bar: Handle, edit: Handle) {
    if let Some(text) = copied_text() {
        write_edit(bar, edit, &text);
    }
}
fn write_edit(bar: Handle, edit: Handle, text: &str) {
    with_edit(edit, |e| e.field.insert(text));
    edited(bar);
}
pub fn show_bar(a: &mut App, text: &str, ink: Color, muted: Color, accent: Color) {
    let placeholder = a.placeholder();
    with_edit(a.edit, |e| {
        e.field = Field::new(text);
        (e.colors, e.placeholder) = ([ink, muted, accent], placeholder);
    });
    resize_bar(a);
    x11::show(a.bar_hwnd, true);
    activate(a.bar_hwnd);
    post_to(a.bar_hwnd, Event::BarInput);
}
pub fn is_caret_at_end(edit: Handle) -> bool {
    with_edit(edit, |e| e.field.range() == (e.field.text.len(), e.field.text.len())) == Some(true)
}
/// Adds text at the end of a field and selects it, so that the next key replaces it.
pub fn write_after(edit: Handle, text: &str) {
    with_edit(edit, |e| {
        let n = e.field.text.len();
        e.field.text.push_str(text);
        (e.field.anchor, e.field.caret) = (n, e.field.text.len());
    });
    let bar = APPS.with(|v| v.try_borrow().ok()?.iter().find(|a| a.edit == edit).map(|a| a.bar_hwnd));
    if let Some(bar) = bar {
        post_to(bar, Event::BarInput);
    }
}
pub fn select_all(edit: Handle) {
    with_edit(edit, |e| e.field.select_all());
}
/// Menu of the address field. No `App` may be borrowed.
fn open_edit_menu(bar: Handle, at: (i32, i32)) {
    let Some(edit) = edit_of(bar) else { return };
    let (selected, filled) =
        with_edit(edit, |e| (!e.field.selected().is_empty(), !e.field.text.is_empty())).unwrap_or_default();
    let go = with_app(bar, |a| a.paste_name()).flatten();
    let item = |name: &str, on| Item::Command(i18n::t(name), on);
    let mut items = vec![item("cut", selected), item("copy", selected), item("paste", go.is_some())];
    let has_go = go.is_some();
    items.extend(go.map(|text| Item::Command(text, true)));
    items.extend([Item::Line, item("select_all", filled)]);
    let Some(look) = with_app(bar, |a| a.look_of_menus()) else { return };
    menu::open(bar, at, items, look, move |i| {
        match i {
            0 => copy_edit(bar, edit, true),
            1 => copy_edit(bar, edit, false),
            2 => paste_edit(bar, edit),
            3 if has_go => post_to(bar, Event::Action(Action::PasteAndGo)),
            _ => select_all(edit),
        }
        blink(bar);
    });
}

// Helpers used by `App`
pub fn set_title(h: Handle, s: &str, private: bool) {
    let name = if private { format!("{APP_NAME} ({})", i18n::t("private_window")) } else { APP_NAME.to_string() };
    let s = if s.is_empty() { name } else { format!("{s} - {name}") };
    x11::set_title(h, &s);
}
/// Shows a message when Lys has no window for it.
pub fn show_error(s: &str) {
    eprintln!("{APP_NAME}: {s}");
    let shown = |program: &str, args: &[&str]| std::process::Command::new(program).args(args).spawn().is_ok();
    let _ = shown("zenity", &["--error", "--title", APP_NAME, "--no-markup", "--text", s])
        || shown("kdialog", &["--title", APP_NAME, "--error", s]);
}
/// Lets the wallpaper show through the parts of the window that are not opaque, blurred when the desktop can.
pub fn set_glass(h: Handle, on: bool, _dark: bool) {
    x11::blur(h, on);
}
pub fn system_uses_dark() -> bool {
    desktop::look().dark
}
/// Picks the white or the dark logo, whichever is readable on the desktop.
fn update_icon(h: Handle) {
    let logo: &[u8] = if system_uses_dark() {
        include_bytes!("../../assets/lys.png")
    } else {
        include_bytes!("../../assets/lys-dark.png")
    };
    if with_app(h, |a| a.kind()) != Some(Kind::Small) {
        if let Ok(pictures) = draw::window_icons(logo) {
            x11::set_icon(h, &pictures);
        }
    }
}
pub fn full_screen(h: Handle, on: bool) {
    x11::full_screen(h, on);
}

/// Tests write down what would reach the real screen, as their hidden desktop does not hold it back.
#[cfg(debug_assertions)]
pub fn is_test(what: &str, path: &str) -> bool {
    use std::io::Write;
    let Some(log) = std::env::var_os("LYS_TEST_OUTSIDE") else { return false };
    let file = std::fs::OpenOptions::new().create(true).append(true).open(log);
    file.is_ok_and(|mut f| writeln!(f, "{what} {path}").is_ok())
}
#[cfg(not(debug_assertions))]
pub fn is_test(_: &str, _: &str) -> bool {
    false
}
/// Posts `DownloadCheck` a little later.
pub fn check_download(id: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(4));
        done(Done::DownloadCheck(id));
    });
}
/// Posts `DownloadKept`.
pub fn give_back_file(id: u64, path: String, url: String) {
    std::thread::spawn(move || done(Done::DownloadKept(id, store::give_back_file(&path, &url))));
}
/// Called from the thread that listens to the desktop.
pub fn download_clicked(path: String, open: bool) {
    done(Done::DownloadClicked(path, open));
}

/// The user may have chosen another default browser.
pub fn default_changed() {
    done(Done::Default);
}
/// Opens a downloaded file with its default app. Returns false if it is gone.
pub fn open_file(path: &str) -> bool {
    if !Path::new(path).is_file() {
        return false;
    }
    is_test("open", path) || desktop::open(path)
}

/// Reads another browser on its own thread, then posts `Imported`.
pub fn import(id: u64, source: Source, choice: Choice, other: String) {
    std::thread::spawn(move || done(Done::Imported(id, import::read(&source, choice, &other))));
}

/// Downloads an extension on its own thread, then posts `ExtensionReceived`.
pub fn download_extension(tab: u64, id: String, engine: String, language: String) {
    std::thread::spawn(move || done(Done::ExtensionReceived(tab, extensions::download(&id, &engine, &language))));
}
/// Copies the extension in this folder, then posts `ExtensionLoaded`.
pub fn load_extension(tab: u64, folder: String, language: String) {
    std::thread::spawn(move || {
        done(Done::ExtensionLoaded(tab, extensions::take_folder(std::path::Path::new(&folder), &language)))
    });
}
/// Downloads the icon of a site to install, then posts `SiteIcon`.
pub fn get_site_icon(
    tab: u64,
    url: String,
    name: String,
    page: serde_json::Value,
    manifest: (String, serde_json::Value),
) {
    std::thread::spawn(move || {
        done(Done::SiteIcon(tab, url, name, sharing::site_icon(&page, &manifest.0, &manifest.1)))
    });
}
/// Looks for what a translation still needs, or downloads it, then posts `LanguageStep`.
pub fn get_language(tab: u64, from: String, to: String, files: Option<Vec<translate::Missing>>) {
    std::thread::spawn(move || {
        let tell = |step| done(Done::Language(tab, from.clone(), to.clone(), step));
        let mut shown = 0.0;
        tell(match files {
            None => translate::missing(&from, &to),
            Some(files) => translate::fetch(&files, |part| {
                if part - shown > 0.01 {
                    shown = part;
                    tell(translate::Step::Received(part));
                }
            }),
        });
    });
}
/// Makes the small copy of a page's picture, then posts `PreviewTaken`.
pub fn shrink_picture(tab: u64, picture: Vec<u8>, behind: u32) {
    std::thread::spawn(move || {
        if let Ok(v) = draw::fill_behind(picture, behind).and_then(|p| draw::shrink(&p, app::PICTURE_WIDTH)) {
            done(Done::Picture(tab, v));
        }
    });
}
/// Reads the feed of a live folder, then posts `FeedRead`.
pub fn read_feed(folder: u64, url: String) {
    std::thread::spawn(move || {
        done(Done::Feed(folder, feeds::read(&url)));
    });
}
/// Asks a search engine what these words could become, then posts `Suggested` with the whole text of the field.
/// Waits for a short pause, so that quick typing only sends one request.
pub fn ask_suggestions(engine: SearchEngine, words: String, text: String) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        if LAST.load(Ordering::Relaxed) != number {
            return;
        }
        done(Done::Suggested(text, links::suggestions(&engine, &words)));
    });
}
/// Opens a PDF file on its own thread, which posts `PdfAnswered`.
pub fn open_pdf(tab: u64, bytes: Vec<u8>) -> std::sync::mpsc::Sender<pdf::Job> {
    pdf::open(bytes, move |x| done(Done::Pdf(tab, x)))
}

/// Asks the user to prove who they are, then posts `Verified`.
pub fn verify_user(_: Handle, id: u64, _reason: String) {
    std::thread::spawn(move || {
        // Tests cannot answer the real question.
        #[cfg(debug_assertions)]
        if let Ok(answer) = std::env::var("LYS_TEST_HELLO") {
            return done(Done::Verified(id, (answer != "none").then_some(answer == "yes")));
        }
        done(Done::Verified(id, bus::verify()));
    });
}
/// Copies a password, and asks the clipboard managers not to keep it.
pub fn copy_secret(h: Handle, text: &str) -> Outcome {
    x11::copy_text(x11::top(h), text, true);
    Ok(())
}
pub fn copy_text(h: Handle, text: &str) {
    x11::copy_text(x11::top(h), text, false);
}
pub fn copy_picture(h: Handle, png: &[u8]) -> Outcome {
    x11::copy_picture(x11::top(h), png);
    Ok(())
}
/// Copied text on one line, if there is any.
pub fn copied_text() -> Option<String> {
    one_line(x11::copied_text(FRONT.get())?)
}
/// The same with the last text selected anywhere.
fn selected_text() -> Option<String> {
    one_line(x11::selected_text(FRONT.get())?)
}
fn one_line(text: String) -> Option<String> {
    let text: String = text.chars().take(8000).collect();
    Some(text.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty())
}

// Files
enum Wanted {
    Folder,
    /// Name of the files, then their patterns.
    File(&'static str, Vec<&'static str>),
    /// Usual name, and folder.
    Save(String, String),
}
/// Shows a dialog of the desktop on another thread, which calls `then` there.
fn pick(h: Handle, wanted: Wanted, then: impl FnOnce(Option<String>) + Send + 'static) {
    let title = match wanted {
        Wanted::Save(..) => i18n::t("save_as"),
        _ => APP_NAME.into(),
    };
    std::thread::spawn(move || {
        let ask = match &wanted {
            Wanted::Folder => Ask::Folder,
            Wanted::File(name, patterns) => Ask::File(name, patterns),
            Wanted::Save(name, folder) => Ask::Save(name, folder),
        };
        then(bus::choose(h.0, &title, &ask).unwrap_or_else(|_| older_dialog(&title, &ask)));
    });
}
/// For the desktops without portals.
fn older_dialog(title: &str, ask: &Ask) -> Option<String> {
    let mut c = std::process::Command::new("zenity");
    c.args(["--file-selection", "--title", title]);
    match ask {
        Ask::Folder => drop(c.arg("--directory")),
        Ask::File(name, patterns) => drop(c.arg(format!("--file-filter={name} | {}", patterns.join(" ")))),
        Ask::Save(name, folder) => drop(c.arg("--save").arg(format!("--filename={folder}/{name}"))),
    }
    let out = match (c.output(), ask) {
        (Ok(o), _) => Some(o).filter(|o| o.status.success())?,
        // Nothing can ask, so the file goes to its usual place rather than nowhere.
        (Err(_), Ask::Save(name, folder)) => return Some(format!("{folder}/{name}")),
        _ => return None,
    };
    Some(String::from_utf8(out.stdout).ok()?.trim_end().to_string()).filter(|p| !p.is_empty())
}
/// Asks for the picture of the new tab page and keeps a copy, then posts `HomePicture`.
pub fn pick_home_picture(h: Handle) {
    post_message(h, Note::PickPicture);
}

fn copy_home_picture(tab: u64, path: String) {
    std::thread::spawn(move || {
        let small = std::fs::read(path).ok().and_then(|v| draw::shrink(&v, app::HOME_PICTURE_WIDTH).ok());
        let to = store::profile_dir().join(store::HOME_PICTURE);
        done(Done::HomePicture(tab, small.is_some_and(|v| std::fs::write(to, v).is_ok())));
    });
}

/// Posts `FolderPicked` once the user has chosen.
pub fn pick_folder(h: Handle) {
    pick(h, Wanted::Folder, move |p| p.into_iter().for_each(|p| done(Done::Folder(h, p))));
}
/// Posts `ExtensionPicked` once the user has chosen.
pub fn pick_extension(h: Handle) {
    pick(h, Wanted::Folder, move |p| p.into_iter().for_each(|p| done(Done::Extension(h, p))));
}
/// Posts `PasswordsPicked` once the user has chosen a file.
pub fn pick_passwords(h: Handle) {
    pick(h, Wanted::File("CSV", vec!["*.csv"]), move |p| p.into_iter().for_each(|p| done(Done::Passwords(h, p))));
}
thread_local! {
    static ASKED: RefCell<VecDeque<(Handle, u64, engine::AskedDownload)>> = const { RefCell::new(VecDeque::new()) };
    /// The download whose dialog is on screen.
    static ASKING: RefCell<Option<engine::AskedDownload>> = const { RefCell::new(None) };
    /// Where the last file went.
    static LAST_FOLDER: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
}
/// Asks where a file goes, then posts `DownloadStarted` or `DownloadRefused`.
pub fn ask_download(h: Handle, tab: u64, asked: engine::AskedDownload) {
    ASKED.with_borrow_mut(|v| v.push_back((h, tab, asked)));
    post_message(h, Note::AskDownload);
}
/// One dialog at a time.
fn answer_downloads() {
    if ASKING.with_borrow(|a| a.is_some()) {
        return;
    }
    let Some((h, tab, asked)) = ASKED.with_borrow_mut(|v| v.pop_front()) else { return };
    let name = asked.usual.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let last = LAST_FOLDER.with_borrow(|f| f.clone()).filter(|f| f.is_dir());
    let folder = last.or_else(|| asked.usual.parent().map(Into::into)).unwrap_or_default();
    ASKING.set(Some(asked));
    let folder = folder.to_string_lossy().into_owned();
    pick(h, Wanted::Save(name, folder), move |p| done(Done::Place(tab, p)));
}
fn place_chosen(tab: u64, path: Option<String>) {
    if let Some(path) = &path {
        LAST_FOLDER.set(Path::new(path).parent().map(Into::into));
    }
    if let Some(asked) = ASKING.take() {
        post(match asked.answer(path.as_deref()) {
            Some(o) => Event::DownloadStarted(tab, o),
            None => Event::DownloadRefused(tab),
        });
    }
    answer_downloads();
}
/// The Downloads folder of the user, where files go unless the user picks another one.
pub fn downloads_folder() -> String {
    let text = std::fs::read_to_string(place::config_folder().join("user-dirs.dirs")).unwrap_or_default();
    let chosen = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=")).map(|p| p.trim_matches('"'));
    let home = place::home();
    let path = match chosen.map(|p| p.strip_prefix("$HOME").ok_or(p)) {
        Some(Ok(p)) => home.join(p.trim_start_matches('/')),
        Some(Err(p)) => p.into(),
        None => home.join("Downloads"),
    };
    let _ = std::fs::create_dir_all(&path);
    path.to_string_lossy().into()
}
pub fn open_folder(path: &str) {
    if Path::new(path).is_dir() {
        let _ = is_test("folder", path) || desktop::open(path);
    }
}
pub fn show_in_folder(path: &str) {
    let path = Path::new(path);
    let uri = url::Url::from_file_path(path).ok().filter(|_| path.is_file());
    if uri.is_some_and(|u| is_test("show", u.as_str()) || bus::show_file(u.as_str())) {
        return;
    }
    if let Some(folder) = path.parent() {
        open_folder(&folder.to_string_lossy());
    }
}

/// Place on the screen, in pixels.
fn to_screen(a: &App, b: &R) -> Rect {
    let k = a.dpi / 96.0;
    let px = |v: f32| (v * k).round() as i32;
    let left = if i18n::is_rtl() { client_width(a.hwnd) - px(b.right) } else { px(b.left) };
    let (x, y) = x11::origin(a.hwnd);
    let (x, y) = (x + left, y + px(b.top));
    Rect { left: x, top: y, right: x + px(b.right - b.left), bottom: y + px(b.bottom - b.top) }
}
fn place_over(h: Handle, at: Rect) {
    let before = x11::size(h);
    x11::place(h, at, true);
    if before != x11::size(h) {
        x11::round_corners(h);
    }
    x11::redraw(h);
}
pub fn resize_bar(a: &mut App) {
    let b = a.bar_rect();
    // Room for the count and the buttons of a search.
    let side = if a.is_searching_page() { 200.0 } else { 51.0 };
    let (left, top) = (39.0, (BAR_HEAD - 20.0) / 2.0);
    let area = R { left, top, right: left + b.right - b.left - side, bottom: top + 20.0 };
    with_edit(a.edit, |e| e.area = area);
    place_over(a.bar_hwnd, to_screen(a, &b));
    if let Some(t) = &a.bar_canvas {
        t.fit();
    }
}
pub fn place_popover(a: &App, b: R) {
    place_over(a.popover_hwnd, to_screen(a, &b));
    if let Some(t) = &a.popover_canvas {
        t.fit();
    }
}
/// Returns the size in pixels.
pub fn place_panel(a: &App, b: R) -> (i32, i32) {
    let at = to_screen(a, &b);
    x11::place(a.panel_hwnd, at, true);
    let size = (at.right - at.left, at.bottom - at.top);
    // Its page covers the corners.
    x11::shape(a.panel_hwnd, Some(x11::rounded(size.0, size.1, (8.0 * x11::scale()) as i32)));
    size
}
pub fn show_panel(h: Handle) {
    x11::show(h, true);
    activate(h);
}
pub fn place_preview(a: &App, b: R) {
    place_over(a.preview_hwnd, to_screen(a, &b));
}
/// Shows a window that leaves the keyboard where it is.
pub fn show_quietly(h: Handle) {
    x11::show(h, true);
}
pub fn show_popover(a: &App) {
    x11::show(a.popover_hwnd, true);
    activate(a.popover_hwnd);
}
pub fn repaint(h: Handle) {
    x11::redraw(h);
}
/// A window that does not take the mouse leaves it to its parent.
pub fn enable(h: Handle, on: bool) {
    x11::enable(h, on);
}
pub fn is_maximized(h: Handle) -> bool {
    x11::is_maximized(h)
}
/// A point of a window, in pixels, as a place in another one.
pub fn to_window(from: Handle, to: Handle, (x, y): (i32, i32)) -> (f32, f32) {
    let (left, top) = x11::origin(from);
    to_client(to, left + x, top + y)
}
/// Closes a window once `App` is free again.
pub fn close_soon(h: Handle) {
    post_message(h, Note::Close);
}
pub fn hide(h: Handle) {
    x11::show(h, false);
    if ACTIVE.get() == h {
        activate(x11::top(h));
    }
}
