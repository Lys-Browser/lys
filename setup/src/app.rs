//! The screens of the installer: what they show, and what their buttons do.
use crate::{
    colors::{self, DEFAULT_HUE, DEFAULT_INTENSITY, Theme},
    draw::{Canvas, Painter, R, contains, r},
    i18n::{is_rtl, t},
    install::{self, End, Failure, News, Place, Step, VERSION, number},
    motion::{self, Key, Motion, QUICK, SLOW, SMOOTH, fade, mix},
    running, window,
};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use windows::{
    Win32::Graphics::{Direct2D::Common::D2D1_COLOR_F, DirectWrite::*},
    core::{Result, w},
};

pub const WIDTH: f32 = 600.0;
pub const HEIGHT: f32 = 400.0;
const BAR: f32 = 40.0;
const FOOT: f32 = 68.0;
const LICENSE: &str = "https://github.com/Lys-Browser/lys/blob/main/LICENSE";
/// Seconds that the lily takes to follow the work, which is often too short to be seen.
const FILLING: f32 = 0.25;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Zone {
    None,
    Minimize,
    Close,
    /// Choices of a screen.
    First,
    Second,
    Check,
    /// Buttons at the bottom, from the start to the end.
    Link,
    Other,
    Main,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Task {
    Install,
    Repair,
    Update,
    Uninstall,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Welcome,
    /// This version is already there.
    Installed,
    Update,
    /// A newer version is already there.
    Newer,
    Uninstall,
    /// Lys has to close first.
    Open,
    Working,
    Done,
    Partial,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum Font {
    Name,
    Title,
    Heading,
    Body,
    Small,
}
/// Each font is there twice: from the start of the line, and centered.
struct Fonts([[IDWriteTextFormat; 2]; 5]);
impl Fonts {
    fn new(d: &Painter) -> Result<Self> {
        let (bold, normal) = (DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_WEIGHT_NORMAL);
        let mut family = [0u16; 64];
        unsafe { d.text.GetFontFamilyName(&mut family)? };
        let make = |size: f32, weight, centered: bool| -> Result<IDWriteTextFormat> {
            let (name, plain, normal) =
                (windows::core::PCWSTR(family.as_ptr()), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
            unsafe {
                let f = d.dw.CreateTextFormat(name, None, weight, plain, normal, size, w!(""))?;
                if centered {
                    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                }
                if is_rtl() {
                    f.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT)?;
                }
                Ok(f)
            }
        };
        let both = |size, weight| Result::Ok([make(size, weight, false)?, make(size, weight, true)?]);
        Ok(Fonts([both(30.0, bold)?, both(24.0, bold)?, both(20.0, bold)?, both(14.0, normal)?, both(12.5, normal)?]))
    }
    fn get(&self, f: Font, centered: bool) -> &IDWriteTextFormat {
        &self.0[f as usize][centered as usize]
    }
}

#[derive(Clone)]
enum Part {
    /// Its color fills it from the bottom, from 0 to 1.
    Lily(f32),
    Text(Font, String, Ink),
    Button(String, Look),
    Link(String),
    /// `many` draws a box and not a circle.
    Choice {
        title: String,
        detail: String,
        on: bool,
        many: bool,
    },
    Check(String, bool),
    Note(&'static str, String),
    /// A glyph in a circle, for bad news or not.
    Sign(&'static str, bool),
    Progress(f32),
    /// Something goes on, but nobody knows how far it is.
    Waiting,
    /// Covers the screen under a question, then its panel.
    Shade,
    Panel,
    Glyph(&'static str),
}
#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Strong,
    Muted,
}
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Main,
    Danger,
    Plain,
}
#[derive(Clone)]
pub struct Item {
    pub zone: Zone,
    pub area: R,
    part: Part,
    centered: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    Text,
    Button,
    Link,
    Radio(bool),
    Check(bool),
    Progress,
}
/// What screen readers know about an item.
pub struct Node {
    pub zone: Zone,
    pub name: String,
    pub role: Role,
    pub area: R,
    pub focused: bool,
}

/// What the window has to do after a click.
#[derive(PartialEq, Debug)]
pub enum Act {
    Nothing,
    Minimize,
    Quit,
}

pub struct App {
    d: Painter,
    fonts: Fonts,
    place: Place,
    installed: Option<String>,
    /// Asked by Lys: goes through without a question, then opens it again with these arguments.
    auto: Option<Vec<String>>,
    /// Started to uninstall, from the list of apps of Windows.
    only_uninstall: bool,
    screen: Screen,
    task: Task,
    repair: bool,
    data: bool,
    open: bool,
    closing: bool,
    not_closed: bool,
    step: Step,
    share: f32,
    can_stop: bool,
    asks_stop: bool,
    /// The work is over, but the lily is not full yet.
    ended: Option<End>,
    failure: Option<Failure>,
    missed: Vec<Step>,
    stop: Arc<AtomicBool>,
    pub hover: Zone,
    pub pressed: Zone,
    pub focus: Zone,
    /// The keyboard was used last, so the focus shows.
    pub keyboard: bool,
    m: Motion,
    /// Changes with each screen, whose content then appears again.
    entered: u64,
    shown: Cell<f32>,
    /// Moves what waits.
    start: Instant,
    theme: Theme,
}

impl App {
    pub fn new(place: Place, uninstall: bool, auto: Option<Vec<String>>) -> Result<Self> {
        let d = Painter::new()?;
        d.follow_direction();
        let installed = place.installed();
        let screen = match &installed {
            _ if uninstall => Screen::Uninstall,
            None => Screen::Welcome,
            Some(v) if v == VERSION => Screen::Installed,
            Some(v) if number(v) > number(VERSION) => Screen::Newer,
            Some(_) => Screen::Update,
        };
        Ok(App {
            fonts: Fonts::new(&d)?,
            d,
            place,
            installed,
            auto,
            only_uninstall: uninstall,
            screen,
            task: if uninstall { Task::Uninstall } else { Task::Install },
            repair: true,
            data: false,
            open: true,
            closing: false,
            not_closed: false,
            step: Step::Files,
            share: 0.0,
            can_stop: false,
            asks_stop: false,
            ended: None,
            failure: None,
            missed: vec![],
            stop: Arc::default(),
            hover: Zone::None,
            pressed: Zone::None,
            focus: Zone::Main,
            keyboard: false,
            m: Motion::default(),
            entered: 0,
            shown: Cell::new(0.0),
            start: Instant::now(),
            theme: theme(),
        })
    }
    pub fn canvas(&self, h: windows::Win32::Foundation::HWND, dpi: f32) -> Result<Canvas> {
        self.d.canvas(h, dpi, false)
    }
    /// Light, dark or contrast, as Windows.
    pub fn follow_theme(&mut self) {
        self.theme = theme();
    }
    pub fn title(&self) -> String {
        t(if self.task == Task::Uninstall || self.screen == Screen::Uninstall { "title_uninstall" } else { "title" })
    }

    // Work
    /// Lys asked for the update, so nothing is left to ask. `after` is the copy that is closing.
    pub fn begin_update(&mut self, after: Option<u32>) {
        self.task = Task::Update;
        self.go(Screen::Working);
        self.close_lys(after);
    }
    fn removes_data(&self) -> bool {
        self.task == Task::Uninstall && self.data
    }
    fn begin(&mut self, task: Task) {
        self.task = task;
        (self.closing, self.not_closed) = (false, false);
        if running::any(&self.place.dir, self.removes_data()) {
            return self.go(Screen::Open);
        }
        self.run();
    }
    fn close_lys(&mut self, after: Option<u32>) {
        (self.closing, self.not_closed) = (true, false);
        let (dir, everywhere) = (self.place.dir.clone(), self.removes_data());
        std::thread::spawn(move || {
            if let Some(process) = after {
                running::wait_for(process);
            }
            window::tell(News::Closed(running::close(&dir, everywhere)));
        });
    }
    fn run(&mut self) {
        (self.step, self.share, self.ended, self.failure) = (Step::Files, 0.0, None, None);
        self.shown.set(0.0);
        (self.can_stop, self.asks_stop, self.stop) = (self.task != Task::Uninstall, false, Arc::default());
        if self.screen != Screen::Working {
            self.go(Screen::Working);
        }
        let (place, task, data, stop) = (self.place.clone(), self.task, self.data, self.stop.clone());
        window::work(move || match task {
            Task::Uninstall => install::uninstall(&place, data, &window::tell),
            _ => install::install(&place, task != Task::Update, &window::tell, &stop),
        });
    }
    /// Returns false when there is nothing left to show.
    pub fn receive(&mut self, news: News) -> bool {
        match news {
            News::Step(s) => {
                self.step = s;
                // This one can take minutes.
                if s == Step::Engine {
                    window::screen_changed();
                }
            }
            News::Share(x) => self.share = x,
            News::Committed => (self.can_stop, self.asks_stop) = (false, false),
            News::Closed(true) => {
                self.closing = false;
                self.run();
            }
            News::Closed(false) => {
                (self.closing, self.not_closed) = (false, true);
                self.go(Screen::Open);
            }
            News::Ended(End::Stopped) => return false,
            News::Ended(End::Failed(f)) => {
                (self.can_stop, self.asks_stop, self.failure) = (false, false, Some(f));
                self.go(Screen::Failed);
            }
            News::Ended(end) => {
                self.share = 1.0;
                // The screen of a step that was tried again has no lily to fill.
                if self.screen == Screen::Working { self.ended = Some(end) } else { self.finish(end) }
            }
        }
        true
    }
    fn finish(&mut self, end: End) {
        match end {
            End::Partial(missed) => {
                self.missed = missed;
                self.go(Screen::Partial);
            }
            _ => self.go(Screen::Done),
        }
    }
    /// Goes on once the lily is full. Returns false when the window can close.
    pub fn settle(&mut self) -> bool {
        if self.shown.get() < 1.0 || self.screen != Screen::Working {
            return true;
        }
        let Some(end) = self.ended.take() else { return true };
        self.finish(end);
        if let (Screen::Done, Some(arguments)) = (self.screen, &self.auto) {
            self.place.open(arguments);
            return false;
        }
        true
    }
    fn go(&mut self, screen: Screen) {
        self.screen = screen;
        self.entered += 1;
        (self.hover, self.pressed, self.focus) = (Zone::None, Zone::None, Zone::Main);
        window::screen_changed();
    }

    // Clicks
    pub fn press(&mut self, z: Zone) -> Act {
        if self.asks_stop {
            match z {
                Zone::Other => self.stop.store(true, Ordering::Relaxed),
                Zone::Minimize => return Act::Minimize,
                _ => {}
            }
            self.asks_stop = false;
            return Act::Nothing;
        }
        match (z, self.screen) {
            (Zone::Minimize, _) => return Act::Minimize,
            (Zone::Close, Screen::Working) => {
                self.asks_stop = self.can_stop;
                self.focus = Zone::Main;
            }
            (Zone::Close, _) => return Act::Quit,

            (Zone::First, _) => (self.repair, self.focus) = (true, z),
            (Zone::Second, _) => (self.repair, self.focus) = (false, z),
            (Zone::Check, Screen::Uninstall) => self.data = !self.data,
            (Zone::Check, _) => self.open = !self.open,

            (Zone::Link, Screen::Welcome) => window::open_page(LICENSE),
            (Zone::Link, _) => return self.open_and_quit(),

            (Zone::Main, Screen::Welcome) => self.begin(Task::Install),
            (Zone::Main, Screen::Installed) if self.repair => self.begin(Task::Repair),
            (Zone::Main, Screen::Installed) => self.go(Screen::Uninstall),
            (Zone::Main, Screen::Update) => self.begin(Task::Update),
            (Zone::Main, Screen::Newer) => return self.open_and_quit(),
            (Zone::Main, Screen::Uninstall) => self.begin(Task::Uninstall),
            (Zone::Main, Screen::Open) if !self.closing => self.close_lys(None),
            (Zone::Main, Screen::Done) if self.task != Task::Uninstall && self.open => return self.open_and_quit(),
            (Zone::Main, Screen::Done) => return Act::Quit,
            (Zone::Main, Screen::Partial) => {
                let (place, missed, fresh) = (self.place.clone(), self.missed.clone(), self.task != Task::Update);
                window::work(move || match install::finish(&place, &missed, fresh, &|_| {}) {
                    missed if missed.is_empty() => End::Done,
                    missed => End::Partial(missed),
                });
            }
            (Zone::Main, Screen::Failed) => self.begin(self.task),

            (Zone::Other, Screen::Newer) => self.begin(Task::Install),
            (Zone::Other, Screen::Partial) => self.go(Screen::Done),
            (Zone::Other, Screen::Uninstall) if !self.only_uninstall => {
                self.task = Task::Install;
                self.go(Screen::Installed);
            }
            (Zone::Other, _) => return Act::Quit,
            _ => {}
        }
        Act::Nothing
    }
    fn open_and_quit(&self) -> Act {
        self.place.open(self.auto.as_deref().unwrap_or_default());
        Act::Quit
    }
    pub fn escape(&mut self) -> Act {
        if self.asks_stop { self.press(Zone::Main) } else { self.press(Zone::Close) }
    }
    /// Moves the focus of the keyboard to the next item that can be used.
    pub fn move_focus(&mut self, back: bool) {
        let mut zones: Vec<_> = self.items().into_iter().map(|i| i.zone).collect();
        zones.retain(|z| !matches!(z, Zone::None | Zone::Minimize | Zone::Close));
        if back {
            zones.reverse();
        }
        let next = zones.iter().position(|z| *z == self.focus).map_or(0, |i| (i + 1) % zones.len());
        self.keyboard = true;
        self.focus = zones.get(next).copied().unwrap_or(Zone::None);
    }
    pub fn at(&self, x: f32, y: f32) -> Zone {
        let hit = self.items().into_iter().rev().find(|i| i.zone != Zone::None && contains(&i.area, x, y));
        hit.map_or(Zone::None, |i| i.zone)
    }

    // Layout
    fn height(&self, f: Font, text: &str, width: f32) -> f32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let layout = self.d.dw.CreateTextLayout(&text, self.fonts.get(f, false), width, 1000.0);
            let _ = layout.and_then(|l| l.GetMetrics(&mut m));
        }
        m.height.ceil()
    }
    fn part_height(&self, part: &Part, width: f32) -> f32 {
        match part {
            Part::Lily(_) => 92.0,
            Part::Text(f, text, _) => self.height(*f, text, width),
            Part::Choice { title, detail, .. } => {
                28.0 + self.height(Font::Body, title, width - 60.0) + self.height(Font::Small, detail, width - 60.0)
            }
            Part::Note(_, text) => self.height(Font::Small, text, width - 28.0).max(18.0),
            Part::Sign(..) => 56.0,
            Part::Progress(_) | Part::Waiting => 4.0,
            _ => 24.0,
        }
    }
    /// Puts parts under each other, in the middle of what the title and the buttons leave. Each one comes with the
    /// space above it.
    fn column(&self, centered: bool, bottom: f32, parts: Vec<(f32, Zone, Part)>) -> Vec<Item> {
        let width = if centered { 420.0 } else { WIDTH - 80.0 };
        let total: f32 = parts.iter().map(|(gap, _, p)| gap + self.part_height(p, width)).sum();
        let mut y = BAR + ((HEIGHT - bottom - BAR - total) / 2.0).max(8.0);
        let place = |(gap, zone, part): (f32, Zone, Part)| {
            let h = self.part_height(&part, width);
            let l = match part {
                Part::Lily(_) | Part::Sign(..) => h,
                Part::Progress(_) | Part::Waiting => 260.0,
                _ => width,
            };
            let x = if centered { (WIDTH - l) / 2.0 } else { 40.0 };
            y += gap + h;
            Item { zone, area: r(x, y - h, l, h), part, centered }
        };
        parts.into_iter().map(place).collect()
    }
    /// The buttons at the bottom, the main one at the end.
    fn foot(&self, v: &mut Vec<Item>, start: Option<(Zone, Part)>, other: Option<&str>, main: &str, look: Look) {
        let y = HEIGHT - FOOT + (FOOT - 40.0) / 2.0;
        let mut x = WIDTH - 16.0;
        let main = self.button(&mut x, y, (Zone::Main, main, look));
        let other = other.map(|o| self.button(&mut x, y, (Zone::Other, o, Look::Plain)));
        if let Some((zone, part)) = start {
            let text = match &part {
                Part::Link(s) => self.d.measure(s, &self.d.small) + 8.0,
                Part::Check(s, _) => self.d.measure(s, &self.d.text) + 34.0,
                _ => 0.0,
            };
            v.push(Item { zone, area: r(20.0, y, text.min(x - 24.0), 40.0), part, centered: false });
        }
        v.extend(other);
        v.push(main);
    }
    /// Puts a button before `x`, and moves `x` to the start of it.
    fn button(&self, x: &mut f32, y: f32, (zone, text, look): (Zone, &str, Look)) -> Item {
        let text = t(text);
        let width = (self.d.measure(&text, &self.d.bold) + 36.0).max(88.0);
        *x -= width + 8.0;
        Item { zone, area: r(*x + 8.0, y, width, 40.0), part: Part::Button(text, look), centered: true }
    }
    pub fn items(&self) -> Vec<Item> {
        let mut v = self.screen_items();
        if self.asks_stop {
            self.ask_to_stop(&mut v);
        }
        for (zone, x, glyph) in [(Zone::Minimize, 92.0, "\u{E921}"), (Zone::Close, 46.0, "\u{E8BB}")] {
            v.push(Item { zone, area: r(WIDTH - x, 0.0, 46.0, 32.0), part: Part::Glyph(glyph), centered: true });
        }
        v
    }
    fn screen_items(&self) -> Vec<Item> {
        let text = |gap, f, s: String| (gap, Zone::None, Part::Text(f, s, Ink::Muted));
        let strong = |gap, f, key: &str| (gap, Zone::None, Part::Text(f, t(key), Ink::Strong));
        let muted = |gap, f, key: &str| text(gap, f, t(key));
        let lily = (0.0, Zone::None, Part::Lily(1.0));
        let sign = |glyph, bad| (0.0, Zone::None, Part::Sign(glyph, bad));
        let versions = |key: &str, a: &str, b: &str| t(key).replace("{0}", a).replace("{1}", b);
        let old = self.installed.as_deref().unwrap_or_default();
        let open = || Some((Zone::Link, Part::Link(t("open"))));
        let removing = self.task == Task::Uninstall;

        // What the screen says, whether it is centered, then its buttons.
        let (parts, centered, (start, other, main, look)) = match self.screen {
            Screen::Welcome => {
                let license = format!("{} · {}", versions("version", VERSION, ""), t("license"));
                let name = (10.0, Zone::None, Part::Text(Font::Name, "Lys".into(), Ink::Strong));
                (
                    vec![lily, name, muted(4.0, Font::Body, "about"), muted(16.0, Font::Small, "no_admin")],
                    true,
                    (Some((Zone::Link, Part::Link(license))), Some("cancel"), "install", Look::Main),
                )
            }
            Screen::Installed => {
                let choice = |gap, zone, title: &str, detail: &str, on| {
                    (gap, zone, Part::Choice { title: t(title), detail: t(detail), on, many: false })
                };
                let title = Part::Text(Font::Heading, versions("installed", old, ""), Ink::Strong);
                (
                    vec![
                        (0.0, Zone::None, title),
                        muted(4.0, Font::Body, "what_to_do"),
                        choice(18.0, Zone::First, "repair", "repair_detail", self.repair),
                        choice(8.0, Zone::Second, "uninstall", "uninstall_detail", !self.repair),
                    ],
                    false,
                    (open(), Some("cancel"), "continue", Look::Main),
                )
            }
            Screen::Update => (
                vec![
                    lily,
                    strong(14.0, Font::Title, "update_ready"),
                    text(8.0, Font::Body, versions("update_detail", old, VERSION)),
                    muted(4.0, Font::Body, "data_stays"),
                ],
                true,
                (open(), Some("later"), "update", Look::Main),
            ),
            Screen::Newer => (
                vec![
                    sign("\u{E946}", false),
                    strong(16.0, Font::Heading, "newer"),
                    text(8.0, Font::Body, versions("newer_detail", old, VERSION)),
                ],
                false,
                (None, Some("install_anyway"), "open", Look::Main),
            ),
            Screen::Uninstall => {
                let data = Part::Choice { title: t("data"), detail: t("data_detail"), on: self.data, many: true };
                let parts = vec![
                    strong(0.0, Font::Heading, "uninstall_ask"),
                    muted(6.0, Font::Body, "uninstall_about"),
                    (20.0, Zone::Check, data),
                    (16.0, Zone::None, Part::Note("\u{E946}", t("data_kept"))),
                ];
                (parts, false, (None, Some("cancel"), "uninstall", Look::Danger))
            }
            Screen::Open => {
                let mut parts =
                    vec![lily, strong(14.0, Font::Title, "lys_open"), muted(8.0, Font::Body, "lys_open_detail")];
                if self.not_closed {
                    parts.push((16.0, Zone::None, Part::Note("\u{E7BA}", t("not_closed"))));
                }
                let main = match () {
                    _ if self.closing => "closing",
                    _ if self.not_closed => "retry",
                    _ => "close_lys",
                };
                (parts, true, (None, Some("cancel"), main, Look::Main))
            }
            Screen::Working => return self.working(),
            Screen::Done => {
                let (title, detail) = match self.task {
                    Task::Install => ("done_install", t("done_install_detail")),
                    Task::Repair => ("done_repair", t("data_stays")),
                    Task::Update => ("done_update", versions("done_update_detail", VERSION, "")),
                    Task::Uninstall if self.data => ("done_uninstall", t("data_gone")),
                    Task::Uninstall => ("done_uninstall", t("data_waits")),
                };
                let first = if removing { sign("\u{E73E}", false) } else { lily };
                let check = (!removing).then(|| (Zone::Check, Part::Check(t("open_now"), self.open)));
                (
                    vec![first, strong(16.0, Font::Title, title), text(8.0, Font::Body, detail)],
                    true,
                    (check, None, if removing { "close" } else { "finish" }, Look::Main),
                )
            }
            Screen::Partial => {
                let name = |s: &Step| t(if *s == Step::Links { "step_links" } else { "step_windows" });
                let missed = self.missed.iter().map(name).collect::<Vec<_>>().join(", ");
                (
                    vec![
                        sign("\u{E7BA}", true),
                        strong(16.0, Font::Heading, "partial"),
                        text(8.0, Font::Body, versions("partial_detail", &missed, "")),
                    ],
                    false,
                    (None, Some("finish_anyway"), "retry", Look::Main),
                )
            }
            Screen::Failed => {
                let failed = if removing { "failed_uninstall" } else { "failed_install" };
                let (title, detail, more) = match &self.failure {
                    Some(Failure::DiskFull) => ("disk_full", "disk_full_detail", String::new()),
                    Some(Failure::Blocked(f)) => ("blocked", "blocked_detail", f.display().to_string()),
                    Some(Failure::Busy(f)) => ("busy", "busy_detail", f.display().to_string()),
                    Some(Failure::Engine) => ("engine", "engine_detail", String::new()),
                    Some(Failure::Other(e)) => (failed, "failed_detail", e.clone()),
                    None => (failed, "failed_detail", String::new()),
                };
                let mut parts =
                    vec![sign("\u{E7BA}", true), strong(16.0, Font::Heading, title), muted(8.0, Font::Body, detail)];
                if !more.is_empty() {
                    parts.push(text(12.0, Font::Small, more));
                }
                (parts, false, (None, Some("close"), "retry", Look::Main))
            }
        };
        let mut v = self.column(centered, FOOT, parts);
        self.foot(&mut v, start, other, main, look);
        v
    }
    fn working(&self) -> Vec<Item> {
        let removing = self.task == Task::Uninstall;
        let title = match self.task {
            Task::Install => "installing",
            Task::Repair => "repairing",
            Task::Update => "updating",
            Task::Uninstall => "uninstalling",
        };
        let step = match self.step {
            _ if self.closing => "closing",
            Step::Engine => "step_engine",
            Step::Files if removing => "step_remove",
            Step::Files => "step_files",
            Step::Links => "step_links",
            Step::Windows => "step_windows",
            Step::Data => "step_data",
        };
        let shown = self.shown.get();
        let progress = if self.waits() { Part::Waiting } else { Part::Progress(shown) };
        // The lily fills while Lys arrives, and empties while it leaves.
        let parts = vec![
            (0.0, Zone::None, Part::Lily(if removing { 1.0 - shown } else { shown })),
            (16.0, Zone::None, Part::Text(Font::Title, t(title), Ink::Strong)),
            (6.0, Zone::None, Part::Text(Font::Body, t(step), Ink::Muted)),
            (22.0, Zone::None, progress),
        ];
        self.column(true, 12.0, parts)
    }
    fn waits(&self) -> bool {
        self.screen == Screen::Working && self.step == Step::Engine && !self.closing
    }
    fn ask_to_stop(&self, v: &mut Vec<Item>) {
        // Nothing under the question can be used.
        v.iter_mut().for_each(|i| i.zone = Zone::None);
        let mut add = |area, part| v.push(Item { zone: Zone::None, area, part, centered: false });
        let (title, detail) = (t("stop_ask"), t("stop_detail"));
        let (a, b) = (self.height(Font::Heading, &title, 336.0), self.height(Font::Body, &detail, 336.0));
        let h = a + b + 112.0;
        let (x, y) = ((WIDTH - 384.0) / 2.0, BAR + (HEIGHT - BAR - h) / 2.0);
        add(r(0.0, BAR, WIDTH, HEIGHT - BAR), Part::Shade);
        add(r(x, y, 384.0, h), Part::Panel);
        add(r(x + 24.0, y + 24.0, 336.0, a), Part::Text(Font::Heading, title, Ink::Strong));
        add(r(x + 24.0, y + 30.0 + a, 336.0, b), Part::Text(Font::Body, detail, Ink::Muted));
        let (mut end, y) = (x + 384.0 - 24.0, y + h - 64.0);
        let main = self.button(&mut end, y, (Zone::Main, "go_on", Look::Main));
        v.push(self.button(&mut end, y, (Zone::Other, "stop", Look::Plain)));
        v.push(main);
    }
    pub fn nodes(&self) -> Vec<Node> {
        let node = |i: Item| {
            let (name, role) = match i.part {
                Part::Text(_, s, _) | Part::Note(_, s) => (s, Role::Text),
                Part::Button(s, _) => (s, Role::Button),
                Part::Link(s) => (s, Role::Link),
                Part::Choice { title, detail, on, many } => {
                    (format!("{title}. {detail}"), if many { Role::Check(on) } else { Role::Radio(on) })
                }
                Part::Check(s, on) => (s, Role::Check(on)),
                Part::Progress(x) => (format!("{} %", (x * 100.0).round()), Role::Progress),
                Part::Glyph(_) => (t(if i.zone == Zone::Close { "close" } else { "minimize" }), Role::Button),
                Part::Lily(_) | Part::Sign(..) | Part::Waiting | Part::Shade | Part::Panel => return None,
            };
            Some(Node { zone: i.zone, name, role, area: i.area, focused: i.zone != Zone::None && i.zone == self.focus })
        };
        self.items().into_iter().filter_map(node).collect()
    }

    // Painting
    /// Returns false when the canvas must be made again. The second value tells whether something still moves.
    pub fn paint(&self, tl: &Canvas) -> (bool, bool) {
        let (d, c, m) = (&self.d, &self.theme, &self.m);
        m.begin(!motion::allowed());
        if self.screen == Screen::Working {
            self.shown.set(m.ease(Key::Progress, 0.0, self.share, FILLING));
        }
        let come = m.ease(Key::Appear(self.entered), 0.0, 1.0, SLOW);
        tl.begin(c.base);
        d.logo(tl, 13.0, 11.0, 18.0, c.accent);
        tl.text(&self.title(), r(40.0, 0.0, WIDTH - 150.0, BAR), &d.small, c.muted);
        for i in self.items() {
            let a = i.area;
            let fixed = matches!(i.part, Part::Glyph(_) | Part::Shade | Part::Panel) || self.asks_stop;
            let y = if fixed || a.top >= HEIGHT - FOOT { 0.0 } else { 8.0 * (1.0 - come) };
            tl.opacity(if fixed { 1.0 } else { come });
            self.paint_item(tl, &i, R { top: a.top + y, bottom: a.bottom + y, ..a });
        }
        tl.opacity(1.0);
        tl.zoom(R::default(), 1.0);
        let moving = m.end() || self.waits() && motion::allowed();
        (tl.end(), moving)
    }
    fn paint_item(&self, tl: &Canvas, i: &Item, a: R) {
        let (d, c, m, z) = (&self.d, &self.theme, &self.m, i.zone);
        let (width, middle) = (a.right - a.left, (a.top + a.bottom) / 2.0);
        let hover = m.switch(Key::Hover(z), z != Zone::None && self.hover == z, SMOOTH);
        let press = m.switch(Key::Press(z), z != Zone::None && self.pressed == z, QUICK);
        let sunk = matches!(i.part, Part::Button(..) | Part::Choice { .. });
        tl.zoom(a, if sunk { 1.0 - (5.0 / width).min(0.04) * press } else { 1.0 });
        let write = |f, s: &str, a: R, ink| {
            let color = if ink == Ink::Strong { c.ink } else { c.muted };
            tl.text(s, a, self.fonts.get(f, i.centered), color);
        };
        let ring = |a: R, radius: f32| {
            if self.keyboard && z != Zone::None && self.focus == z {
                let a = R { left: a.left - 4.0, top: a.top - 4.0, right: a.right + 4.0, bottom: a.bottom + 4.0 };
                tl.outline(a, radius + 4.0, 2.0, c.ink);
            }
        };
        // The box or the circle in front of a choice.
        let mark = |x: f32, y: f32, on: bool, many: bool| {
            let (a, radius) = (r(x, y, 20.0, 20.0), if many { 5.0 } else { 10.0 });
            let full = m.switch(Key::On(z), on, SMOOTH);
            tl.outline(a, radius, 1.5, mix(c.muted, c.accent, full));
            tl.fill(a, radius, fade(c.accent, full));
            if many {
                tl.text("\u{E73E}", a, &d.tiny, fade(c.base, full));
            } else {
                tl.fill(r(x + 6.0, y + 6.0, 8.0, 8.0), 4.0, fade(c.base, full));
            }
            full
        };
        match &i.part {
            Part::Lily(full) => {
                if *full < 1.0 {
                    d.logo(tl, a.left, a.top, width, fade(c.muted, 0.25));
                }
                tl.clip(Some(R { top: a.bottom - width * full, ..a }));
                d.logo(tl, a.left, a.top, width, c.accent);
                tl.clip(None);
            }
            Part::Text(f, s, ink) => write(*f, s, a, *ink),
            Part::Button(s, look) => {
                let waits = self.closing && self.screen == Screen::Open && z == Zone::Main;
                let (back, ink) = match look {
                    Look::Main => (mix(c.ink, c.base, 0.12 * hover), c.base),
                    Look::Danger => (mix(c.danger, c.ink, 0.12 * hover), c.base),
                    Look::Plain => (mix(c.raised, c.ink, 0.08 * hover), c.ink),
                };
                tl.fill(a, 12.0, fade(back, if waits { 0.5 } else { 1.0 }));
                tl.text(s, r(a.left + 8.0, a.top, width - 16.0, 40.0), &d.center, ink);
                ring(a, 12.0);
            }
            Part::Link(s) => {
                tl.text(s, a, &d.small, mix(c.muted, c.ink, hover));
                ring(r(a.left, a.top + 8.0, width, 24.0), 4.0);
            }
            Part::Choice { title, detail, on, many } => {
                tl.fill(a, 12.0, mix(c.field, c.surface, hover));
                let full = mark(a.left + 16.0, a.top + 14.0, *on, *many);
                tl.outline(a, 12.0, 1.5, fade(c.accent, full));
                let x = a.left + 48.0;
                let h = self.height(Font::Body, title, width - 60.0);
                write(Font::Body, title, r(x, a.top + 13.0, width - 60.0, h), Ink::Strong);
                write(Font::Small, detail, r(x, a.top + 15.0 + h, width - 60.0, a.bottom - a.top), Ink::Muted);
                ring(a, 12.0);
            }
            Part::Check(s, on) => {
                mark(a.left, middle - 10.0, *on, true);
                tl.text(s, r(a.left + 30.0, a.top, width - 30.0, a.bottom - a.top), &d.text, c.ink);
                ring(r(a.left, a.top + 6.0, width, 28.0), 6.0);
            }
            Part::Note(g, s) => {
                tl.text(g, r(a.left, a.top, 18.0, 18.0), &d.icon, c.muted);
                let a = r(a.left + 28.0, a.top, width - 28.0, a.bottom - a.top);
                tl.text(s, a, self.fonts.get(Font::Small, false), c.muted);
            }
            Part::Sign(g, bad) => {
                let color = if *bad { c.danger } else { c.accent };
                tl.fill(a, 28.0, fade(color, 0.14));
                tl.zoom(a, 1.5);
                tl.text(g, a, &d.icon, color);
            }
            Part::Progress(x) => {
                tl.fill(a, 2.0, fade(c.ink, 0.12));
                tl.fill(r(a.left, a.top, width * x, 4.0), 2.0, c.accent);
            }
            Part::Waiting => {
                tl.fill(a, 2.0, fade(c.ink, 0.12));
                // A piece goes through the bar every 1.6 seconds, and stays in the middle without animations.
                let piece = 80.0;
                let way = if motion::allowed() { (self.start.elapsed().as_secs_f32() / 1.6).fract() } else { 0.5 };
                tl.clip(Some(a));
                tl.fill(r(a.left - piece + (width + piece) * way, a.top, piece, 4.0), 2.0, c.accent);
                tl.clip(None);
            }
            Part::Shade => tl.fill(a, 0.0, fade(c.base, 0.8)),
            Part::Panel => {
                tl.fill(a, 16.0, c.surface);
                tl.outline(a, 16.0, 1.0, fade(c.ink, 0.12));
            }
            Part::Glyph(g) => {
                let rgb = |r, g, b| D2D1_COLOR_F { r, g, b, a: 1.0 };
                let closing = z == Zone::Close;
                tl.fill(a, 0.0, fade(if closing { rgb(0.77, 0.17, 0.11) } else { c.surface }, hover));
                tl.text(g, a, &d.tiny, if closing { mix(c.ink, rgb(1.0, 1.0, 1.0), hover) } else { c.ink });
            }
        }
    }
}
fn theme() -> Theme {
    colors::contrast_theme().unwrap_or_else(|| Theme::new(DEFAULT_HUE, DEFAULT_INTENSITY, window::uses_dark()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{LOCALES, set_language};

    #[test]
    fn every_text_fits() {
        let _ = unsafe {
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED)
        };
        let file =
            std::path::PathBuf::from("C:\\Users\\someone-with-a-long-name\\AppData\\Local\\Programs\\Lys\\Lys.exe");
        let failures = [
            Failure::DiskFull,
            Failure::Engine,
            Failure::Blocked(file.clone()),
            Failure::Busy(file),
            Failure::Other("x".into()),
        ];
        for (language, _) in LOCALES {
            set_language(language);
            let root = std::env::temp_dir().join(format!("lys-setup-app-{language}-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            let mut app = App::new(Place::for_tests(&root).unwrap(), false, None).unwrap();
            app.installed = Some("10.10.10".into());
            let check = |app: &App, what: &str| {
                let items = app.items();
                let end = if app.screen == Screen::Working { HEIGHT } else { HEIGHT - FOOT };
                for i in items.iter().filter(|i| !matches!(i.part, Part::Glyph(_) | Part::Shade)) {
                    let (a, foot) = (i.area, i.area.top >= HEIGHT - FOOT);
                    assert!(a.left >= 16.0 && a.right <= WIDTH - 16.0, "{language} {what}: too wide");
                    assert!(foot || a.top >= BAR && a.bottom <= end, "{language} {what}: too high, {}", a.bottom);
                    if let Part::Link(s) | Part::Check(s, _) = &i.part {
                        assert!(a.right - a.left >= app.d.measure(s, &app.d.small), "{language} {what}: {s}");
                    }
                }
            };
            for screen in [Screen::Welcome, Screen::Installed, Screen::Update, Screen::Newer, Screen::Uninstall] {
                app.screen = screen;
                check(&app, &format!("{screen:?}"));
            }
            for task in [Task::Install, Task::Repair, Task::Update, Task::Uninstall] {
                app.task = task;
                for screen in [Screen::Open, Screen::Working, Screen::Done, Screen::Partial] {
                    (app.screen, app.not_closed, app.missed) = (screen, true, vec![Step::Links, Step::Windows]);
                    check(&app, &format!("{screen:?} {task:?}"));
                }
                (app.screen, app.step) = (Screen::Working, Step::Engine);
                check(&app, "engine");
                app.step = Step::Files;
                app.asks_stop = true;
                check(&app, "stop");
                app.asks_stop = false;
                for f in &failures {
                    (app.screen, app.failure) = (Screen::Failed, Some(f.clone()));
                    check(&app, &format!("{f:?}"));
                }
            }
            drop(app);
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}
