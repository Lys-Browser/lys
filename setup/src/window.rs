//! The only window of the installer, and the thread that works behind it.
use crate::{
    access,
    app::{Act, App, HEIGHT, WIDTH, Zone},
    draw::Canvas,
    i18n::is_rtl,
    install::{End, News, Place},
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    sync::{
        Mutex,
        atomic::{AtomicIsize, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
            LibraryLoader::GetModuleHandleW,
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        },
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, Result, w},
};

const WM_NEWS: u32 = WM_APP + 1;
const WM_SETTLE: u32 = WM_APP + 2;
const WM_SPEAK: u32 = WM_APP + 3;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static CANVAS: RefCell<Option<Canvas>> = const { RefCell::new(None) };
    static TRACKED: Cell<bool> = const { Cell::new(false) };
}
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static NEWS: Mutex<Vec<News>> = Mutex::new(vec![]);

fn window() -> HWND {
    HWND(WINDOW.load(Ordering::Relaxed) as *mut c_void)
}
fn post(m: u32) {
    unsafe {
        let _ = PostMessageW(Some(window()), m, WPARAM(0), LPARAM(0));
    }
}
/// From any thread.
pub fn tell(news: News) {
    if let Ok(mut v) = NEWS.lock() {
        v.push(news);
    }
    post(WM_NEWS);
}
/// Runs on a thread of its own, then tells how it ended.
pub fn work(f: impl FnOnce() -> End + Send + 'static) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        tell(News::Ended(f()));
    });
}
/// Screen readers hear about it once the app is no longer in use.
pub fn screen_changed() {
    post(WM_SPEAK);
}
/// Returns `None` when Windows comes back here while the app is in use.
pub fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}
pub fn open_page(url: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}
fn light(value: PCWSTR, default: u32) -> bool {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let (mut v, mut n) = (default, 4);
    let data = Some(&mut v as *mut _ as *mut c_void);
    let _ = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, value, RRF_RT_REG_DWORD, None, data, Some(&mut n)) };
    v != 0
}
pub fn uses_dark() -> bool {
    #[cfg(debug_assertions)]
    if let Some(theme) = std::env::var_os("LYS_TEST_THEME") {
        return theme == "dark";
    }
    !light(w!("AppsUseLightTheme"), 1)
}
/// Pixels for one unit of the layout.
fn scale(h: HWND) -> f32 {
    unsafe { GetDpiForWindow(h).max(96) as f32 / 96.0 }
}
/// Puts a position of the window in the layout, which is written from left to right.
pub fn to_layout(h: HWND, x: i32, y: i32) -> (f32, f32) {
    let (x, y) = (x as f32 / scale(h), y as f32 / scale(h));
    (if is_rtl() { WIDTH - x } else { x }, y)
}
pub fn pixels(h: HWND, v: f32) -> i32 {
    (v * scale(h)).round() as i32
}

pub fn run(place: Place, uninstall: bool, auto: Option<Vec<String>>, after: Option<u32>) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let updates = auto.is_some() && !uninstall;
        APP.set(Some(App::new(place, uninstall, auto)?));
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: w!("LysSetup"),
            hInstance: module,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        // On the screen where the user is.
        let mut mouse = POINT::default();
        let _ = GetCursorPos(&mut mouse);
        let monitor = MonitorFromPoint(mouse, MONITOR_DEFAULTTOPRIMARY);
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let size = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
        let (l, h, screen) = (size(WIDTH), size(HEIGHT), info.rcWork);
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("LysSetup"),
            &HSTRING::from(with(|a| a.title()).unwrap_or_default()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            (screen.left + screen.right - l) / 2,
            (screen.top + screen.bottom - h) / 2,
            l,
            h,
            None,
            None,
            Some(module),
            None,
        )?;
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
        // Resource ids set in build.rs: the white logo, then the dark one.
        let id = if light(w!("SystemUsesLightTheme"), 0) { 2 } else { 1 };
        if let Ok(icon) = LoadIconW(Some(module), PCWSTR(id as _)) {
            for size in [ICON_BIG, ICON_SMALL] {
                SendMessageW(h, WM_SETICON, Some(WPARAM(size as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
        // Keeps the shadow and the round corners of Windows around a window that paints its own title.
        let shadow = MARGINS { cyTopHeight: 1, ..Default::default() };
        let _ = DwmExtendFrameIntoClientArea(h, &shadow);
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
        follow_theme(h);
        if updates {
            with(|a| a.begin_update(after));
        }
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        // Released here, because COM is no longer usable when thread locals are dropped.
        CANVAS.take();
        APP.take();
    }
    Ok(())
}
fn follow_theme(h: HWND) {
    with(|a| a.follow_theme());
    let dark = uses_dark() as i32;
    unsafe {
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
        let _ = InvalidateRect(Some(h), None, false);
    }
}
fn act(h: HWND, f: impl FnOnce(&mut App) -> Act) {
    unsafe {
        match with(f) {
            Some(Act::Quit) => drop(DestroyWindow(h)),
            Some(Act::Minimize) => drop(ShowWindow(h, SW_MINIMIZE)),
            _ => {
                // The title follows the task.
                let title = with(|a| a.title()).unwrap_or_default();
                let _ = SetWindowTextW(h, &HSTRING::from(title));
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
    }
}
pub fn press(z: Zone) {
    act(window(), |a| a.press(z));
}
fn paint(h: HWND) {
    let mut canvas = CANVAS.take().or_else(|| with(|a| a.canvas(h, 96.0 * scale(h)).ok()).flatten());
    let Some((kept, moving)) = canvas.as_ref().and_then(|c| with(|a| a.paint(c))) else { return };
    if !kept {
        canvas = None;
    }
    CANVAS.set(canvas);
    if moving || !kept {
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
    post(WM_SETTLE);
}

extern "system" fn procedure(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let point = |l: LPARAM| ((l.0 & 0xFFFF) as i16 as i32, (l.0 >> 16 & 0xFFFF) as i16 as i32);
    let handled = LRESULT(0);
    unsafe {
        match m {
            // The window paints its whole surface, title included.
            WM_NCCALCSIZE if wp.0 != 0 => return handled,
            WM_NCHITTEST => {
                let (x, y) = point(lp);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(h, &mut p);
                let (x, y) = to_layout(h, p.x, p.y);
                let free = with(|a| a.at(x, y)).is_none_or(|z| z == Zone::None);
                return LRESULT(if y < 40.0 && free { HTCAPTION } else { HTCLIENT } as isize);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let _ = ValidateRect(Some(h), None);
                paint(h);
                return handled;
            }
            WM_SIZE => {
                CANVAS.with_borrow(|c| c.iter().for_each(|c| c.resize()));
                return handled;
            }
            WM_DPICHANGED => {
                CANVAS.take();
                let a = &*(lp.0 as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(h, None, a.left, a.top, a.right - a.left, a.bottom - a.top, flags);
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => follow_theme(h),
            WM_MOUSEMOVE => {
                let (x, y) = point(lp);
                let (x, y) = to_layout(h, x, y);
                with(|a| a.hover = a.at(x, y));
                if !TRACKED.replace(true) {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                }
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_MOUSELEAVE => {
                TRACKED.set(false);
                with(|a| (a.hover, a.pressed) = (Zone::None, Zone::None));
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point(lp);
                let (x, y) = to_layout(h, x, y);
                with(|a| (a.pressed, a.keyboard) = (a.at(x, y), false));
                SetCapture(h);
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_LBUTTONUP => {
                let (x, y) = point(lp);
                let (x, y) = to_layout(h, x, y);
                let _ = ReleaseCapture();
                act(h, |a| {
                    let z = std::mem::replace(&mut a.pressed, Zone::None);
                    if z != Zone::None && a.at(x, y) == z { a.press(z) } else { Act::Nothing }
                });
                return handled;
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let link = with(|a| a.hover == Zone::Link).unwrap_or_default();
                if let Ok(c) = LoadCursorW(None, if link { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(c));
                    return LRESULT(1);
                }
            }
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(wp.0 as u16);
                let back = GetKeyState(VK_SHIFT.0 as i32) < 0;
                match key {
                    VK_TAB => drop(with(|a| a.move_focus(back))),
                    VK_DOWN | VK_RIGHT => drop(with(|a| a.move_focus(false))),
                    VK_UP | VK_LEFT => drop(with(|a| a.move_focus(true))),
                    // Held down, the key must not press the buttons of the next screen too.
                    VK_RETURN | VK_SPACE if lp.0 >> 30 & 1 == 0 => act(h, |a| a.press(a.focus)),
                    VK_ESCAPE => act(h, |a| a.escape()),
                    _ => return DefWindowProcW(h, m, wp, lp),
                }
                let _ = InvalidateRect(Some(h), None, false);
                access::announce(h);
                return handled;
            }
            WM_NEWS => {
                let news = NEWS.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
                for n in news {
                    if with(|a| a.receive(n)) == Some(false) {
                        let _ = DestroyWindow(h);
                        return handled;
                    }
                }
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_SETTLE => {
                if with(|a| a.settle()) == Some(false) {
                    let _ = DestroyWindow(h);
                }
                return handled;
            }
            WM_SPEAK => {
                access::announce(h);
                let _ = InvalidateRect(Some(h), None, false);
                return handled;
            }
            WM_GETOBJECT => {
                if let Some(answer) = access::answer(h, wp, lp) {
                    return answer;
                }
            }
            WM_CLOSE => {
                act(h, |a| a.press(Zone::Close));
                return handled;
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return handled;
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}
