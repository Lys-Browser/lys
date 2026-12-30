//! Win32 windows and message loop.
use crate::{
    accessibility, account,
    app::{
        self, Action, App, BAR_HEAD, Data, Event, Kind, LinkPlace, MenuEntry, Tab, Target, Windows, Zone, post,
        post_for, post_to,
    },
    backup,
    blocker::{self, BLOCKER},
    census, desktop,
    draw::{self, Painter, R},
    engine, engine_files,
    extensions::{self, Pending},
    feeds::{self, Feed},
    i18n,
    import::{self, Choice, Imported, Source},
    links, notifications, pdf,
    place::QUIT,
    profiles, sharing,
    store::{self, SavedWindow, SearchEngine, Session},
    sync, taskbar, translate, updates,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::c_void,
    path::Path,
    rc::Rc,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability},
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            },
            DataExchange::{
                COPYDATASTRUCT, CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_UNICODETEXT},
            Registry::*,
            Threading::{CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
            WinRT::IUserConsentVerifierInterop,
        },
        UI::{
            Controls::*,
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::{
                Common::COMDLG_FILTERSPEC, FOLDERID_Downloads, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
                FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, KF_FLAG_DEFAULT,
                SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
                SetCurrentProcessExplicitAppUserModelID, ShellExecuteW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, factory, w},
};
use windows_future::IAsyncOperation;

pub const APP_NAME: &str = "Lys";
const WM_EVENTS: u32 = WM_APP + 1;
const WM_RELAYOUT: u32 = WM_APP + 2;
const WM_FILTERS: u32 = WM_APP + 3;
const WM_PICK_FOLDER: u32 = WM_APP + 4;
const WM_PICK_PASSWORDS: u32 = WM_APP + 5;
const WM_DONE: u32 = WM_APP + 6;
const WM_ANNOUNCE: u32 = WM_APP + 7;
/// Windows can now ask about the pin in the taskbar.
const WM_PIN: u32 = WM_APP + 8;
const WM_PICK_PICTURE: u32 = WM_APP + 30;
const WM_ASK_DOWNLOAD: u32 = WM_APP + 31;
/// Closes the window, or all of them with a first parameter, without asking about the downloads.
const WM_LEAVE: u32 = WM_APP + 32;
const WM_PICK_EXTENSION: u32 = WM_APP + 33;
/// Timers of a main window.
pub const PREVIEW_TIMER: usize = 2;
pub const RECENT_TIMER: usize = 3;
/// Looks at the mouse while a hidden bar is on screen.
pub const PEEK_TIMER: usize = 4;
/// Looks for the mouse at the edges while a bar hides.
pub const EDGE_TIMER: usize = 5;

/// Requests from a second launch, in `COPYDATASTRUCT::dwData`.
const OPEN_URL: usize = 1;
const SHOW: usize = 3;
const NEW_WINDOW: usize = 4;
const PRIVATE_WINDOW: usize = 5;
const OPEN_APP: usize = 6;

thread_local! {
    static APPS: RefCell<Vec<App>> = const { RefCell::new(vec![]) };
    static DATA: RefCell<Data> = RefCell::default();
    static PAINTER: RefCell<Option<Rc<Painter>>> = const { RefCell::new(None) };
    /// Last main window that was active.
    static FRONT: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Where full screen windows go back to.
    static PLACEMENTS: RefCell<HashMap<isize, WINDOWPLACEMENT>> = RefCell::default();
    static EDIT_COLORS: Cell<(u32, u32, isize)> = const { Cell::new((0, 0, 0)) };
    static EDIT_PROC: Cell<isize> = const { Cell::new(0) };
    static TEXT_SCALE: Cell<f32> = const { Cell::new(1.0) };
}
/// Hidden window that receives what does not belong to a visible one.
static HUB: AtomicIsize = AtomicIsize::new(0);
static FILTERS: Mutex<Option<blocker::Rules>> = Mutex::new(None);
/// Results of work done on other threads.
static DONE: Mutex<Vec<Done>> = Mutex::new(vec![]);
enum Done {
    Imported(u64, Imported),
    Verified(u64, Option<bool>),
    ExtensionReceived(u64, std::result::Result<Pending, &'static str>),
    ExtensionLoaded(u64, std::result::Result<Pending, &'static str>),
    SiteIcon(u64, String, String, Vec<Vec<u8>>),
    Notification {
        tab: u64,
        id: u64,
        clicked: bool,
    },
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
    /// The processes of the engine have all exited.
    EngineGone,
}
fn done(x: Done) {
    if let Ok(mut v) = DONE.lock() {
        v.push(x);
    }
    post_message(hub(), WM_DONE);
}

fn hub() -> HWND {
    HWND(HUB.load(Ordering::Relaxed) as *mut c_void)
}
fn post_message(h: HWND, m: u32) {
    unsafe {
        let _ = PostMessageW(Some(h), m, WPARAM(0), LPARAM(0));
    }
}
pub fn wake_ui() {
    post_message(hub(), WM_EVENTS);
}
/// Runs `f` on the window that owns `h`, then updates the others if it changed something they share.
/// Returns `None` when Windows re-enters a window procedure while an `App` is already borrowed.
pub fn with_app<T>(h: HWND, f: impl FnOnce(&mut App) -> T) -> Option<T> {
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
fn windows() -> Vec<(HWND, Kind)> {
    APPS.with(|a| a.try_borrow().map(|a| a.iter().map(|a| (a.hwnd, a.kind())).collect()).unwrap_or_default())
}
/// Last window used, of any kind.
fn front() -> Option<HWND> {
    let v = windows();
    v.iter().find(|w| w.0 == FRONT.get()).or(v.last()).map(|w| w.0)
}
fn front_normal() -> Option<HWND> {
    let v: Vec<_> = windows().into_iter().filter(|w| w.1 == Kind::Normal).collect();
    v.iter().find(|w| w.0 == FRONT.get()).or(v.last()).map(|w| w.0)
}
pub fn is_visible(h: HWND) -> bool {
    unsafe { IsWindowVisible(h).as_bool() }
}
pub fn is_front(h: HWND) -> bool {
    FRONT.get() == h
}

fn dispatch(target: Target, e: Event) {
    match e {
        Event::NewWindow(private) => {
            let kind = if private { Kind::Private } else { Kind::Normal };
            if open_window(kind, None, vec![]).is_err() {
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
            let _ = open_window(Kind::Normal, Some(w), vec![]);
        }
        Event::MoveTab(id, target, at) => {
            if let Some(from) = owner(id) {
                let group = with_app(from, |a| a.targets(id)).unwrap_or_default();
                move_tabs(from, group, target, Some(at));
            }
        }
        Event::LeaveSmall => {
            let Target::Window(from) = target else { return };
            let to = front_normal().or_else(|| open_window(Kind::Normal, None, vec![]).ok());
            let tabs = with_app(from, |a| a.tab_ids()).unwrap_or_default();
            move_tabs(from, tabs, to, None);
        }
        Event::OpenUrl(url) if with_data(|d| d.settings.small_window) && store::parse_address(&url).is_some() => {
            open_small(url);
        }
        Event::OpenApp(url) => open_site(url),
        Event::LinkOpened(_, url, LinkPlace::Private) => open_private(url),
        Event::Quit => {
            // Asked by the installer, which is replacing Lys already, or by the user from a command line.
            KEEPS_VERSION.store(true, Ordering::Relaxed);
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
            if !ask_to_leave(None) {
                close_all();
                if !updates::install(false) {
                    restart();
                }
                KEEPS_VERSION.store(true, Ordering::Relaxed);
            }
        }
        Event::CheckUpdate(id) => look_for_update(Some(id)),
        Event::UpdateFound(id, found) => {
            if let Ok(updates::Found::Ready(v)) = &found {
                with_data(|d| d.update = Some(v.clone()));
            }
            for (h, _) in windows() {
                with_app(h, |a| a.update_found(id, &found));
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
            } else if with_data(|d| d.env.take()).is_some() {
                for (h, _) in windows() {
                    with_app(h, |a| a.engine_lost());
                }
                std::thread::spawn(|| {
                    engine_files::wait_for_exit(10);
                    done(Done::EngineGone);
                });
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
        Event::EngineCrashed => {
            if with_data(|d| d.env.take()).is_some() {
                for (h, _) in windows() {
                    with_app(h, |a| a.engine_lost());
                }
                with_data(|d| start_engine(&d.settings));
            }
        }
        e => {
            let h = match target {
                Target::Window(h) => Some(h),
                // The tab may have been closed since.
                Target::Tab(id) => owner(id).or_else(front),
                Target::Front => front(),
                Target::Normal => front_normal().or_else(|| open_window(Kind::Normal, None, vec![]).ok()),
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
fn open_small(url: String) -> Option<HWND> {
    let place = front().and_then(normal_rect).map(|[x, y, w, h]| {
        let (width, height) = (w * 3 / 4, h * 4 / 5);
        [x + (w - width) / 2, y + (h - height) / 2, width, height]
    });
    let space = front_normal().and_then(|h| with_app(h, |a| a.space())).unwrap_or(0);
    let saved = SavedWindow { window: place, space, ..Default::default() };
    let h = open_window(Kind::Small, Some(saved), vec![]).ok()?;
    bring_to_front(h);
    with_app(h, |a| a.handle(Event::OpenUrl(url)));
    Some(h)
}
/// Opens a link of a page in a new private window.
fn open_private(url: String) {
    let Ok((h, maximized)) = create_window(Kind::Private, None, vec![]) else {
        return show_error(&i18n::t("engine_error"));
    };
    // Before the window starts, so that it has no other tab.
    with_app(h, |a| a.handle(Event::OpenUrl(url)));
    show_window(h, maximized);
    with_app(h, |a| a.start());
}
/// Opens a site that the user added to the Start menu, with its own icon.
fn open_site(url: String) {
    let icon = HSTRING::from(sharing::app_icon(&url).as_os_str());
    let site = url.clone();
    let Some(h) = open_small(url) else { return };
    sharing::mark_window(h, &site);
    for (size, side) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        unsafe {
            let side = GetSystemMetricsForDpi(side, GetDpiForWindow(h));
            if let Ok(icon) = LoadImageW(None, &icon, IMAGE_ICON, side, side, LR_LOADFROMFILE) {
                SendMessageW(h, WM_SETICON, Some(WPARAM(size as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}
/// Moves tabs to another window, or to a new one when there is no target.
fn move_tabs(from: HWND, ids: Vec<u64>, target: Option<HWND>, at: Option<(i32, i32)>) {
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
        let _ = open_window(kind, Some(saved), tabs);
    }
    if with_app(from, |a| a.tab_count()) == Some(0) {
        close(from);
    }
}
/// Where a tab dropped at this point of the screen goes: nowhere, to another window, or to a new one.
fn drop_target(h: HWND, (x, y): (i32, i32)) -> Option<Option<HWND>> {
    let under = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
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
fn show_drop(target: Option<HWND>, (x, y): (i32, i32)) {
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
fn owner(tab: u64) -> Option<HWND> {
    APPS.with(|a| a.try_borrow().ok().and_then(|a| a.iter().find(|a| a.has_page(tab)).map(|a| a.hwnd)))
}
pub fn bring_to_front(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        } else if !is_visible(h) {
            let _ = ShowWindow(h, SW_SHOW);
        }
        let _ = SetForegroundWindow(h);
    }
}

fn hub_class(profile: &Path) -> HSTRING {
    let key = profile.to_string_lossy().bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    HSTRING::from(format!("{APP_NAME}-{key:x}"))
}
pub fn is_profile_open(profile: &Path) -> bool {
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, &hub_class(profile), None).is_ok() }
}
/// Version and build, such as `25H2 26200`.
fn read_version(name: PCWSTR) -> String {
    let (mut text, mut size) = ([0u16; 64], 128);
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let data = Some(text.as_mut_ptr() as *mut _);
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, None, data, Some(&mut size)) };
    if r.is_ok() { String::from_utf16_lossy(&text[..(size as usize / 2).max(1) - 1]) } else { String::new() }
}
pub fn windows_version() -> String {
    format!("{} {}", read_version(w!("DisplayVersion")), read_version(w!("CurrentBuildNumber")))
}
/// Windows 11 starts at 22000.
pub fn windows_build() -> u32 {
    read_version(w!("CurrentBuildNumber")).parse().unwrap_or_default()
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let (mut urls, mut quit) = (Vec::<String>::new(), false);
        let (mut new_window, mut private_window) = (false, false);
        let mut site_app = None;
        let mut args = std::env::args().skip(1);
        while let Some(x) = args.next() {
            if x == "--profile" {
                args.next();
            } else if x == "--" {
                urls.extend(args.by_ref().map(|x| desktop::address_of(&x)));
            } else if x == "--after" {
                if let Some(id) = args.next().and_then(|x| x.parse().ok()) {
                    wait_for_exit(id);
                }
            } else if x == "--quit" {
                quit = true;
            } else if let Some(url) = x.strip_prefix("--app=") {
                site_app = Some(url.to_string());
            } else if x == "--new-window" {
                new_window = true;
            } else if x == "--private-window" {
                private_window = true;
            } else {
                urls.push(desktop::address_of(&x));
            }
        }

        // One instance per profile. A second launch forwards its request to the first.
        let class_name = hub_class(store::profile_dir());
        // Each profile has its own button in the taskbar.
        if !profiles::current().is_empty() {
            let _ = SetCurrentProcessExplicitAppUserModelID(&class_name);
        }
        let find = || FindWindowExW(Some(HWND_MESSAGE), None, &class_name, None);
        let claim = || {
            let lock = CreateMutexW(None, false, &class_name);
            (GetLastError() == ERROR_ALREADY_EXISTS, lock)
        };
        let (mut taken, mut lock) = claim();
        // Without a window, the first one is clearing what the user did not want to keep. It is soon over.
        for _ in 0..200 {
            if !taken || find().is_ok() {
                break;
            }
            if let Ok(h) = lock {
                let _ = CloseHandle(h);
            }
            std::thread::sleep(Duration::from_millis(100));
            (taken, lock) = claim();
        }
        if taken {
            if let Ok(h) = find() {
                let mut process = 0;
                GetWindowThreadProcessId(h, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                if quit {
                    send_request(h, QUIT, "");
                } else if private_window {
                    send_request(h, PRIVATE_WINDOW, "");
                } else if new_window {
                    send_request(h, NEW_WINDOW, "");
                } else if let Some(url) = &site_app {
                    send_request(h, OPEN_APP, url);
                } else if urls.is_empty() {
                    send_request(h, SHOW, "");
                }
                for u in &urls {
                    send_request(h, OPEN_URL, u);
                }
            }
            return Ok(());
        }
        if quit {
            return Ok(());
        }

        if !store::erase_if_requested() {
            i18n::set_language("");
            show_error(&i18n::t("erase_failed"));
            return Ok(());
        }
        engine_files::clear_marked();
        backup::restore_if_requested();
        let first_run = store::is_new_profile();
        if profiles::current().is_empty() {
            desktop::claim_name(first_run);
        }
        let s: Session = store::load("session.json").unwrap_or_default();
        i18n::set_language(&s.settings.language);
        engine_files::mark(&s.settings.clear_on_close);
        let inst = HINSTANCE(GetModuleHandleW(None)?.0);
        let arrow = LoadCursorW(None, IDC_ARROW)?;
        let register = |name: PCWSTR, p: WNDPROC| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: p,
                lpszClassName: name,
                hInstance: inst,
                hCursor: arrow,
                ..Default::default()
            })
        };
        register(PCWSTR(class_name.as_ptr()), Some(hub_proc));
        register(w!("LysWindow"), Some(main_proc));
        register(w!("LysHost"), Some(host_proc));
        register(w!("LysCommandBar"), Some(bar_proc));
        register(w!("LysPopover"), Some(popover_proc));
        register(w!("LysPanel"), Some(panel_proc));
        register(w!("LysGlance"), Some(glance_proc));
        register(w!("LysPreview"), Some(preview_proc));
        let hub = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &class_name,
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(inst),
            None,
        )?;
        HUB.store(hub.0 as isize, Ordering::Relaxed);

        let painter = Painter::new()?;
        painter.follow_direction();
        PAINTER.set(Some(Rc::new(painter)));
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
            let (h, maximized) = create_window(Kind::Normal, Some(w), vec![])?;
            left -= 1;
            if left == 0 && site_app.is_none() {
                FRONT.set(h);
                with_app(h, |a| a.first_run = first_run);
                with_app(h, |a| a.open_first_link(&mut urls));
                // The processes of the engine start while this one draws the window, which takes as long.
                wait_for_engine();
            }
            show_window(h, maximized);
            with_app(h, |a| a.greet());
        }
        if first_run {
            // The first save also writes the menu of the taskbar.
            with_data(|d| d.dirty = true);
            if profiles::current().is_empty() && site_app.is_none() {
                desktop::when_ready_to_pin(|| post_message(self::hub(), WM_PIN));
            }
        }
        if let Some(url) = site_app {
            open_site(url);
        }
        for u in urls {
            post(Event::OpenUrl(u));
        }
        if private_window {
            post(Event::NewWindow(true));
        }
        with_data(|d| prepare_filters(&d.settings));
        SetTimer(Some(hub), 1, if std::env::var_os("LYS_TEST_FAST_SLEEP").is_some() { 1000 } else { 15_000 }, None);

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        notifications::clear();
        let updates = with_data(|d| d.update.is_some() && d.settings.updates);
        if updates && !KEEPS_VERSION.load(Ordering::Relaxed) {
            updates::install(true);
        }
        let forgets_history = with_data(|d| d.settings.clear_on_close.iter().any(|k| k == "history"));
        if forgets_history {
            taskbar::update(&[]);
        }
        // Released here, because COM is no longer usable when thread locals are dropped.
        DATA.take();
        PAINTER.take();
        engine_files::clear_marked();
    }
    Ok(())
}
fn start_engine(s: &store::Settings) {
    engine_files::prepare(s);
    if engine::start(&i18n::engine_tag(&s.language), &s.spelling, engine_files::arguments(s)).is_err() {
        post(Event::EnvironmentReady(None));
    }
}
/// Lets the engine answer, which takes a few milliseconds. A slower one answers after the window is on screen.
fn wait_for_engine() {
    let start = Instant::now();
    let mut m = MSG::default();
    while with_data(|d| d.env.is_none()) {
        let left = 100u32.saturating_sub(start.elapsed().as_millis() as u32);
        unsafe {
            if left == 0 || MsgWaitForMultipleObjects(None, false, left, QS_ALLINPUT) == WAIT_TIMEOUT {
                return;
            }
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
/// Reads the lists of the blocker, or downloads those that are missing.
pub fn prepare_filters(s: &store::Settings) {
    blocker::prepare(s, |o| {
        if let Ok(mut f) = FILTERS.lock() {
            *f = Some(o);
        }
        post_message(hub(), WM_FILTERS);
    });
}
fn send_request(h: HWND, kind: usize, text: &str) {
    let d: Vec<u16> = text.encode_utf16().collect();
    let c = COPYDATASTRUCT { dwData: kind, cbData: (d.len() * 2) as u32, lpData: d.as_ptr() as *mut c_void };
    unsafe {
        SendMessageW(h, WM_COPYDATA, None, Some(LPARAM(&c as *const _ as isize)));
    }
}

/// Opens a window, empty or with the tabs of `saved`. `moved` comes with its page. No `App` may be borrowed.
fn open_window(kind: Kind, saved: Option<SavedWindow>, moved: Vec<Tab>) -> Result<HWND> {
    let (h, maximized) = create_window(kind, saved, moved)?;
    show_window(h, maximized);
    if with_data(|d| d.env.is_some()) {
        with_app(h, |a| a.start());
        with_app(h, |a| a.greet());
    }
    Ok(h)
}
fn show_window(h: HWND, maximized: bool) {
    unsafe {
        let how = if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW };
        let _ = ShowWindow(h, how);
        // The first call obeys the program that started Lys, which may have asked for a hidden window.
        if !is_visible(h) {
            let _ = ShowWindow(h, how);
        }
        FRONT.set(h);
        let _ = UpdateWindow(h);
    }
}
/// The window is not on screen yet. The second value is true when it has to fill it.
fn create_window(kind: Kind, saved: Option<SavedWindow>, moved: Vec<Tab>) -> Result<(HWND, bool)> {
    // The last normal window was closed while private or small ones were open.
    let previous = || with_data(|d| d.reopen_window()).filter(|_| kind == Kind::Normal);
    let saved = match saved {
        Some(w) => w,
        None if kind == Kind::Normal && front_normal().is_none() => previous().unwrap_or_default(),
        None => SavedWindow::default(),
    };
    unsafe {
        let inst = HINSTANCE(GetModuleHandleW(None)?.0);
        let k = GetDpiForSystem() as f32 / 96.0;
        let on_screen = |f: &[i32; 4]| {
            f[2] > 200
                && f[3] > 200
                && !MonitorFromRect(
                    &RECT { left: f[0], top: f[1], right: f[0] + f[2], bottom: f[1] + f[3] },
                    MONITOR_DEFAULTTONULL,
                )
                .is_invalid()
        };
        // A new window opens next to the current one, with the same size.
        let beside = || {
            let [x, y, l, h] = front().and_then(normal_rect)?;
            let d = (32.0 * k) as i32;
            Some([x + d, y + d, l, h])
        };
        let [x, y, l, h] = saved.window.or_else(beside).filter(on_screen).unwrap_or([
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            (1280.0 * k) as i32,
            (820.0 * k) as i32,
        ]);
        let f = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("LysWindow"),
            &HSTRING::from(APP_NAME),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            l,
            h,
            None,
            None,
            Some(inst),
            None,
        )?;
        update_icon(f);
        let child = |class_name: PCWSTR| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                None,
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(f),
                None,
                Some(inst),
                None,
            )
        };
        let page_host = child(w!("LysHost"))?;
        let aside = child(w!("LysHost"))?;
        let glance = child(w!("LysGlance"))?;
        let popup = |class_name: PCWSTR, style: WINDOW_EX_STYLE| {
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW | style,
                class_name,
                None,
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                Some(f),
                None,
                Some(inst),
                None,
            )?;
            let rounded = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &rounded as *const _ as *const c_void, 4);
            Result::Ok(h)
        };
        let plain = WINDOW_EX_STYLE(0);
        let bar = popup(w!("LysCommandBar"), plain)?;
        let popover = popup(w!("LysPopover"), plain)?;
        let panel = popup(w!("LysPanel"), plain)?;
        let preview = popup(w!("LysPreview"), WS_EX_NOACTIVATE)?;
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            None,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            1,
            1,
            Some(bar),
            None,
            Some(inst),
            None,
        )?;
        EDIT_PROC.set(SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize));

        let Some(painter) = PAINTER.with_borrow(Clone::clone) else { return Err(E_FAIL.into()) };
        let handles = Windows { main: f, page_host, bar, edit, popover, panel, glance, aside, preview };
        let maximized = saved.maximized;
        let a = App::new(handles, ui_dpi(f), painter, kind, saved);
        APPS.with_borrow_mut(|v| v.push(a));
        with_data(|d| d.windows += 1);
        with_app(f, |a| a.opened());
        if !moved.is_empty() {
            with_app(f, |a| a.receive_tabs(moved, None));
        }
        let _ = SetWindowPos(f, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
        Ok((f, maximized))
    }
}

fn scale(h: HWND) -> f32 {
    ui_dpi(h) / 96.0
}
/// Resolution of the interface: that of the screen, times the size chosen for the text.
pub fn ui_dpi(h: HWND) -> f32 {
    unsafe { GetDpiForWindow(h) as f32 * TEXT_SCALE.get() }
}
/// Takes the setting of Lys, in percent, and the one of Windows.
pub fn read_text_size(percent: u64) {
    let windows = registry_number(w!("Software\\Microsoft\\Accessibility"), w!("TextScaleFactor"), 100);
    TEXT_SCALE.set((percent as f32 / 100.0 * windows as f32 / 100.0).clamp(0.8, 2.0));
}
fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}
/// Width of the inside of a window, in pixels.
pub fn client_width(h: HWND) -> i32 {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
    }
    r.right
}
/// The interface is mirrored in the languages that go from right to left.
pub fn turned(h: HWND, x: i32) -> i32 {
    if i18n::is_rtl() { client_width(h) - x } else { x }
}
fn mouse_pos(h: HWND, l: LPARAM) -> (f32, f32) {
    let ((x, y), k) = (point(l), scale(h));
    (turned(h, x) as f32 / k, y as f32 / k)
}
/// From pixels of the screen to units of the interface.
fn to_client(h: HWND, x: i32, y: i32) -> (f32, f32) {
    let mut p = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(h, &mut p);
    }
    (turned(h, p.x) as f32 / scale(h), p.y as f32 / scale(h))
}
/// Position of a mouse message, in pixels of the screen.
fn screen_point(h: HWND, l: LPARAM) -> (i32, i32) {
    let (x, y) = point(l);
    let mut p = POINT { x, y };
    unsafe {
        let _ = ClientToScreen(h, &mut p);
    }
    (p.x, p.y)
}
/// The mouse is no longer over the window.
fn left(h: HWND) {
    // Tests send messages while the real mouse is elsewhere.
    if !cfg!(debug_assertions) || std::env::var_os("LYS_TEST_HOVER").is_none() {
        set_hover(h, Zone::Nothing);
    }
}
fn set_hover(h: HWND, z: Zone) {
    with_app(h, |a| a.set_hover(z));
}
fn track_leave(h: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
    let mut t =
        TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: h, dwHoverTime: 0 };
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}
fn has_caption(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0 != 0 }
}

/// Position and size outside of full screen and of the maximized state.
fn normal_rect(h: HWND) -> Option<[i32; 4]> {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        let _ = GetWindowPlacement(h, &mut p);
    }
    let r = PLACEMENTS.with_borrow(|v| v.get(&(h.0 as isize)).copied()).unwrap_or(p).rcNormalPosition;
    (r.right > r.left).then_some([r.left, r.top, r.right - r.left, r.bottom - r.top])
}
/// `None` for a private or a small window, which is never saved.
fn saved_window(h: HWND) -> Option<SavedWindow> {
    let maximized = unsafe { IsZoomed(h).as_bool() };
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
fn destroy(h: HWND) {
    let a = APPS.with(|v| {
        let mut v = v.try_borrow_mut().ok()?;
        v.iter().position(|a| a.hwnd == h).map(|i| v.remove(i))
    });
    if a.is_some() {
        drop(a);
        with_data(|d| d.windows -= 1);
        PLACEMENTS.with_borrow_mut(|v| v.remove(&(h.0 as isize)));
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}
/// Asks first if closing this window, or all of them, would stop downloads. Returns false when nothing would stop.
fn ask_to_leave(h: Option<HWND>) -> bool {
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
pub fn leave_now(h: HWND, all: bool) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_LEAVE, WPARAM(all as usize), LPARAM(0));
    }
}
/// Closes one window. Lys exits with the last one.
fn close(h: HWND) {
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
fn leave(h: HWND) {
    destroy(h);
    save();
    if windows().is_empty() {
        finish_sync();
        unsafe { PostQuitMessage(0) };
    }
}
/// Closes everything. The next start opens the same windows.
fn close_all() {
    save();
    for (h, _) in windows() {
        destroy(h);
    }
    finish_sync();
    unsafe { PostQuitMessage(0) };
}

// Updates
/// Set when Lys closes for another reason than the user leaving: the new version then waits.
static KEEPS_VERSION: AtomicBool = AtomicBool::new(false);
/// Looks for a new version on another thread. A settings page asks even when the daily check is off.
fn look_for_update(page: Option<u64>) {
    if !updates::installed() || page.is_none() && !with_data(|d| d.settings.updates) {
        if let Some(id) = page {
            done(Done::Update(Some(id), Err(())));
        }
        return;
    }
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let found = match updates::waiting() {
            Some(v) if page.is_none() => Ok(updates::Found::Ready(v)),
            _ if page.is_some() || updates::is_due() => updates::check(),
            _ => return,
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
    KEEPS_VERSION.store(true, Ordering::Relaxed);
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .arg("--profile")
            .arg(store::profile_dir())
            .args(["--after", &std::process::id().to_string()])
            .spawn();
    }
}
fn wait_for_exit(id: u32) {
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) {
            WaitForSingleObject(p, 10_000);
            let _ = CloseHandle(p);
        }
    }
}
fn relayout(h: HWND) {
    let done = with_app(h, |a| {
        if let Some(t) = &a.canvas {
            t.resize();
        }
        a.layout();
        if a.is_searching_page() {
            resize_bar(a);
        }
        a.invalidate();
    });
    if done.is_none() {
        post_message(h, WM_RELAYOUT);
    }
}

unsafe extern "system" fn hub_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = LRESULT(0);
    unsafe {
        match m {
            WM_EVENTS => {
                // The outer call goes on with the queue.
                while APPS.with(|a| a.try_borrow_mut().is_ok()) {
                    let Some((target, e)) = app::next_event() else { break };
                    dispatch(target, e);
                }
                return handled;
            }
            WM_FILTERS => {
                let o = FILTERS.lock().ok().and_then(|mut f| f.take());
                if let Some(o) = o {
                    BLOCKER.with_borrow_mut(|b| {
                        b.load(&o.all);
                        b.load_popups(&o.popups);
                    });
                    engine::forget_scripts();
                }
                return handled;
            }
            WM_PIN => {
                let _ = desktop::ask_to_pin();
                return handled;
            }
            WM_DONE => {
                for x in DONE.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default() {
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
                        Done::Account(id, what, r) => Event::AccountAnswer(id, what, r),
                        Done::Synced(device, r) => Event::Synced(device, r),
                        Done::EngineGone => {
                            with_data(|d| start_engine(&d.settings));
                            continue;
                        }
                        Done::DownloadClicked(path, open) => {
                            if !open || !open_file(&path) {
                                show_in_folder(&path);
                            }
                            continue;
                        }
                        Done::Language(id, from, to, step) => Event::LanguageStep(id, from, to, step),
                        Done::Notification { tab, id, clicked } => {
                            let answer =
                                if clicked { Event::NotificationClicked(id) } else { Event::NotificationClosed(id) };
                            post_for(tab, answer);
                            continue;
                        }
                    });
                }
                return handled;
            }
            WM_TIMER => {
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
                    std::thread::spawn(move || {
                        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                        census::visit(language);
                    });
                }
                if let Some(f) = std::env::var_os("LYS_TEST_STATS") {
                    let r: Vec<_> = v.iter().filter_map(|(h, _)| with_app(*h, |a| a.stats())).collect();
                    let _ = std::fs::write(f, r.join("\n"));
                }
                return handled;
            }
            WM_COPYDATA => {
                let c = &*(lp.0 as *const COPYDATASTRUCT);
                match c.dwData {
                    OPEN_URL | OPEN_APP if c.cbData < 65536 && !c.lpData.is_null() => {
                        let o = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize);
                        let u: Vec<u16> = o.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
                        let u = String::from_utf16_lossy(&u);
                        post(if c.dwData == OPEN_APP { Event::OpenApp(u) } else { Event::OpenUrl(u) });
                    }
                    QUIT => post(Event::Quit),
                    SHOW => post(Event::Show),
                    NEW_WINDOW => post(Event::NewWindow(false)),
                    PRIVATE_WINDOW => post(Event::NewWindow(true)),
                    _ => {}
                }
                return LRESULT(1);
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

/// What the windows with an interface of their own have in common.
fn accessible(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match m {
        WM_GETOBJECT => accessibility::answer(h, wp, lp),
        WM_ANNOUNCE => {
            accessibility::announce(h);
            Some(LRESULT(0))
        }
        _ => None,
    }
}
/// Tells screen readers about the element that now has the keyboard, once `App` is free again.
pub fn announce(h: HWND) {
    post_message(h, WM_ANNOUNCE);
}
/// Presses an element of the interface, from the keyboard or a screen reader.
pub fn press(h: HWND, z: Zone) {
    let left = with_app(h, |a| (a.hwnd, a.press_node(h, z)));
    if let Some((h, Some(z))) = left {
        press_window_button(h, z);
    }
}
fn press_window_button(h: HWND, z: Zone) {
    unsafe {
        match z {
            Zone::Minimize => drop(ShowWindow(h, SW_MINIMIZE)),
            Zone::Maximize => drop(ShowWindow(h, if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE })),
            Zone::Close => post_message(h, WM_CLOSE),
            _ => {}
        }
    }
}
fn is_down(k: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(k.0 as i32) < 0 }
}
/// Fills a native menu. The number of a command is its place in `actions`, from 1.
fn build_menu(entries: Vec<MenuEntry>, actions: &mut Vec<Action>) -> Result<HMENU> {
    let name = |s: String| HSTRING::from(s.replace('&', "&&"));
    unsafe {
        let menu = CreatePopupMenu()?;
        // Lines only go between two groups.
        let (mut filled, mut line) = (false, false);
        for e in entries {
            if matches!(e, MenuEntry::Line) {
                line = filled;
                continue;
            }
            if std::mem::take(&mut line) {
                AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            }
            filled = true;
            match e {
                MenuEntry::Command(a, text) => {
                    actions.push(a);
                    AppendMenuW(menu, MF_STRING, actions.len(), &name(text))?;
                }
                MenuEntry::Menu(text, inside) => {
                    let inside = build_menu(inside, actions)?;
                    AppendMenuW(menu, MF_POPUP, inside.0 as usize, &name(text))?;
                }
                MenuEntry::Line => {}
            }
        }
        Ok(menu)
    }
}
fn menu_style() -> TRACK_POPUP_MENU_FLAGS {
    let style = TPM_RETURNCMD | TPM_RIGHTBUTTON;
    if i18n::is_rtl() { style | TPM_LAYOUTRTL | TPM_RIGHTALIGN } else { style }
}
/// Opens the menu of an element at this point of the screen. No `App` may be borrowed.
fn open_menu(h: HWND, z: Zone, (x, y): (i32, i32)) {
    with_app(h, |a| a.hide_preview());
    let entries = with_app(h, |a| a.menu(z)).unwrap_or_default();
    let mut actions = vec![];
    let Ok(menu) = build_menu(entries, &mut actions) else { return };
    unsafe {
        let chosen = TrackPopupMenu(menu, menu_style(), x, y, None, h, None).0 as usize;
        let _ = DestroyMenu(menu);
        if let Some(a) = chosen.checked_sub(1).and_then(|i| actions.get(i)) {
            post_to(h, Event::Action(*a));
        }
    }
}
/// A key that is not a shortcut, while the interface has the keyboard.
fn interface_key(h: HWND, key: u16) -> bool {
    let (ctrl, shift, k) = (is_down(VK_CONTROL), is_down(VK_SHIFT), VIRTUAL_KEY(key));
    if let Some(z) = with_app(h, |a| a.focus).flatten() {
        if k == VK_APPS || k == VK_F10 && shift {
            if let Some(a) = with_app(h, |a| a.zone_rect(z)).flatten() {
                let x = turned(h, ((a.left + 12.0) * scale(h)) as i32);
                let mut p = POINT { x, y: (a.bottom * scale(h)) as i32 };
                unsafe {
                    let _ = ClientToScreen(h, &mut p);
                }
                open_menu(h, z, (p.x, p.y));
            }
            return true;
        }
        if (k == VK_RETURN || k == VK_SPACE) && !ctrl {
            press(h, z);
            return true;
        }
    }
    with_app(h, |a| a.focus_key(key, ctrl, shift)) == Some(true)
}

unsafe extern "system" fn main_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = LRESULT(0);
    if let Some(r) = accessible(h, m, wp, lp) {
        return r;
    }
    unsafe {
        match m {
            WM_ACTIVATE if wp.0 & 0xffff != 0 => {
                FRONT.set(h);
                with_app(h, |a| a.watch_edges(true));
                post_to(h, Event::WindowActive);
            }
            WM_ACTIVATE => {
                with_app(h, |a| {
                    a.watch_edges(false);
                    a.hide_preview();
                });
            }
            WM_TIMER if wp.0 == PREVIEW_TIMER => {
                with_app(h, |a| a.preview_due());
                return handled;
            }
            WM_TIMER if wp.0 == RECENT_TIMER => {
                if !is_ctrl_held() {
                    with_app(h, |a| a.recent_chosen());
                }
                return handled;
            }
            WM_TIMER if wp.0 == PEEK_TIMER => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let at = to_client(h, p.x, p.y);
                with_app(h, |a| a.keep_peek(at));
                return handled;
            }
            WM_TIMER if wp.0 == EDGE_TIMER => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                // A page that is being used with the button down keeps the mouse, as when selecting text.
                let free = GetAsyncKeyState(VK_LBUTTON.0 as i32) >= 0;
                if free && GetAncestor(WindowFromPoint(p), GA_ROOT) == h {
                    let (x, y) = to_client(h, p.x, p.y);
                    with_app(h, |a| a.look_at(x, y));
                }
                return handled;
            }
            WM_RELAYOUT => {
                relayout(h);
                return handled;
            }
            WM_PICK_FOLDER => {
                // The dialog runs its own message loop, so `App` must not be borrowed here.
                if let Ok(path) = folder_dialog(h) {
                    post_to(h, Event::FolderPicked(path));
                }
                return handled;
            }
            WM_PICK_EXTENSION => {
                let test = std::env::var("LYS_TEST_EXTENSION").ok().filter(|_| cfg!(debug_assertions));
                if let Some(path) = test.or_else(|| folder_dialog(h).ok()) {
                    post_to(h, Event::ExtensionPicked(path));
                }
                return handled;
            }
            WM_PICK_PICTURE => {
                let test = std::env::var("LYS_TEST_PICTURE").ok().filter(|_| cfg!(debug_assertions));
                let ask = || file_dialog(h, w!("JPG, PNG, WebP"), w!("*.jpg;*.jpeg;*.png;*.webp;*.bmp;*.gif")).ok();
                if let (Some(path), Some(tab)) = (test.or_else(ask), with_app(h, |a| a.active_id())) {
                    copy_home_picture(tab, path);
                }
                return handled;
            }
            WM_ASK_DOWNLOAD => {
                answer_downloads();
                return handled;
            }
            WM_LEAVE => {
                if wp.0 == 0 {
                    close(h)
                } else {
                    close_all()
                }
                return handled;
            }
            WM_PICK_PASSWORDS => {
                if let Ok(path) = file_dialog(h, w!("CSV"), w!("*.csv")) {
                    post_to(h, Event::PasswordsPicked(path));
                }
                return handled;
            }
            WM_NCCALCSIZE if wp.0 != 0 => {
                // Drop the caption but keep the resize borders.
                if !has_caption(h) {
                    return handled;
                }
                let r = lp.0 as *mut RECT;
                let top = (*r).top;
                DefWindowProcW(h, m, wp, lp);
                (*r).top = top;
                if IsZoomed(h).as_bool() {
                    let d = GetDpiForWindow(h);
                    (*r).top += GetSystemMetricsForDpi(SM_CYFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d);
                }
                return handled;
            }
            WM_NCHITTEST => {
                let d = DefWindowProcW(h, m, wp, lp);
                if d.0 != HTCLIENT as isize {
                    return d;
                }
                let (x, y) = point(lp);
                let mut p = POINT { x, y };
                let mut r = RECT::default();
                let _ = ScreenToClient(h, &mut p);
                let _ = GetClientRect(h, &mut r);
                let k = scale(h);
                let (x, y, l) = (p.x as f32 / k, p.y as f32 / k, r.right as f32 / k);
                let inside = turned(h, p.x) as f32 / k;
                let v = if y < 5.0 && has_caption(h) && !IsZoomed(h).as_bool() {
                    if x < 8.0 {
                        HTTOPLEFT
                    } else if x > l - 8.0 {
                        HTTOPRIGHT
                    } else {
                        HTTOP
                    }
                } else {
                    // Empty parts of the top row move the window.
                    match with_app(h, |a| (a.hit_test(inside, y), a.is_caption(inside, y))) {
                        Some((Zone::Maximize, _)) => HTMAXBUTTON,
                        Some((Zone::Nothing, true)) => HTCAPTION,
                        _ => HTCLIENT,
                    }
                };
                return LRESULT(v as isize);
            }
            WM_NCMOUSEMOVE => {
                set_hover(h, if wp.0 == HTMAXBUTTON as usize { Zone::Maximize } else { Zone::Nothing });
                track_leave(h, TME_LEAVE | TME_NONCLIENT);
                let (x, y) = point(lp);
                let (x, y) = to_client(h, x, y);
                with_app(h, |a| a.look_at(x, y));
            }
            WM_NCMOUSELEAVE | WM_MOUSELEAVE => left(h),
            WM_NCLBUTTONDOWN if wp.0 == HTMAXBUTTON as usize => return handled,
            WM_NCLBUTTONDOWN => drop(with_app(h, |a| a.clear_selection())),
            WM_NCLBUTTONUP if wp.0 == HTMAXBUTTON as usize => {
                let _ = ShowWindow(h, if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                return handled;
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(h, &mut p);
                let done = with_app(h, |a| a.paint()).is_some();
                let _ = EndPaint(h, &p);
                if !done {
                    post_message(h, WM_RELAYOUT);
                }
                return handled;
            }
            WM_SIZE => {
                if wp.0 as u32 != SIZE_MINIMIZED {
                    relayout(h);
                }
                return handled;
            }
            WM_MOVE => {
                with_app(h, |a| {
                    a.hide_preview();
                    a.window_moved();
                });
            }
            WM_DPICHANGED => {
                let r = *(lp.0 as *const RECT);
                with_app(h, |a| {
                    a.dpi = (wp.0 & 0xffff) as f32 * TEXT_SCALE.get();
                    a.drop_canvases();
                });
                let _ = SetWindowPos(
                    h,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return handled;
            }
            WM_GETMINMAXINFO => {
                let k = scale(h);
                // With a large text, the window must still fit on the screen.
                let side = |v: f32, screen| ((v * k) as i32).min(GetSystemMetrics(screen) * 9 / 10);
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize =
                    POINT { x: side(640.0, SM_CXSCREEN), y: side(420.0, SM_CYSCREEN) };
                return handled;
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
                update_icon(h);
                with_app(h, |a| {
                    a.refresh_theme();
                    a.rescale();
                });
            }
            WM_SETFOCUS => {
                with_app(h, |a| {
                    if !a.bar.open && a.focus.is_none() {
                        a.focus_shown();
                    }
                });
                return handled;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if let Some(a) = crate::shortcuts::pressed(wp.0 as u32) {
                    post_to(h, Event::Action(a));
                    return handled;
                }
                if interface_key(h, wp.0 as u16) {
                    return handled;
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = mouse_pos(h, lp);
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
                track_leave(h, TME_LEAVE);
                if with_app(h, |a| a.drag.is_some_and(|d| d.2)) == Some(true) {
                    let at = screen_point(h, lp);
                    let target = drop_target(h, at);
                    show_drop(target.flatten(), at);
                    SetCursor(LoadCursorW(None, if target.is_some() { IDC_SIZEALL } else { IDC_ARROW }).ok());
                }
                return handled;
            }
            WM_SETCURSOR if lp.0 as u16 as u32 == HTCLIENT => {
                if let Some(Some(sideways)) = with_app(h, |a| a.resizes_sideways()) {
                    SetCursor(LoadCursorW(None, if sideways { IDC_SIZEWE } else { IDC_SIZENS }).ok());
                    return LRESULT(1);
                }
            }
            WM_LBUTTONDOWN => {
                let (x, y) = mouse_pos(h, lp);
                SetCapture(h);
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
                        a.press_tab(id, is_down(VK_CONTROL), is_down(VK_SHIFT));
                    }
                    Zone::Pinned(id) => a.press_tab(id, is_down(VK_CONTROL), is_down(VK_SHIFT)),
                    Zone::Edge if !a.collapsed() => a.resizing = true,
                    Zone::AsideEdge => a.resizing_aside = true,
                    Zone::Space(i) => a.space_drag = Some((i, x, false)),
                    Zone::HomeTile(i) => a.tile_drag = Some((i, (x, y), false)),
                    Zone::Splitter(i) => a.splitting = Some(i),
                    _ => {}
                });
                return handled;
            }
            WM_LBUTTONUP => {
                let (x, y) = mouse_pos(h, lp);
                match with_app(h, |a| a.drag).flatten() {
                    Some((id, _, true)) => {
                        let at = screen_point(h, lp);
                        match drop_target(h, at) {
                            Some(target) => post(Event::MoveTab(id, target, at)),
                            None => drop(with_app(h, |a| a.gather(id))),
                        }
                    }
                    // A click on one of the selected tabs, without moving it.
                    Some(_) if !is_down(VK_CONTROL) && !is_down(VK_SHIFT) => drop(with_app(h, |a| a.clear_selection())),
                    _ => {}
                }
                let pressed = with_app(h, |a| {
                    let moved = a.tile_drag.take().is_some_and(|d| d.2);
                    let held = a.space_drag.take().is_some_and(|d| d.2) || moved;
                    let free =
                        a.drag.take().is_none() && !held && !a.resizing && !a.resizing_aside && a.splitting.is_none();
                    (a.resizing, a.resizing_aside, a.splitting) = (false, false, None);
                    let z = if free { a.hit_test(x, y) } else { Zone::Nothing };
                    (z, a.action_of(z))
                });
                let _ = ReleaseCapture();
                match pressed {
                    Some((_, Some(action))) => post_to(h, Event::Action(action)),
                    Some((z, None)) if z != Zone::Maximize => press_window_button(h, z),
                    _ => {}
                }
                return handled;
            }
            WM_CAPTURECHANGED => {
                show_drop(None, (0, 0));
                with_app(h, |a| {
                    (a.drag, a.space_drag, a.tile_drag) = (None, None, None);
                    (a.resizing, a.resizing_aside, a.splitting) = (false, false, None);
                    a.pressed = Zone::Nothing;
                    a.invalidate();
                });
            }
            WM_MBUTTONUP => {
                let (x, y) = mouse_pos(h, lp);
                match with_app(h, |a| a.hit_test(x, y)) {
                    Some(Zone::Tab(i) | Zone::CloseTab(i) | Zone::Sound(i)) => {
                        post_to(h, Event::Action(Action::CloseTab(i)))
                    }
                    Some(Zone::Favorite(i)) => post_to(h, Event::Action(Action::OpenFavoriteInTab(i))),
                    Some(Zone::HomeTile(i)) => post_to(h, Event::Action(Action::OpenTileInTab(i))),
                    _ => {}
                }
                return handled;
            }
            WM_RBUTTONUP => {
                let (x, y) = mouse_pos(h, lp);
                if let Some(z) = with_app(h, |a| a.hit_test(x, y)) {
                    open_menu(h, z, screen_point(h, lp));
                }
                return handled;
            }
            WM_MOUSEWHEEL => {
                let d = (wp.0 >> 16) as i16 as f32;
                with_app(h, |a| {
                    a.hide_preview();
                    a.scroll_by(d * 0.64)
                });
                return handled;
            }
            WM_MOUSEHWHEEL => {
                let (x, y) = point(lp);
                let (x, y) = to_client(h, x, y);
                with_app(h, |a| {
                    if !a.is_far_from_tabs(x, y) {
                        let d = (wp.0 >> 16) as i16 as f32;
                        a.swipe(if i18n::is_rtl() { -d } else { d });
                    }
                });
                return handled;
            }
            WM_CLOSE => {
                if !ask_to_leave(Some(h)) {
                    close(h);
                }
                return handled;
            }
            WM_QUERYENDSESSION => {
                // Windows does not wait for an installer while it shuts down.
                KEEPS_VERSION.store(true, Ordering::Relaxed);
                save();
                return LRESULT(1);
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

unsafe extern "system" fn host_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_ERASEBKGND {
        return LRESULT(1);
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// The preview of a link. Its header is a part of the main window for the mouse.
unsafe extern "system" fn glance_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = LRESULT(0);
    if let Some(r) = accessible(h, m, wp, lp) {
        return r;
    }
    unsafe {
        match m {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(h, &mut p);
                with_app(h, |a| a.paint_glance());
                let _ = EndPaint(h, &p);
                return handled;
            }
            WM_SIZE | WM_RELAYOUT => {
                // Sized during the layout, while `App` is borrowed.
                let done = with_app(h, |a| {
                    if let Some(t) = &a.glance_canvas {
                        t.resize();
                    }
                });
                if done.is_none() {
                    post_message(h, WM_RELAYOUT);
                }
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_MOUSELEAVE => left(h),
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                let Ok(main) = GetParent(h) else { return handled };
                let mut p = [POINT { x: point(lp).0, y: point(lp).1 }];
                MapWindowPoints(Some(h), Some(main), &mut p);
                if m == WM_LBUTTONDOWN {
                    // The main window captures the mouse, so it also gets the release.
                    let at = (p[0].y << 16) as isize | (p[0].x & 0xffff) as isize;
                    SendMessageW(main, m, Some(wp), Some(LPARAM(at)));
                } else {
                    let k = scale(main);
                    let z = with_app(h, |a| a.hit_test(turned(main, p[0].x) as f32 / k, p[0].y as f32 / k));
                    set_hover(h, z.unwrap_or(Zone::Nothing));
                    track_leave(h, TME_LEAVE);
                }
                return handled;
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

/// The card shown over the tab list. The mouse goes through it.
unsafe extern "system" fn preview_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_ERASEBKGND => LRESULT(1),
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(h, &mut p);
                with_app(h, |a| a.paint_preview());
                let _ = EndPaint(h, &p);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

unsafe extern "system" fn panel_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => post_to(h, Event::PanelDismissed),
        _ => {}
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

unsafe extern "system" fn bar_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = LRESULT(0);
    if let Some(r) = accessible(h, m, wp, lp) {
        return r;
    }
    unsafe {
        match m {
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(h, &mut p);
                with_app(h, |a| a.paint_bar());
                let _ = EndPaint(h, &p);
                return handled;
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE | WM_RELAYOUT => {
                if with_app(h, |a| {
                    if let Some(t) = &a.bar_canvas {
                        t.resize();
                    }
                })
                .is_none()
                {
                    post_message(h, WM_RELAYOUT);
                }
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_COMMAND if (wp.0 >> 16) as u32 == EN_CHANGE => {
                post_to(h, Event::BarInput);
                return handled;
            }
            WM_CTLCOLOREDIT => {
                let (f, t, b) = EDIT_COLORS.get();
                let dc = HDC(wp.0 as *mut c_void);
                SetBkColor(dc, COLORREF(f));
                SetTextColor(dc, COLORREF(t));
                return LRESULT(b);
            }
            WM_ACTIVATE if wp.0 & 0xffff == 0 => post_to(h, Event::BarDismissed),
            WM_MOUSEMOVE | WM_LBUTTONUP => {
                let (x, y) = mouse_pos(h, lp);
                post_to(h, Event::BarMouse(x, y, m == WM_LBUTTONUP));
                return handled;
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

unsafe extern "system" fn popover_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = LRESULT(0);
    if let Some(r) = accessible(h, m, wp, lp) {
        return r;
    }
    unsafe {
        match m {
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(h, &mut p);
                with_app(h, |a| a.paint_popover());
                let _ = EndPaint(h, &p);
                // Windows serves this window first while it moves, and the button would wait for its turn.
                if let Ok(main) = GetWindow(h, GW_OWNER) {
                    let _ = UpdateWindow(main);
                }
                return handled;
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE | WM_RELAYOUT => {
                if with_app(h, |a| {
                    if let Some(t) = &a.popover_canvas {
                        t.resize();
                    }
                })
                .is_none()
                {
                    post_message(h, WM_RELAYOUT);
                }
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_KEYDOWN => {
                post_to(h, Event::PopoverKey(wp.0 as u16));
                return handled;
            }
            WM_ACTIVATE if wp.0 & 0xffff == 0 => post_to(h, Event::PopoverDismissed),
            WM_MOUSEMOVE | WM_LBUTTONUP => {
                post_to(h, Event::PopoverMouse(mouse_pos(h, lp), m == WM_LBUTTONUP));
                return handled;
            }
            WM_MOUSEWHEEL => {
                let (x, y) = point(lp);
                post_to(h, Event::PopoverWheel(to_client(h, x, y), (wp.0 >> 16) as i16 as f32 * 0.64));
                return handled;
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

unsafe extern "system" fn edit_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match (m, wp.0) {
            (WM_KEYDOWN, 9 | 13 | 27 | 38 | 40) => {
                post_to(h, Event::BarKey(wp.0 as u16));
                return LRESULT(0);
            }
            (WM_CONTEXTMENU, _) => {
                let _ = open_edit_menu(h, lp);
                return LRESULT(0);
            }
            (WM_CHAR, 9 | 13 | 27) => return LRESULT(0),
            (WM_CHAR, 1) => {
                SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            }
            // Ctrl+Backspace, which the field would write as an empty square.
            (WM_CHAR, 0x7F) => {
                delete_word(h, false);
                return LRESULT(0);
            }
            (WM_KEYDOWN, 46) if is_down(VK_CONTROL) && !is_down(VK_SHIFT) => {
                delete_word(h, true);
                return LRESULT(0);
            }
            _ => {}
        }
        let p: WNDPROC = std::mem::transmute(EDIT_PROC.get());
        CallWindowProcW(p, h, m, wp, lp)
    }
}

// Helpers used by `App`
pub fn set_title(h: HWND, s: &str, private: bool) {
    let name = if private { format!("{APP_NAME} ({})", i18n::t("private_window")) } else { APP_NAME.to_string() };
    let s = if s.is_empty() { name } else { format!("{s} - {name}") };
    unsafe {
        let _ = SetWindowTextW(h, &HSTRING::from(s));
    }
}
pub fn show_error(s: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(s), &HSTRING::from(APP_NAME), MB_ICONERROR);
    }
}
pub fn set_border_color(h: HWND, c: COLORREF) {
    unsafe {
        let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &c as *const _ as *const c_void, 4);
    }
}
/// Lets the blurred wallpaper of Windows 11 show through the parts of the window that are not opaque.
pub fn set_glass(h: HWND, on: bool, dark: bool) {
    let set = |name, value: i32| unsafe {
        let _ = DwmSetWindowAttribute(h, name, &value as *const _ as *const c_void, 4);
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
    set(DWMWA_SYSTEMBACKDROP_TYPE, if on { DWMSBT_MAINWINDOW.0 } else { DWMSBT_NONE.0 });
    let side = if on { -1 } else { 0 };
    let margins = MARGINS { cxLeftWidth: side, cxRightWidth: side, cyTopHeight: side, cyBottomHeight: side };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(h, &margins);
    }
}
pub fn is_foreground(h: HWND) -> bool {
    unsafe { GetForegroundWindow() == h }
}
pub fn system_uses_dark() -> bool {
    !uses_light_theme(w!("AppsUseLightTheme"), true)
}
/// Windows has separate light and dark settings for apps and for the taskbar.
fn uses_light_theme(value: PCWSTR, default: bool) -> bool {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    registry_number(key, value, default as u32) != 0
}
/// A setting of the Windows user.
fn registry_number(key: PCWSTR, value: PCWSTR, default: u32) -> u32 {
    let (mut v, mut n) = (default, 4u32);
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut c_void),
            Some(&mut n),
        );
    }
    v
}
/// Picks the white or the dark logo, whichever is readable on the taskbar.
fn update_icon(h: HWND) {
    // Resource ids set in build.rs.
    let id = if uses_light_theme(w!("SystemUsesLightTheme"), false) { 2 } else { 1 };
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        if let Ok(icon) = LoadIconW(Some(HINSTANCE(module.0)), PCWSTR(id as _)) {
            for size in [ICON_BIG, ICON_SMALL] {
                SendMessageW(h, WM_SETICON, Some(WPARAM(size as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}
pub fn text(h: HWND) -> String {
    unsafe {
        let mut b = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, &mut b);
        String::from_utf16_lossy(&b[..n as usize])
    }
}
pub fn full_screen(h: HWND, on: bool) {
    unsafe {
        if on != has_caption(h) {
            return;
        }
        let st = GetWindowLongW(h, GWL_STYLE) as u32;
        if on {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(h, &mut p);
            let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut i);
            PLACEMENTS.with_borrow_mut(|v| v.insert(h.0 as isize, p));
            SetWindowLongW(h, GWL_STYLE, (st & !WS_OVERLAPPEDWINDOW.0) as i32);
            let r = i.rcMonitor;
            let _ = SetWindowPos(
                h,
                Some(HWND_TOP),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        } else {
            SetWindowLongW(h, GWL_STYLE, (st | WS_OVERLAPPEDWINDOW.0) as i32);
            if let Some(p) = PLACEMENTS.with_borrow_mut(|v| v.remove(&(h.0 as isize))) {
                let _ = SetWindowPlacement(h, &p);
            }
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
        }
    }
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
/// Called by Windows on one of its threads.
pub fn download_clicked(path: String, open: bool) {
    done(Done::DownloadClicked(path, open));
}
/// Opens a downloaded file with its default app. Returns false if it is gone.
pub fn open_file(path: &str) -> bool {
    if !std::path::Path::new(path).is_file() {
        return false;
    }
    if is_test("open", path) {
        return true;
    }
    // Windows still checks files that come from the web.
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
    r.0 as isize > 32
}
/// Reads another browser on its own thread, then posts `Imported`.
pub fn import(id: u64, source: Source, choice: Choice, other: String) {
    std::thread::spawn(move || done(Done::Imported(id, import::read(&source, choice, &other))));
}
/// Called by Windows on one of its threads.
pub fn notification_answered(tab: u64, id: u64, clicked: bool) {
    done(Done::Notification { tab, id, clicked });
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
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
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
pub fn shrink_picture(tab: u64, picture: Vec<u8>) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Ok(v) = draw::shrink(&picture, app::PICTURE_WIDTH) {
            done(Done::Picture(tab, v));
        }
    });
}
/// Reads the feed of a live folder, then posts `FeedRead`.
pub fn read_feed(folder: u64, url: String) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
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
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        done(Done::Suggested(text, links::suggestions(&engine, &words)));
    });
}
/// Opens a PDF file on its own thread, which posts `PdfAnswered`.
pub fn open_pdf(tab: u64, bytes: Vec<u8>) -> std::sync::mpsc::Sender<pdf::Job> {
    pdf::open(bytes, move |x| done(Done::Pdf(tab, x)))
}
/// Asks Windows Hello over this window, then posts `Verified`.
pub fn verify_user(h: HWND, id: u64, reason: String) {
    let h = h.0 as isize;
    std::thread::spawn(move || done(Done::Verified(id, hello(HWND(h as *mut c_void), &reason))));
}
/// Returns `None` if this computer has no Windows Hello, and whether the user was recognized otherwise.
fn hello(h: HWND, reason: &str) -> Option<bool> {
    // Tests cannot answer the real question.
    #[cfg(debug_assertions)]
    if let Ok(answer) = std::env::var("LYS_TEST_HELLO") {
        return (answer != "none").then_some(answer == "yes");
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let available = UserConsentVerifier::CheckAvailabilityAsync().and_then(|x| x.join());
        match available {
            Ok(UserConsentVerifierAvailability::Available | UserConsentVerifierAvailability::DeviceBusy) => {}
            Ok(_) => return None,
            Err(_) => return Some(false),
        }
        let ask = || -> Result<UserConsentVerificationResult> {
            let verifier = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
            let x: IAsyncOperation<UserConsentVerificationResult> =
                verifier.RequestVerificationForWindowAsync(h, &HSTRING::from(reason))?;
            x.join()
        };
        Some(ask() == Ok(UserConsentVerificationResult::Verified))
    }
}
/// Copies a password without leaving it in the clipboard history of Windows, or on other devices.
pub fn copy_secret(h: HWND, text: &str) -> Result<()> {
    copy(h, text, true)
}
pub fn copy_text(h: HWND, text: &str) {
    let _ = copy(h, text, false);
}
/// Copied text on one line, if there is any.
pub fn copied_text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|data| {
            let m = HGLOBAL(data.0);
            let p = GlobalLock(m) as *const u16;
            if p.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(p, GlobalSize(m) / 2);
            let end = units.iter().position(|c| *c == 0).unwrap_or(units.len()).min(8000);
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(m);
            Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
        });
        let _ = CloseClipboard();
        text.filter(|s| !s.is_empty())
    }
}
fn copy(h: HWND, text: &str, secret: bool) -> Result<()> {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(Some(h))?;
        let copied = EmptyClipboard().and_then(|_| {
            if secret {
                for format in [w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
                    put(RegisterClipboardFormatW(format), &0u32.to_le_bytes())?;
                }
                put(RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")), &[0])?;
            }
            put(CF_UNICODETEXT.0 as u32, std::slice::from_raw_parts(text.as_ptr().cast(), text.len() * 2))
        });
        let _ = CloseClipboard();
        copied
    }
}
/// Asks for the picture of the new tab page and keeps a copy, then posts `HomePicture`.
pub fn pick_home_picture(h: HWND) {
    post_message(h, WM_PICK_PICTURE);
}
fn copy_home_picture(tab: u64, path: String) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let small = std::fs::read(path).ok().and_then(|v| draw::shrink(&v, app::HOME_PICTURE_WIDTH).ok());
        let to = store::profile_dir().join(store::HOME_PICTURE);
        done(Done::HomePicture(tab, small.is_some_and(|v| std::fs::write(to, v).is_ok())));
    });
}
thread_local! {
    static ASKED: RefCell<VecDeque<(HWND, u64, engine::AskedDownload)>> = const { RefCell::new(VecDeque::new()) };
    static ASKING: Cell<bool> = const { Cell::new(false) };
    /// Where the last file went.
    static LAST_FOLDER: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
}
/// Asks where a file goes, then posts `DownloadStarted` or `DownloadRefused`.
pub fn ask_download(h: HWND, tab: u64, asked: engine::AskedDownload) {
    ASKED.with_borrow_mut(|v| v.push_back((h, tab, asked)));
    post_message(h, WM_ASK_DOWNLOAD);
}
/// One dialog at a time, as each runs its own message loop.
fn answer_downloads() {
    if ASKING.replace(true) {
        return;
    }
    while let Some((h, tab, asked)) = ASKED.with_borrow_mut(|v| v.pop_front()) {
        let path = if unsafe { IsWindow(Some(h)) }.as_bool() { save_dialog(h, &asked.usual).ok() } else { None };
        if let Some(path) = &path {
            LAST_FOLDER.set(std::path::Path::new(path).parent().map(Into::into));
        }
        post(match asked.answer(path.as_deref()) {
            Some(o) => Event::DownloadStarted(tab, o),
            None => Event::DownloadRefused(tab),
        });
    }
    ASKING.set(false);
}
fn save_dialog(owner: HWND, usual: &std::path::Path) -> Result<String> {
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        if let Some(kind) = usual.extension().map(|e| e.to_string_lossy()) {
            let (name, files, all) =
                (HSTRING::from(kind.to_uppercase()), HSTRING::from(format!("*.{kind}")), w!("*.*"));
            let kinds = [(PCWSTR(name.as_ptr()), PCWSTR(files.as_ptr())), (all, all)];
            d.SetFileTypes(&kinds.map(|k| COMDLG_FILTERSPEC { pszName: k.0, pszSpec: k.1 }))?;
            d.SetDefaultExtension(&HSTRING::from(&*kind))?;
        }
        if let Some(name) = usual.file_name() {
            d.SetFileName(&HSTRING::from(name))?;
        }
        let last = LAST_FOLDER.with_borrow(|f| f.clone()).filter(|f| f.is_dir());
        if let Some(folder) = last.or_else(|| usual.parent().map(Into::into)) {
            if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_os_str()), None) {
                d.SetFolder(&i)?;
            }
        }
        d.SetOptions(d.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        d.Show(Some(owner))?;
        Ok(engine::take_string(d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?))
    }
}
/// Posts `FolderPicked` once the user has chosen.
pub fn pick_folder(h: HWND) {
    post_message(h, WM_PICK_FOLDER);
}
/// Posts `ExtensionPicked` once the user has chosen.
pub fn pick_extension(h: HWND) {
    post_message(h, WM_PICK_EXTENSION);
}
/// Posts `PasswordsPicked` once the user has chosen a file.
pub fn pick_passwords(h: HWND) {
    post_message(h, WM_PICK_PASSWORDS);
}
fn file_dialog(owner: HWND, name: PCWSTR, files: PCWSTR) -> Result<String> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: name, pszSpec: files }])?;
        d.SetOptions(d.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        d.Show(Some(owner))?;
        Ok(engine::take_string(d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?))
    }
}
fn folder_dialog(owner: HWND) -> Result<String> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        d.Show(Some(owner))?;
        Ok(engine::take_string(d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?))
    }
}
/// The Downloads folder of Windows, where files go unless the user picks another one.
pub fn downloads_folder() -> String {
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) };
    path.map(engine::take_string).unwrap_or_default()
}
pub fn open_folder(path: &str) {
    if std::path::Path::new(path).is_dir() {
        unsafe {
            ShellExecuteW(None, w!("explore"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
        }
    }
}
/// Opens an address of Windows, such as a page of its settings.
pub fn open_outside(url: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}
pub fn show_in_folder(path: &str) {
    let path = std::path::Path::new(path);
    let args = if path.is_file() {
        format!("/select,\"{}\"", path.display())
    } else {
        format!("\"{}\"", path.parent().unwrap_or(path).display())
    };
    unsafe {
        ShellExecuteW(None, None, w!("explorer.exe"), &HSTRING::from(args), None, SW_SHOWNORMAL);
    }
}

pub fn show_bar(a: &mut App, text: &str, background: COLORREF, ink: COLORREF) {
    unsafe {
        let previous = EDIT_COLORS.get().2;
        EDIT_COLORS.set((background.0, ink.0, CreateSolidBrush(background).0 as isize));
        if previous != 0 {
            let _ = DeleteObject(HGDIOBJ(previous as *mut c_void));
        }
        let k = a.dpi / 96.0;
        let font = CreateFontW(
            -(14.0 * k).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI Variable Text"),
        );
        let previous = SendMessageW(a.edit, WM_GETFONT, None, None);
        SendMessageW(a.edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
        if previous.0 != 0 {
            let _ = DeleteObject(HGDIOBJ(previous.0 as *mut c_void));
        }
        let placeholder = HSTRING::from(a.placeholder());
        SendMessageW(a.edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(placeholder.as_ptr() as isize)));
        let _ = SetWindowTextW(a.edit, &HSTRING::from(text));
        resize_bar(a);
        let _ = ShowWindow(a.bar_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(a.bar_hwnd);
        let _ = SetFocus(Some(a.edit));
        SendMessageW(a.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}
/// Selected part of a text field.
fn selection(edit: HWND) -> (u32, u32) {
    let (mut start, mut end) = (0u32, 0u32);
    unsafe {
        let (a, b) = (&mut start as *mut u32 as usize, &mut end as *mut u32 as isize);
        SendMessageW(edit, EM_GETSEL, Some(WPARAM(a)), Some(LPARAM(b)));
    }
    (start, end)
}
/// Deletes what is selected, or the word next to the caret.
fn delete_word(edit: HWND, after: bool) {
    let (mut start, mut end) = selection(edit);
    if start == end {
        let text: Vec<u16> = text(edit).encode_utf16().collect();
        (start, end) = word_beside(&text, start as usize, after);
    }
    if start != end {
        let nothing = w!("");
        unsafe {
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(start as usize)), Some(LPARAM(end as isize)));
            SendMessageW(edit, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(nothing.as_ptr() as isize)));
        }
    }
}
/// The word before or after this place, with the spaces and the signs that come after it.
fn word_beside(text: &[u16], at: usize, after: bool) -> (u32, u32) {
    // Halves of a character, such as an emoji, count as letters.
    let is_letter = |c: &u16| char::from_u32(*c as u32).is_none_or(|c| c.is_alphanumeric() || c == '_');
    let at = at.min(text.len());
    if after {
        let word = text[at..].iter().take_while(|c| is_letter(c)).count();
        let rest = text[at + word..].iter().take_while(|c| !is_letter(c)).count();
        (at as u32, (at + word + rest) as u32)
    } else {
        let rest = text[..at].iter().rev().take_while(|c| !is_letter(c)).count();
        let word = text[..at - rest].iter().rev().take_while(|c| is_letter(c)).count();
        ((at - rest - word) as u32, at as u32)
    }
}
pub fn is_caret_at_end(edit: HWND) -> bool {
    let n = unsafe { GetWindowTextLengthW(edit) } as u32;
    selection(edit) == (n, n)
}
/// Adds text at the end of a field and selects it, so that the next key replaces it.
pub fn write_after(edit: HWND, text: &str) {
    let text = HSTRING::from(text);
    unsafe {
        let n = GetWindowTextLengthW(edit) as usize;
        SendMessageW(edit, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(text.as_ptr() as isize)));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(-1)));
    }
}
/// Menu of the address field. No `App` may be borrowed.
unsafe fn open_edit_menu(edit: HWND, lp: LPARAM) -> Result<()> {
    unsafe {
        let bar = GetParent(edit)?;
        let (start, end) = selection(edit);
        let go = with_app(bar, |a| a.paste_name()).flatten();
        let has = |yes: bool| if yes { MF_STRING } else { MF_STRING | MF_GRAYED };
        let menu = CreatePopupMenu()?;
        let add = |id: usize, yes, text: String| AppendMenuW(menu, has(yes), id, &HSTRING::from(text));
        add(1, start != end, i18n::t("cut"))?;
        add(2, start != end, i18n::t("copy"))?;
        add(3, go.is_some(), i18n::t("paste"))?;
        if let Some(text) = go {
            add(4, true, text)?;
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        add(5, GetWindowTextLengthW(edit) > 0, i18n::t("select_all"))?;
        let (mut x, mut y) = point(lp);
        if (x, y) == (-1, -1) {
            // From the keyboard, it opens under the field.
            let mut r = RECT::default();
            GetWindowRect(edit, &mut r)?;
            (x, y) = (r.left, r.bottom);
        }
        let chosen = TrackPopupMenu(menu, menu_style(), x, y, None, bar, None).0;
        let _ = DestroyMenu(menu);
        let send = |m, w, l| {
            SendMessageW(edit, m, Some(WPARAM(w)), Some(LPARAM(l)));
        };
        match chosen {
            1 => send(WM_CUT, 0, 0),
            2 => send(WM_COPY, 0, 0),
            3 => send(WM_PASTE, 0, 0),
            4 => post_to(bar, Event::Action(Action::PasteAndGo)),
            5 => send(EM_SETSEL, 0, -1),
            _ => {}
        }
        Ok(())
    }
}
/// Screen position and size, in pixels.
fn to_screen(a: &App, b: &R) -> (i32, i32, i32, i32) {
    let k = a.dpi / 96.0;
    let px = |v: f32| (v * k).round() as i32;
    let left = if i18n::is_rtl() { client_width(a.hwnd) - px(b.right) } else { px(b.left) };
    let mut p = POINT { x: left, y: px(b.top) };
    unsafe {
        let _ = ClientToScreen(a.hwnd, &mut p);
    }
    (p.x, p.y, px(b.right - b.left), px(b.bottom - b.top))
}
pub fn resize_bar(a: &mut App) {
    let k = a.dpi / 96.0;
    let px = |v: f32| (v * k).round() as i32;
    let b = a.bar_rect();
    let (x, y, w, h) = to_screen(a, &b);
    // Room for the count and the buttons of a search.
    let side = if a.is_searching_page() { 200.0 } else { 51.0 };
    unsafe {
        let rtl = i18n::is_rtl();
        let sides = (WS_EX_RIGHT | WS_EX_RTLREADING).0 as isize;
        let style = GetWindowLongPtrW(a.edit, GWL_EXSTYLE);
        SetWindowLongPtrW(a.edit, GWL_EXSTYLE, if rtl { style | sides } else { style & !sides });
        let left = if rtl { px(side) - px(39.0) } else { px(39.0) };
        let _ = MoveWindow(a.edit, left, px((BAR_HEAD - 20.0) / 2.0), w - px(side), px(20.0), true);
        let _ = SetWindowPos(a.bar_hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(a.bar_hwnd), None, false);
    }
}
pub fn place_popover(a: &App, b: R) {
    let (x, y, w, h) = to_screen(a, &b);
    unsafe {
        let _ = SetWindowPos(a.popover_hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(a.popover_hwnd), None, false);
    }
}
/// Returns the size in pixels.
pub fn place_panel(a: &App, b: R) -> (i32, i32) {
    let (x, y, w, h) = to_screen(a, &b);
    unsafe {
        let _ = SetWindowPos(a.panel_hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    (w, h)
}
pub fn show_panel(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
    }
}
pub fn place_preview(a: &App, b: R) {
    let (x, y, w, h) = to_screen(a, &b);
    unsafe {
        let _ = SetWindowPos(a.preview_hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    repaint(a.preview_hwnd);
}
/// Shows a window that leaves the keyboard where it is.
pub fn show_quietly(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
}
pub fn repaint(h: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
    }
}
pub fn has_focus(h: HWND) -> bool {
    unsafe { GetFocus() == h }
}
/// A window that does not take the mouse leaves it to its parent.
pub fn enable(h: HWND, on: bool) {
    unsafe {
        let _ = EnableWindow(h, on);
    }
}
pub fn is_active(h: HWND) -> bool {
    unsafe { GetActiveWindow() == h }
}
pub fn is_maximized(h: HWND) -> bool {
    unsafe { IsZoomed(h).as_bool() }
}
pub fn set_timer(h: HWND, id: usize, delay: u32) {
    unsafe {
        SetTimer(Some(h), id, delay, None);
    }
}
pub fn stop_timer(h: HWND, id: usize) {
    unsafe {
        let _ = KillTimer(Some(h), id);
    }
}
pub fn is_shift_held() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}
pub fn select_all(edit: HWND) {
    unsafe {
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}
/// A point of a window, in pixels, as a place in another one.
pub fn to_window(from: HWND, to: HWND, (x, y): (i32, i32)) -> (f32, f32) {
    let mut p = POINT { x, y };
    unsafe {
        let _ = ClientToScreen(from, &mut p);
    }
    to_client(to, p.x, p.y)
}
/// Copies a PNG picture, also in the older form that every program reads.
pub fn copy_picture(h: HWND, png: &[u8]) -> Result<()> {
    let (width, height, pixels) = draw::pixels(png)?;
    let mut old = vec![];
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biSizeImage: pixels.len() as u32,
        ..Default::default()
    };
    unsafe {
        old.extend_from_slice(std::slice::from_raw_parts(&header as *const _ as *const u8, size_of_val(&header)));
        // Rows start from the bottom.
        pixels.chunks_exact(width as usize * 4).rev().for_each(|row| old.extend_from_slice(row));
        OpenClipboard(Some(h))?;
        let copied = EmptyClipboard()
            .and_then(|_| put(RegisterClipboardFormatW(w!("PNG")), png))
            .and_then(|_| put(CF_DIB.0 as u32, &old));
        let _ = CloseClipboard();
        copied
    }
}
/// The clipboard must be open.
fn put(format: u32, bytes: &[u8]) -> Result<()> {
    unsafe {
        let m = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(m) as *mut u8;
        if p.is_null() {
            return Err(Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(m);
        // The clipboard now owns the memory.
        SetClipboardData(format, Some(HANDLE(m.0))).map(drop)
    }
}
fn is_ctrl_held() -> bool {
    // Tests hold the key with a file.
    #[cfg(debug_assertions)]
    if let Some(f) = std::env::var_os("LYS_TEST_CTRL") {
        return std::path::Path::new(&f).exists();
    }
    unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 }
}
/// Closes a window once `App` is free again.
pub fn close_soon(h: HWND) {
    post_message(h, WM_CLOSE);
}
pub fn hide(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_HIDE);
    }
}
pub fn show_popover(a: &App) {
    unsafe {
        let _ = ShowWindow(a.popover_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(a.popover_hwnd);
        let _ = SetFocus(Some(a.popover_hwnd));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_the_word_to_delete() {
        let cut = |text: &str, at: usize, after| {
            let v: Vec<u16> = text.encode_utf16().collect();
            let (start, end) = word_beside(&v, at, after);
            String::from_utf16_lossy(&[&v[..start as usize], &v[end as usize..]].concat())
        };
        assert_eq!(cut("zazaze", 6, false), "");
        assert_eq!(cut("one two ", 8, false), "one ");
        assert_eq!(cut("example.com/été", 15, false), "example.com/");
        assert_eq!(cut("one two", 0, true), "two");
        assert_eq!(cut("one two", 7, true), "one two");
        assert_eq!(cut("", 0, false), "");
        assert_eq!(cut("a 😀", 4, false), "a ");
    }
}
