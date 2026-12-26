//! Where the sidebar, the toolbar and the pages go, and the bars that hide until the mouse comes near.
use super::{access::group_of, *};

pub(super) const GAP: f32 = 8.0;
/// Height of the tab strip when tabs are on top.
pub(super) const STRIP: f32 = 44.0;
pub(super) const TOOLBAR: f32 = 48.0;
/// Row of the window buttons when the address is in the sidebar.
const SLIM_BAR: f32 = 36.0;
const FAVORITES_BAR: f32 = 36.0;
/// Tools for the sites of this computer, over their page.
const LOCAL_BAR: f32 = 36.0;
/// Strip about the default browser or the count of computers, with the space around it.
const NOTICE: f32 = 44.0;
const COLLAPSED_WIDTH: f32 = 56.0;
const MIN_SIDEBAR: f32 = 190.0;
pub(super) const WINDOW_BUTTONS: f32 = 138.0;
/// Room for the navigation buttons, a usable address field and the window buttons.
const MIN_CONTENT: f32 = 520.0;
/// Time between two looks at where the mouse is, in milliseconds.
const LOOK: u32 = 120;
/// How close to the edge of the window the mouse brings a hidden bar back.
const EDGE: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Part {
    Side,
    Bar,
}
/// A hidden part that is on screen for now.
pub(super) struct Peek {
    part: Part,
    /// Looks in a row that found the mouse somewhere else.
    away: u8,
}

pub(super) struct Frame {
    pub side: Option<R>,
    /// Toolbar and favorites, with the tabs when they are on top.
    pub bar: Option<R>,
    /// What is left for the pages. Hidden parts show over it.
    pub page: R,
}

impl App {
    pub(super) fn size(&self) -> (f32, f32) {
        let (width, height) = x11::size(self.hwnd);
        (width as f32 * 96.0 / self.dpi, height as f32 * 96.0 / self.dpi)
    }
    pub fn collapsed(&self) -> bool {
        self.data.settings.collapsed && !self.tabs_on_top() && !self.small
    }
    /// A small window has no tab list at all.
    pub fn tabs_on_top(&self) -> bool {
        self.data.settings.tabs_top && !self.small
    }
    pub(super) fn has_sidebar(&self) -> bool {
        !self.small && !self.data.settings.tabs_top
    }
    pub(super) fn is_on_right(&self) -> bool {
        self.has_sidebar() && self.data.settings.sidebar_right
    }
    /// The address and its buttons are in the sidebar.
    pub(super) fn single_toolbar(&self) -> bool {
        self.has_sidebar() && self.data.settings.single_toolbar
    }
    pub(super) fn favorites_visible(&self) -> bool {
        self.data.settings.show_favorites && !self.favorites().is_empty() && !self.small
    }
    fn sidebar_width(&self) -> f32 {
        if !self.has_sidebar() {
            0.0
        } else if self.data.settings.collapsed {
            COLLAPSED_WIDTH
        } else {
            self.data.settings.sidebar_width.min(self.size().0 - MIN_CONTENT).max(MIN_SIDEBAR)
        }
    }
    /// `x` is where the mouse holds the edge of the sidebar.
    pub fn resize_sidebar(&mut self, x: f32) {
        let width = if self.is_on_right() { self.size().0 - x } else { x };
        self.data.settings.sidebar_width = width.min(self.size().0 - MIN_CONTENT).clamp(MIN_SIDEBAR, 420.0);
        self.data.dirty = true;
        self.data.changed.layout = true;
        self.layout();
        self.invalidate();
    }
    pub(super) fn widen_sidebar(&mut self, d: f32) {
        let (width, w) = (self.sidebar_width() + d, self.size().0);
        self.resize_sidebar(if self.is_on_right() { w - width } else { width });
    }

    /// Whether the sidebar, then the toolbar, hide. Tabs on top share the bar of the address.
    fn hides(&self) -> (bool, bool) {
        match self.data.settings.compact.as_str() {
            "" => (false, false),
            _ if self.small => (false, false),
            _ if self.tabs_on_top() => (false, true),
            "sidebar" => (true, false),
            "toolbar" => (false, true),
            _ => (true, true),
        }
    }
    fn bar_height(&self) -> f32 {
        let favorites = if self.favorites_visible() { FAVORITES_BAR } else { 0.0 };
        if self.tabs_on_top() {
            STRIP + TOOLBAR - 4.0 + favorites
        } else if !self.single_toolbar() {
            TOOLBAR + favorites
        } else if favorites == 0.0 && self.holds_window_buttons() && !self.collapsed() {
            0.0
        } else {
            SLIM_BAR
        }
    }
    /// The window buttons sit on top of a sidebar that is always on the right.
    fn holds_window_buttons(&self) -> bool {
        self.is_on_right() && !self.hides().0
    }
    /// With `all`, hidden parts are there too.
    pub(super) fn frame(&self, all: bool) -> Frame {
        let ((w, h), (hide_side, hide_bar)) = (self.size(), self.hides());
        let (width, height, right) = (self.sidebar_width(), self.bar_height(), self.is_on_right());
        let shown = |part| all || self.peek.as_ref().is_some_and(|p| p.part == part);
        let fixed_height = if hide_bar { 0.0 } else { height };
        let beside = if hide_side { 0.0 } else { width };
        let (left, end) = if right { (0.0, w - beside) } else { (beside, w) };
        let side = (width > 0.0 && (!hide_side || shown(Part::Side))).then(|| {
            let top = if hide_side { (fixed_height - 4.0).max(0.0) } else { 0.0 };
            r(if right { w - width } else { 0.0 }, top, width, h - top)
        });
        let bar = (height > 0.0 && (!hide_bar || shown(Part::Bar))).then(|| {
            let from = if right || hide_side { 0.0 } else { width };
            r(from, 0.0, if right && !hide_side { end } else { w } - from, height)
        });
        // Pages touch the edges of the window, what goes over them does not.
        let top = match self.strip() {
            Some(_) => fixed_height.max(GAP) + NOTICE,
            None if self.has_local_tools() => fixed_height.max(GAP),
            None => fixed_height,
        };
        let bottom = if self.asks_count() { h - NOTICE } else { h };
        Frame { side, bar, page: R { left, top, right: end.max(left + 1.0), bottom: bottom.max(top + 1.0) } }
    }
    /// Whether the strip under the pages asks to count this computer. The welcome page asks it itself.
    fn asks_count(&self) -> bool {
        let welcome = self.active_tab().is_some_and(|o| o.url == WELCOME_URL);
        self.data.counted.is_none() && !self.small && !self.private && !welcome
    }
    pub(super) fn count_area(&self) -> Option<R> {
        let a = self.frame(false).page;
        let shown = self.asks_count() && !self.is_full();
        shown.then(|| r(a.left + GAP, a.bottom + GAP, a.right - a.left - 2.0 * GAP, NOTICE - 2.0 * GAP))
    }
    /// Whether the strip about the default browser is there, whatever the page.
    fn asks_default(&self) -> bool {
        !self.data.is_default && !self.data.settings.default_closed
    }
    /// The strip over the pages, whatever the page. A new version comes first.
    pub(super) fn strip(&self) -> Option<Strip> {
        let update = self.data.update.as_ref().filter(|v| **v != self.data.settings.update_closed);
        match () {
            _ if self.small => None,
            _ if update.is_some() => Some(Strip::Update(self.data.update_step)),
            _ if self.asks_default() => Some(Strip::Default),
            _ => None,
        }
    }
    pub(super) fn strip_area(&self) -> Option<R> {
        let a = self.frame(false).page;
        let shown = self.strip().is_some() && !self.is_full();
        shown.then(|| r(a.left + GAP, a.top - NOTICE, a.right - a.left - 2.0 * GAP, NOTICE - GAP))
    }
    /// What the strip says.
    pub(super) fn strip_text(&self) -> String {
        match self.strip() {
            Some(Strip::Update(step)) => {
                let text = match step {
                    UpdateStep::Ready => "update_ready",
                    UpdateStep::Installing => "update_installing",
                    UpdateStep::Installed => "update_installed",
                };
                t(text).replace("{0}", self.data.update.as_deref().unwrap_or_default())
            }
            Some(Strip::Default) => t("default_ask"),
            None => String::new(),
        }
    }
    /// The user may come back from the settings of the desktop.
    pub(super) fn check_default(&mut self) {
        let guides: Vec<u64> = self.tabs.iter().filter(|o| o.url == WELCOME_URL).map(|o| o.id).collect();
        let asks = self.asks_default() || !self.data.is_default && !guides.is_empty();
        if asks && crate::desktop::is_default_browser() {
            self.data.is_default = true;
            self.bars_changed();
            for id in guides {
                self.send(id, "is_default", true.into());
            }
        }
    }
    /// Parts that are over the pages now.
    pub(super) fn overlays(&self) -> Vec<R> {
        if self.is_full() || self.peek.is_none() {
            return vec![];
        }
        let (frame, (side, bar)) = (self.frame(false), self.hides());
        let parts = [frame.side.filter(|_| side), frame.bar.filter(|_| bar)];
        parts.into_iter().flatten().collect()
    }
    /// What an overlay leaves of the window.
    pub(super) fn left_by(&self, overlay: R) -> R {
        let (w, h) = self.size();
        let whole = r(0.0, 0.0, w, h);
        if overlay.right - overlay.left < w / 2.0 && overlay.bottom >= h {
            if overlay.left > 0.0 { R { right: overlay.left, ..whole } } else { R { left: overlay.right, ..whole } }
        } else {
            R { top: overlay.bottom, ..whole }
        }
    }
    /// Start of the rows of the sidebar, under the window buttons when they are there.
    pub(super) fn side_top(&self, side: R) -> f32 {
        side.top + if self.holds_window_buttons() { 32.0 } else { 0.0 }
    }
    pub(super) fn window_buttons(&self) -> Vec<(Zone, R)> {
        let shown = self.frame(false).bar.is_some() || self.holds_window_buttons();
        if !shown {
            return vec![];
        }
        let (w, _) = self.size();
        let place = |(i, z)| (z, r(w - WINDOW_BUTTONS + i as f32 * 46.0, 0.0, 46.0, 32.0));
        [Zone::Minimize, Zone::Maximize, Zone::Close].into_iter().enumerate().map(place).collect()
    }
    /// Whether this point moves the window when nothing is there to click.
    pub fn is_caption(&self, x: f32, y: f32) -> bool {
        if self.is_full() {
            return false;
        }
        let frame = self.frame(false);
        let side = frame.side.is_some_and(|a| contains(&a, x, y) && y < self.side_top(a) + TOOLBAR);
        let height = if self.tabs_on_top() { STRIP } else { TOOLBAR };
        side || frame.bar.is_some_and(|a| contains(&a, x, y) && y < height)
    }

    /// Whether pages take the whole window.
    pub(super) fn is_full(&self) -> bool {
        (self.page_fullscreen || self.fullscreen) && self.active_tab().is_some_and(|o| o.page.is_some())
    }
    /// Where the pages of the active tab go, beside the web panel.
    pub(super) fn page_rect(&self) -> R {
        let a = self.beside_aside();
        if self.has_local_tools() { R { top: a.top + LOCAL_BAR, ..a } } else { a }
    }
    pub(super) fn has_local_tools(&self) -> bool {
        self.data.settings.local_toolbar
            && self.active_tab().is_some_and(|o| o.is_site() && store::is_this_computer(&o.url))
    }
    pub(super) fn local_bar(&self) -> Option<R> {
        let a = self.beside_aside();
        self.has_local_tools().then(|| r(a.left + GAP, a.top, a.right - a.left - 2.0 * GAP, LOCAL_BAR))
    }
    fn beside_aside(&self) -> R {
        let a = self.frame(false).page;
        match self.aside_rect() {
            Some(b) if b.left > a.left => R { right: b.left - GAP, ..a },
            Some(b) => R { left: b.right + GAP, ..a },
            None => a,
        }
    }
    pub(super) fn area(&self) -> R {
        let (w, h) = self.size();
        if self.is_full() { r(0.0, 0.0, w, h) } else { self.page_rect() }
    }

    // Hidden parts
    fn part_of(&self, z: Zone) -> Option<Part> {
        match group_of(z)? {
            0 if self.tabs_on_top() => Some(Part::Bar),
            0 => Some(Part::Side),
            1 if self.single_toolbar() => Some(Part::Side),
            1 | 2 | 4 => Some(Part::Bar),
            _ => None,
        }
    }
    fn is_part_hidden(&self, part: Part) -> bool {
        let (side, bar) = self.hides();
        if part == Part::Side { side } else { bar }
    }
    fn show_part(&mut self, part: Part) {
        if self.is_full() || !self.is_part_hidden(part) {
            return;
        }
        let same = self.peek.as_ref().is_some_and(|p| p.part == part);
        self.peek = Some(Peek { part, away: 0 });
        if !same {
            window::set_timer(self.hwnd, window::PEEK_TIMER, LOOK);
            self.layout();
            self.invalidate();
        }
    }
    /// Shows the part that holds an element, if it hides.
    pub(super) fn reveal(&mut self, z: Zone) {
        if let Some(part) = self.part_of(z) {
            self.show_part(part);
        }
    }
    /// The mouse reached the edge of the window.
    pub fn look_at(&mut self, x: f32, y: f32) {
        let held = self.drag.is_some_and(|d| d.2) || self.peek.is_none();
        if self.data.settings.compact.is_empty() || !held {
            return;
        }
        let (w, _) = self.size();
        let at_side = if self.is_on_right() { x >= w - EDGE } else { x < EDGE };
        if y < EDGE && self.is_part_hidden(Part::Bar) {
            self.show_part(Part::Bar);
        } else if at_side && self.has_sidebar() {
            self.show_part(Part::Side);
        }
    }
    /// A page keeps the mouse for itself, so the edges under it have to be watched. Only for the window in use.
    pub fn watch_edges(&self, active: bool) {
        let (side, bar) = self.hides();
        if active && (side || bar) && !self.is_full() {
            window::set_timer(self.hwnd, window::EDGE_TIMER, LOOK);
        } else {
            window::stop_timer(self.hwnd, window::EDGE_TIMER);
        }
    }
    /// Hides the part again once the mouse has left it and nothing in it is in use.
    pub fn keep_peek(&mut self, (x, y): (f32, f32)) {
        let Some(part) = self.peek.as_ref().map(|p| p.part) else {
            return window::stop_timer(self.hwnd, window::PEEK_TIMER);
        };
        let near = |a: &R| {
            contains(
                &R { left: a.left - 16.0, top: a.top - 16.0, right: a.right + 16.0, bottom: a.bottom + 16.0 },
                x,
                y,
            )
        };
        let focused = self.focus.and_then(|z| self.part_of(z)) == Some(part) && window::has_focus(self.hwnd);
        let held = self.drag.is_some() || self.space_drag.is_some() || self.resizing;
        let in_use = held || focused || self.popover.is_any_open() || self.bar.open;
        let here = in_use || self.overlays().iter().any(near);
        let Some(p) = &mut self.peek else { return };
        p.away = if here { 0 } else { p.away + 1 };
        if p.away >= 3 {
            self.hide_part();
        }
    }
    pub(super) fn hide_part(&mut self) {
        window::stop_timer(self.hwnd, window::PEEK_TIMER);
        if self.peek.take().is_some() {
            self.hide_preview();
            self.layout();
            self.invalidate();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Strip {
    Default,
    Update(UpdateStep),
}
impl Strip {
    /// Key of the text of its button, if it has one now.
    pub(super) fn button(self) -> Option<&'static str> {
        match self {
            Strip::Default => Some("default_choose"),
            Strip::Update(UpdateStep::Ready) => Some("update_install"),
            Strip::Update(UpdateStep::Installing) => None,
            Strip::Update(UpdateStep::Installed) => Some("update_restart"),
        }
    }
}
