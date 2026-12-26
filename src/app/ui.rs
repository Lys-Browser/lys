//! Layout, hit testing and painting of the main window.
use super::aside::ASIDE_HEAD;
use super::{
    arrange::Row,
    frame::{GAP, STRIP, TOOLBAR, WINDOW_BUTTONS},
    motion::{Key, QUICK, SLOW, SMOOTH, fade, mix},
    split::GLANCE_HEAD,
    *,
};
use crate::{colors, extensions};

const ROW: f32 = 38.0;
/// What is left empty over the buttons of the first row.
const TOP_SPACE: f32 = 6.0;
/// Extension buttons in the toolbar. The others are in a menu.
const EXTENSION_BUTTONS: usize = 5;
/// Icon, name and action of the buttons over a site of this computer.
pub(super) const LOCAL_TOOLS: [(&str, &str, Action); 5] = [
    ("\u{EC7A}", "devtools", Action::Tool(Tool::DevTools)),
    ("\u{E72C}", "reload_fresh", Action::Tool(Tool::ReloadFresh)),
    ("\u{E8EA}", "phone_width", Action::Tool(Tool::PhoneWidth)),
    ("\u{E722}", "shoot", Action::Tool(Tool::ShootVisible)),
    ("\u{E74D}", "clear_site", Action::AskClearLocal),
];
/// Buttons that the toolbar can have besides its own, with their setting, picture and name.
pub(super) const TOOLS: [(&str, &str, &str, Action); 10] = [
    ("home", "\u{E80F}", "home_page", Action::Home),
    ("new_tab", "\u{E710}", "new_tab", Action::NewTab),
    ("library", "\u{E8F1}", "library", Action::OpenLibrary),
    ("history", "\u{E81C}", "history", Action::OpenHistory),
    ("favorites", "\u{E728}", "favorites", Action::OpenFavorites),
    ("split", SPLIT_GLYPH, "split_new", Action::SplitNew),
    ("private", "\u{E727}", "new_private_window", Action::NewPrivateWindow),
    ("compact", "\u{E73F}", "toggle_compact", Action::ToggleCompact),
    ("full_screen", "\u{E740}", "full_screen", Action::FullScreen),
    ("settings", "\u{E713}", "settings", Action::OpenSettings),
];
/// Everything that the toolbar settings list, with the buttons that have a zone of their own.
pub(super) fn toolbar_buttons() -> Vec<(&'static str, &'static str, &'static str)> {
    let own = [
        ("back", "\u{E72B}", "go_back"),
        ("forward", "\u{E72A}", "go_forward"),
        ("reload", "\u{E72C}", "reload"),
        ("address", "\u{E721}", "address"),
        ("extensions", "\u{EA86}", "extensions"),
        ("downloads", "\u{E896}", "downloads"),
    ];
    own.into_iter().chain(TOOLS.map(|x| (x.0, x.1, x.2))).collect()
}
/// Height of the player in the sidebar.
const PLAYER: f32 = 84.0;
pub(super) const SPLIT_GLYPH: &str = "\u{E89A}";
pub(super) const HOME_TILES: usize = 6;
/// Two full lines, when the user chooses the sites.
pub(super) const MAX_TILES: usize = 14;

/// Row between the pinned tabs and the others.
const LINE: f32 = 30.0;
/// Shift of what is inside a folder.
const INDENT: f32 = 12.0;

/// Where tabs are listed, along the x axis when they are on top and the y axis otherwise.
struct TabList {
    start: f32,
    len: f32,
    /// Width of a tab on top.
    step: f32,
    /// Length of the whole list, even out of sight.
    total: f32,
}
impl TabList {
    fn max_scroll(&self, top: bool) -> f32 {
        let hidden = self.total - self.len;
        // On top, only whole tabs are shown.
        let hidden = if top { (hidden / self.step).ceil() * self.step } else { hidden };
        hidden.max(0.0)
    }
}
/// Where a dropped tab goes.
pub(super) struct DropPlace {
    /// Position in `App::tabs`.
    pub index: Option<usize>,
    pub kept: bool,
    pub folder: u64,
    /// Along the tab list.
    mark: f32,
}

impl App {
    pub fn layout(&mut self) {
        self.scroll = self.scroll.clamp(0.0, self.tab_list().max_scroll(self.tabs_on_top()));
        let k = self.dpi / 96.0;
        let px = |v: f32| (v * k).round() as i32;
        let width = window::client_width(self.hwnd);
        let pixels = |a: R| {
            let (left, right) = (px(a.left), px(a.right));
            let (left, right) = if i18n::is_rtl() { (width - right, width - left) } else { (left, right) };
            RECT { left, top: px(a.top), right, bottom: px(a.bottom) }
        };
        let place = |h: HWND, a: R, above: bool| unsafe {
            let (at, w, height) = (pixels(a), px(a.right - a.left).max(1), px(a.bottom - a.top).max(1));
            let order = if above { SWP_NOACTIVATE } else { SWP_NOACTIVATE | SWP_NOZORDER };
            let _ = SetWindowPos(h, above.then_some(HWND_TOP), at.left, at.top, w, height, order);
            (w, height)
        };
        let show = |h: HWND, on: bool| unsafe {
            let _ = ShowWindow(h, if on { SW_SHOWNA } else { SW_HIDE });
        };
        let square = |a: RECT| unsafe { CreateRectRgn(a.left, a.top, a.right, a.bottom) };
        // The window of a preview rounds its corners itself, because a page always is a rectangle.
        let round =
            |a: RECT| unsafe { CreateRoundRectRgn(a.left, a.top, a.right + 1, a.bottom + 1, px(16.0), px(16.0)) };
        let a = self.area();
        let overlays: Vec<_> = self.overlays().into_iter().map(|o| self.left_by(o)).collect();
        // Hidden bars show through a hole in the pages, which then do not have to move.
        let uncovered = |region: HRGN, origin: R| {
            let origin = pixels(origin);
            for o in overlays.iter().map(|o| pixels(*o)) {
                let left = RECT {
                    left: o.left - origin.left,
                    top: o.top - origin.top,
                    right: o.right - origin.left,
                    bottom: o.bottom - origin.top,
                };
                unsafe {
                    let shape = square(left);
                    CombineRgn(Some(region), Some(region), Some(shape), RGN_AND);
                    let _ = DeleteObject(shape.into());
                }
            }
        };
        place(self.page_host, a, false);
        let mut region = None;
        for (id, pane) in self.panes(a) {
            let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) else { continue };
            let (pane, origin) = (pixels(pane), pixels(a));
            let bounds = RECT {
                left: pane.left - origin.left,
                top: pane.top - origin.top,
                right: (pane.right - origin.left).max(1),
                bottom: (pane.bottom - origin.top).max(1),
            };
            let shape = square(bounds);
            match region {
                Some(all) => unsafe {
                    CombineRgn(Some(all), Some(all), Some(shape), RGN_OR);
                    let _ = DeleteObject(shape.into());
                },
                None => region = Some(shape),
            }
            unsafe {
                let _ = p.ctl.SetBounds(bounds);
            }
        }
        show(self.page_host, region.is_some());
        unsafe {
            if self.is_full() && self.active_split().is_none() {
                if let Some(shape) = region.take() {
                    let _ = DeleteObject(shape.into());
                }
            }
            if let Some(region) = region {
                uncovered(region, a);
            }
            // Windows now owns the region.
            SetWindowRgn(self.page_host, region, true);
        }
        let aside = self.aside_page().filter(|_| !self.is_full());
        if let (Some(a), Some(p)) = (aside, self.aside().and_then(Tab::page)) {
            let (right, bottom) = place(self.aside_hwnd, a, false);
            let shape = square(RECT { left: 0, top: 0, right, bottom });
            uncovered(shape, a);
            unsafe {
                SetWindowRgn(self.aside_hwnd, Some(shape), true);
                let _ = p.ctl.SetBounds(RECT { left: 0, top: 0, right, bottom });
            }
        }
        show(self.aside_hwnd, aside.is_some() && self.aside().is_some_and(|o| o.page.is_some()));
        let glance = self.glance_rect().filter(|_| !self.page_fullscreen);
        if let Some(a) = glance {
            let (right, bottom) = place(self.glance_hwnd, a, true);
            unsafe {
                SetWindowRgn(self.glance_hwnd, Some(round(RECT { left: 0, top: 0, right, bottom })), true);
                // A thin frame tells it apart from the page under it.
                let edge = px(4.0);
                if let Some(p) = self.glance().and_then(Tab::page) {
                    let _ = p.ctl.SetBounds(RECT {
                        left: edge,
                        top: px(GLANCE_HEAD),
                        right: right - edge,
                        bottom: bottom - edge,
                    });
                }
            }
        }
        show(self.glance_hwnd, glance.is_some());
        self.watch_edges(window::is_active(self.hwnd));
    }

    pub(super) fn pinned(&self) -> impl Iterator<Item = u64> {
        self.tabs.iter().filter(|o| o.pinned).map(|o| o.id)
    }
    /// The space buttons take room in the strip, so they only show once there is a choice.
    fn strip_spaces(&self) -> usize {
        if self.data.spaces.len() > 1 && !self.private { self.data.spaces.len() } else { 0 }
    }
    fn tab_list(&self) -> TabList {
        let (l, h) = self.size();
        let rows = self.rows();
        let pinned = self.pinned().count();
        if self.tabs_on_top() {
            let spaces = self.strip_spaces() as f32 * 40.0;
            let start = 48.0 + if spaces > 0.0 { spaces + 8.0 } else { 0.0 } + pinned as f32 * 40.0 + 4.0;
            let len = (l - WINDOW_BUTTONS - 44.0 - start).max(44.0);
            let step = (len / rows.len().max(1) as f32).clamp(44.0, 200.0);
            return TabList { start, len, step, total: step * rows.len() as f32 };
        }
        let columns = if self.data.settings.collapsed { 1 } else { 3 };
        let top = self.frame(true).side.map_or(0.0, |a| self.side_top(a));
        let mut start = top + 52.0 + self.address_height() + pinned.div_ceil(columns) as f32 * 48.0;
        if !self.data.settings.collapsed {
            start += 32.0;
        }
        let footer = self.footer_height();
        let total = rows.iter().map(|x| row_height(x.0)).sum();
        TabList { start, len: (h - footer - 40.0 - start).max(ROW), step: ROW, total }
    }

    /// Room above the bottom of the sidebar for the spaces, the panels and the player.
    fn footer_height(&self) -> f32 {
        let panels = self.data.settings.panels.len();
        if self.data.settings.collapsed {
            128.0 + panels as f32 * 40.0 + if self.playing().is_some() { 40.0 } else { 0.0 }
        } else {
            let player = if self.has_player_card() { PLAYER + 8.0 } else { 0.0 };
            48.0 + if panels > 0 { 40.0 } else { 0.0 } + player
        }
    }
    /// Room for the address and its buttons, when they are in the sidebar.
    fn address_height(&self) -> f32 {
        if !self.single_toolbar() {
            0.0
        } else if self.data.settings.collapsed {
            self.tower().len() as f32 * 38.0 + 4.0
        } else {
            84.0 + if self.extension_on_sale().is_some() { 34.0 } else { 0.0 }
        }
    }
    /// Buttons of the address in a collapsed sidebar, one under the other.
    fn tower(&self) -> Vec<Zone> {
        let (left, right) = self.toolbar_sides(0);
        std::iter::once(Zone::Address).chain(left).chain(right).collect()
    }

    /// What can be used now, the last one being in front.
    fn zones(&self) -> Vec<(Zone, R)> {
        if !self.is_full() {
            return self.shown_zones();
        }
        let mut v = vec![];
        self.page_zones(&mut v);
        v
    }
    /// The same, without what hides.
    fn shown_zones(&self) -> Vec<(Zone, R)> {
        let frame = self.frame(false);
        let (side, bar) = (frame.side, frame.bar);
        let top = self.tabs_on_top();
        let mut v = vec![];
        self.page_zones(&mut v);
        self.aside_zones(&mut v);
        v.extend(self.window_buttons());
        if let Some(a) = bar {
            self.toolbar_zones(&mut v, a);
            if top {
                self.strip_zones(&mut v);
            }
        }
        if let Some(a) = side {
            self.sidebar_zones(&mut v, a);
        }
        v
    }
    /// Everything there is, even hidden or under a full screen page.
    pub(super) fn all_zones(&self) -> Vec<(Zone, R)> {
        let (w, _) = self.size();
        let frame = self.frame(true);
        let mut v = vec![];
        for (i, z) in [Zone::Minimize, Zone::Maximize, Zone::Close].into_iter().enumerate() {
            v.push((z, r(w - WINDOW_BUTTONS + i as f32 * 46.0, 0.0, 46.0, 32.0)));
        }
        self.page_zones(&mut v);
        self.aside_zones(&mut v);
        if let Some(a) = frame.bar {
            self.toolbar_zones(&mut v, a);
        }
        if self.tabs_on_top() {
            self.strip_zones(&mut v)
        } else if let Some(a) = frame.side {
            self.sidebar_zones(&mut v, a)
        }
        v
    }
    fn page_zones(&self, v: &mut Vec<(Zone, R)>) {
        if !self.is_full() {
            self.local_zones(v);
        }
        if let (Some(a), Some(strip)) = (self.strip_area(), self.strip()) {
            let width = (self.d.measure(&t(strip.button()), &self.d.bold) + 28.0).min(a.right - a.left - 80.0);
            v.push((Zone::StripButton, r(a.right - 40.0 - width, a.top + 4.0, width, 28.0)));
            v.push((Zone::StripClose, r(a.right - 34.0, a.top + 4.0, 28.0, 28.0)));
        }
        if let Some(a) = self.count_area() {
            let width = |key: &str| self.d.measure(&t(key), &self.d.bold) + 28.0;
            // Both answers have the same size, and stay when there is little room.
            let answer = width("count_yes").max(width("count_no")).min((a.right - a.left) / 3.0);
            let y = (a.top + a.bottom) / 2.0 - 14.0;
            v.push((Zone::CountYes, r(a.right - 4.0 - answer, y, answer, 28.0)));
            v.push((Zone::CountNo, r(a.right - 8.0 - 2.0 * answer, y, answer, 28.0)));
            let (more, left) = (width("count_more"), a.right - 12.0 - 2.0 * answer);
            if left - more - a.left > 44.0 + self.d.measure(&t("count"), &self.d.text) {
                v.push((Zone::CountMore, r(left - more, y, more, 28.0)));
            }
        }
        let panes = self.panes(self.area());
        if panes.is_empty() && self.is_locked() {
            let a = self.page_rect();
            let width = (self.d.measure(&t("space_unlock"), &self.d.bold) + 48.0).max(160.0);
            let (x, y) = ((a.left + a.right - width) / 2.0, (a.top + a.bottom) / 2.0 + 44.0);
            v.push((Zone::Unlock, r(x, y, width, 40.0)));
        }
        let split = panes.len() > 1;
        for (id, a) in panes {
            let empty = self.index_of(id).is_some_and(|i| self.tabs[i].page.is_none());
            // A click beside a preview closes it.
            if self.glance().is_some() || split && empty {
                v.push((Zone::Pane(id), a));
            }
            if id == self.active && self.active_tab().is_some_and(Tab::is_home) {
                self.home_zones(v, a);
            }
        }
        v.extend(self.splitters().into_iter().map(|(i, _, a)| (Zone::Splitter(i), a)));
        if let Some(a) = self.glance_rect() {
            let buttons = [Zone::CloseGlance, Zone::OpenGlance, Zone::SplitGlance];
            let shown = buttons.into_iter().filter(|z| *z != Zone::SplitGlance || self.can_split_glance());
            for (i, z) in shown.enumerate() {
                v.push((z, r(a.right - 42.0 - i as f32 * 38.0, a.top + 4.0, 36.0, 36.0)));
            }
        }
    }
    fn can_split_glance(&self) -> bool {
        self.glance().is_some_and(|o| self.can_split(o.id))
    }
    /// Buttons before and after the address, in the order of the settings. `room` is for the extensions.
    fn toolbar_sides(&self, room: usize) -> (Vec<Zone>, Vec<Zone>) {
        let (mut left, mut right, mut after) = (vec![], vec![], false);
        for key in &self.data.settings.toolbar {
            let side = if after { &mut right } else { &mut left };
            match key.as_str() {
                "address" => {
                    after = true;
                    // These come and go by themselves.
                    if self.active_split().is_some() {
                        right.push(Zone::Split);
                    }
                    if self.playing().is_some() && !self.has_player_card() && !self.collapsed() {
                        right.push(Zone::PlayerMenu);
                    }
                }
                "back" => side.push(Zone::Back),
                "forward" => side.push(Zone::Forward),
                "reload" => side.push(Zone::Reload),
                "downloads" => side.push(Zone::Downloads),
                "extensions" if !self.private => {
                    let pinned = self.enabled_extensions().filter(|i| self.data.extensions[*i].pinned);
                    side.extend(pinned.take(room.saturating_sub(1).min(EXTENSION_BUTTONS)).map(Zone::Extension));
                    // The list of all of them, with their stars.
                    if self.enabled_extensions().next().is_some() {
                        side.push(Zone::MoreExtensions);
                    }
                }
                key => side.extend(TOOLS.iter().position(|x| x.0 == key).map(Zone::Tool)),
            }
        }
        if self.tabs_on_top() {
            right.extend((0..self.data.settings.panels.len()).map(Zone::WebPanel));
        }
        (left, right)
    }
    /// The same, with as many buttons as `width` can hold beside an address of at least `address`.
    fn fitting_sides(&self, width: f32, address: f32) -> (Vec<Zone>, Vec<Zone>) {
        let places = ((width - address) / 38.0).max(0.0) as usize;
        let count = |x: &(Vec<Zone>, Vec<Zone>)| x.0.len() + x.1.len();
        let others = count(&self.toolbar_sides(0)).saturating_sub(self.enabled_extensions().next().is_some() as usize);
        let room = (((width - 360.0) / 38.0).max(0.0) as usize).min(places).saturating_sub(others);
        let mut v = self.toolbar_sides(room);
        while count(&v) > places {
            // The buttons that the user added go first.
            let added = |z: &Zone| matches!(z, Zone::Tool(_) | Zone::WebPanel(_));
            if let Some(i) = v.1.iter().rposition(added) {
                v.1.remove(i);
            } else if let Some(i) = v.0.iter().rposition(added) {
                v.0.remove(i);
            } else {
                break;
            }
        }
        v
    }
    fn toolbar_zones(&self, v: &mut Vec<(Zone, R)>, bar: R) {
        let top = self.tabs_on_top();
        let from = if bar.left > 0.0 { bar.left } else { GAP };
        let end = if self.small || top { bar.right - GAP } else { bar.right };
        if !self.single_toolbar() {
            let (y, right) = if top { (STRIP, end) } else { (6.0, end.min(self.size().0 - WINDOW_BUTTONS - 4.0)) };
            let label = if self.small { self.d.measure(&t("open_in_main"), &self.d.small) + 24.0 } else { 0.0 };
            let (before, after) = self.fitting_sides(right - from - label, 130.0);
            let mut x = from;
            for z in before {
                v.push((z, r(x, y, 36.0, 36.0)));
                x += 38.0;
            }
            let mut end = right;
            for z in after.into_iter().rev() {
                v.push((z, r(end - 36.0, y, 36.0, 36.0)));
                end -= 38.0;
            }
            if self.small {
                v.push((Zone::OpenInMain, r(end - label, y + 4.0, label, 28.0)));
                end -= label + 2.0;
            }
            let x = if x > from { x + 6.0 } else { x };
            let width = (end - 6.0 - x).max(80.0).min(if top { f32::MAX } else { 820.0 });
            // A new tab has its own search field.
            self.address_zones(v, r(x, y, width, 36.0), !self.active_tab().is_some_and(Tab::is_home));
        }
        if self.favorites_visible() {
            let (right, y) = match (self.single_toolbar(), top) {
                (true, _) => (end.min(self.size().0 - WINDOW_BUTTONS) - GAP, 4.0),
                (_, true) => (end, STRIP + 44.0),
                _ => (end - GAP, 48.0),
            };
            let (mut x, n) = (from, self.favorite_bar.len());
            for (k, (i, width)) in self.favorite_bar.iter().enumerate() {
                let room = if k + 1 == n { right } else { right - 36.0 };
                if x + width > room {
                    v.push((Zone::MoreFavorites, r(x, y, 36.0, 28.0)));
                    break;
                }
                v.push((Zone::Favorite(*i), r(x, y, *width, 28.0)));
                x += width + 2.0;
            }
        }
    }
    /// The address field and what it holds.
    fn address_zones(&self, v: &mut Vec<(Zone, R)>, a: R, field: bool) {
        let (x, y, width) = (a.left, a.top, a.right - a.left);
        if field {
            v.push((Zone::Address, a));
        }
        if !self.active_tab().is_some_and(Tab::is_site) {
            return;
        }
        let warning = self.site_warning().filter(|_| width > 420.0);
        let text = warning.map_or(0.0, |s| self.d.measure(&s, &self.d.small) + 10.0);
        v.push((Zone::Site, r(x + 2.0, y + 2.0, 32.0 + text, 32.0)));
        // In a narrow window the address matters more than its buttons.
        let narrow = self.single_toolbar();
        if width <= if narrow { 160.0 } else { 200.0 } {
            return;
        }
        let mut left = x + width - 70.0;
        if self.active_tab().is_some_and(|o| (o.zoom - 1.0).abs() > 0.004) {
            left -= 54.0;
            v.push((Zone::Zoom, r(left, y + 4.0, 50.0, 28.0)));
        }
        if self.active_tab().and_then(|o| o.player.as_ref()).is_some_and(|p| p.video) {
            left -= 34.0;
            v.push((Zone::Float, r(left, y + 2.0, 32.0, 32.0)));
        }
        if self.offered().is_some() || self.active_tab().is_some_and(|o| !self.logins_for(&o.url).is_empty()) {
            left -= 34.0;
            v.push((Zone::Logins, r(left, y + 2.0, 32.0, 32.0)));
        }
        if self.extension_on_sale().is_some() {
            let label = self.d.measure(&self.install_label(), &self.d.small) + 24.0;
            let place = if narrow {
                r(x, y + 41.0, label.min(width), 28.0)
            } else {
                r(left - label - 4.0, y + 4.0, label, 28.0)
            };
            v.push((Zone::Install, place));
        }
        v.push((Zone::Shield, r(x + width - 70.0, y + 2.0, 32.0, 32.0)));
        v.push((Zone::Star, r(x + width - 36.0, y + 2.0, 32.0, 32.0)));
    }
    /// The address and its buttons, in the sidebar.
    fn single_zones(&self, v: &mut Vec<(Zone, R)>, x: f32, y: f32, inner: f32) {
        if self.collapsed() {
            for (i, z) in self.tower().into_iter().enumerate() {
                v.push((z, r(x, y + i as f32 * 38.0, inner, 36.0)));
            }
            return;
        }
        let (before, after) = self.fitting_sides(inner + 2.0, 0.0);
        for (i, z) in before.into_iter().enumerate() {
            v.push((z, r(x + i as f32 * 38.0, y, 36.0, 36.0)));
        }
        for (i, z) in after.into_iter().rev().enumerate() {
            v.push((z, r(x + inner - 36.0 - i as f32 * 38.0, y, 36.0, 36.0)));
        }
        self.address_zones(v, r(x, y + 42.0, inner, 36.0), true);
    }
    pub(super) fn enabled_extensions(&self) -> impl Iterator<Item = usize> {
        self.data.extensions.iter().enumerate().filter(|x| x.1.enabled).map(|x| x.0)
    }
    /// Shrinks to the icons when there is no room for the names.
    fn local_zones(&self, v: &mut Vec<(Zone, R)>) {
        let Some(a) = self.local_bar() else { return };
        let widths = LOCAL_TOOLS.map(|x| self.d.measure(&t(x.1), &self.d.small).ceil() + 46.0);
        let named = widths.iter().sum::<f32>() + 8.0 <= a.right - a.left;
        let mut x = a.left;
        for (i, width) in widths.into_iter().enumerate() {
            let width = if named { width } else { 36.0 };
            if x + width <= a.right {
                v.push((Zone::Local(i), r(x, a.top, width, 28.0)));
            }
            x += width + 2.0;
        }
    }
    fn home_zones(&self, v: &mut Vec<(Zone, R)>, a: R) {
        let (w, cx) = (a.right - a.left, (a.left + a.right) / 2.0);
        let field = (w - 48.0).clamp(80.0, 540.0);
        let y = home_top(a) + 100.0;
        v.push((Zone::HomeSearch, r(cx - field / 2.0, y, field, 48.0)));
        if self.private {
            return;
        }
        // The place after the last site adds one.
        let n = self.tiles.len() + usize::from(self.tiles.len() < MAX_TILES);
        let columns = ((w / 112.0) as usize).clamp(1, MAX_TILES / 2);
        for i in 0..n {
            let top = y + 72.0 + (i / columns) as f32 * 96.0;
            if top + 88.0 >= a.bottom {
                break;
            }
            let in_line = (n - i / columns * columns).min(columns);
            let x = cx - in_line as f32 * 56.0 + 4.0 + (i % columns) as f32 * 112.0;
            let zone = if i < self.tiles.len() { Zone::HomeTile(i) } else { Zone::AddTile };
            v.push((zone, r(x, top, 104.0, 88.0)));
        }
        if w > 320.0 && a.bottom - a.top > 420.0 {
            v.push((Zone::CustomizeHome, r(a.right - 48.0, a.bottom - 48.0, 36.0, 36.0)));
        }
    }
    /// Color of the new tab page that the user chose. Private windows and contrast themes keep their own.
    fn home_color(&self) -> Option<D2D1_COLOR_F> {
        colors::parse(&self.data.settings.home_background).filter(|_| !self.private && self.contrast.is_none())
    }
    fn home_picture(&mut self) -> Option<ID2D1Bitmap> {
        let wanted = self.data.settings.home_background == "picture" && !self.private && self.contrast.is_none();
        if !wanted || !self.tabs.iter().any(|o| o.is_home() && self.visible.contains(&o.id)) {
            return None;
        }
        if self.home_picture.is_none() {
            let data = std::fs::read(store::profile_dir().join(store::HOME_PICTURE)).ok();
            let picture = data.zip(self.canvas.as_ref()).and_then(|(v, tl)| self.d.image(tl, &v).ok());
            self.home_picture = Some(picture);
        }
        self.home_picture.clone().flatten()
    }
    /// Colors of what is laid on the background of the new tab page.
    fn home_theme(&self) -> Theme {
        let picture = self.home_picture.as_ref().is_some_and(Option::is_some);
        let dark = match self.home_color() {
            Some(c) => colors::is_dark(c),
            None if picture && self.data.settings.home_background == "picture" => true,
            None => return self.theme(),
        };
        let e = &self.data.spaces[self.current_space];
        let c = Theme::new(e.hue, e.intensity, dark);
        Theme { accent: c.ink, base: fade(c.ink, 0.14), ..c }
    }
    fn strip_zones(&self, v: &mut Vec<(Zone, R)>) {
        v.push((Zone::Menu, r(GAP, 4.0, 36.0, 36.0)));
        let mut x = 48.0;
        for i in 0..self.strip_spaces() {
            v.push((Zone::Space(i), r(x, 4.0, 36.0, 36.0)));
            x += 40.0;
        }
        let list = self.tab_list();
        let mut x = list.start - 4.0 - self.pinned().count() as f32 * 40.0;
        for id in self.pinned() {
            v.push((Zone::Pinned(id), r(x, 4.0, 36.0, 36.0)));
            x += 40.0;
        }
        let mut end = list.start;
        for (row, a) in self.row_places() {
            // Only whole tabs are shown.
            if a.left < list.start - 1.0 || a.right > list.start + list.len + 1.0 {
                continue;
            }
            end = a.right + 4.0;
            match row {
                Row::Tab(i) => {
                    v.push((Zone::Tab(self.tabs[i].id), a));
                    self.tab_buttons(v, &self.tabs[i], a, 4.0);
                }
                Row::Folder(i) => v.push((Zone::Folder(self.folders[i].id), a)),
                Row::Line => {}
            }
        }
        v.push((Zone::NewTab, r(end, 4.0, 36.0, 36.0)));
    }
    /// Close and sound buttons, when the tab is wide enough to keep its title readable.
    fn tab_buttons(&self, v: &mut Vec<(Zone, R)>, o: &Tab, a: R, inset: f32) {
        let width = a.right - a.left;
        if width < if o.id == self.active { 70.0 } else { 100.0 } {
            return;
        }
        if width > 120.0 && (o.audio || o.muted) {
            v.push((Zone::Sound(o.id), r(a.right - 64.0, a.top + inset, 28.0, 28.0)));
        }
        v.push((Zone::CloseTab(o.id), r(a.right - 34.0, a.top + inset, 28.0, 28.0)));
    }
    fn sidebar_zones(&self, v: &mut Vec<(Zone, R)>, side: R) {
        let collapsed = self.data.settings.collapsed;
        let (x0, w, h) = (side.left + GAP, side.right - side.left, side.bottom);
        let (inner, top) = (w - 2.0 * GAP, self.side_top(side));
        let edge = if self.is_on_right() { side.left } else { side.right - 5.0 };
        v.insert(0, (Zone::Edge, r(edge, top + TOOLBAR, 5.0, h)));
        if collapsed {
            v.push((Zone::Menu, r(x0, top + 6.0, inner, 36.0)));
            v.push((Zone::ToggleSidebar, r(x0, h - 124.0, inner, 36.0)));
            v.push((Zone::Settings, r(x0, h - 84.0, inner, 36.0)));
        } else {
            v.push((Zone::Menu, r(x0, top + 6.0, 84.0, 36.0)));
            v.push((Zone::ToggleSidebar, r(side.right - 44.0, top + 6.0, 36.0, 36.0)));
            v.push((Zone::Settings, r(side.right - 44.0, h - 44.0, 36.0, 36.0)));
        }
        if self.single_toolbar() {
            self.single_zones(v, x0, top + 48.0, inner);
        }
        // From the bottom up: spaces, panels, player.
        let panels = self.data.settings.panels.len();
        let mut bottom = h - if collapsed { 124.0 } else { 44.0 };
        if collapsed {
            for i in (0..panels).rev() {
                bottom -= 40.0;
                v.push((Zone::WebPanel(i), r(x0, bottom, inner, 36.0)));
            }
            if self.playing().is_some() {
                v.push((Zone::PlayerMenu, r(x0, bottom - 40.0, inner, 36.0)));
            }
        } else {
            if panels > 0 {
                bottom -= 40.0;
                let step = (inner / panels as f32).min(40.0);
                for i in 0..panels {
                    v.push((Zone::WebPanel(i), r(x0 + i as f32 * step, bottom, step - 2.0, 36.0)));
                }
            }
            if self.has_player_card() {
                self.player_zones(v, r(x0, bottom - PLAYER - 4.0, inner, PLAYER));
            }
        }
        let columns = if collapsed { 1 } else { 3 };
        let c = (inner - 4.0 * (columns - 1) as f32) / columns as f32;
        let y0 = top + 52.0 + self.address_height();
        for (i, id) in self.pinned().enumerate() {
            let (x, y) = ((i % columns) as f32, (i / columns) as f32);
            v.push((Zone::Pinned(id), r(x0 + x * (c + 4.0), y0 + y * 48.0, c, 44.0)));
        }
        let list = self.tab_list();
        if !collapsed {
            v.push((Zone::SpaceName, r(x0, list.start - 32.0, inner, 28.0)));
        }
        let bottom = list.start + list.len;
        for (row, a) in self.row_places() {
            let shown = R { top: a.top.max(list.start), bottom: a.bottom.min(bottom), ..a };
            if shown.bottom - shown.top <= 1.0 {
                continue;
            }
            match row {
                Row::Tab(i) => {
                    v.push((Zone::Tab(self.tabs[i].id), shown));
                    if !collapsed && a.top >= list.start - 4.0 && a.bottom - 4.0 <= bottom {
                        self.tab_buttons(v, &self.tabs[i], a, 4.0);
                    }
                }
                Row::Folder(i) => v.push((Zone::Folder(self.folders[i].id), shown)),
                Row::Line if !collapsed && !self.unpinned().is_empty() => {
                    let width = self.d.measure(&t("clear_tabs"), &self.d.small) + 20.0;
                    v.push((Zone::ClearTabs, R { left: a.right - width, ..shown }));
                }
                Row::Line => {}
            }
        }
        v.push((Zone::NewTab, r(x0, list.start + list.total.min(list.len) + 2.0, inner, 36.0)));
        if self.private {
            // No spaces here.
        } else if collapsed {
            v.push((Zone::Space((self.current_space + 1) % self.data.spaces.len()), r(x0, h - 44.0, inner, 36.0)));
        } else {
            let n = self.data.spaces.len();
            let step = ((inner - 40.0) / n as f32).min(40.0);
            for i in 0..n {
                v.push((Zone::Space(i), r(x0 + i as f32 * step, h - 44.0, step - 2.0, 36.0)));
            }
        }
    }

    /// Every row of the list at its final place, even out of sight.
    fn row_places(&self) -> Vec<(Row, R)> {
        let (t, top, collapsed) = (self.tab_list(), self.tabs_on_top(), self.collapsed());
        let side = self.frame(true).side.unwrap_or_default();
        let (x0, inner) = (side.left + GAP, side.right - side.left - 2.0 * GAP);
        let mut at = t.start - self.scroll;
        let place = |(row, depth): (Row, usize)| {
            let height = row_height(row);
            let shift = if collapsed { 0.0 } else { (depth as f32 * INDENT).min(inner / 3.0) };
            let a = if top { r(at, 4.0, t.step - 4.0, 36.0) } else { r(x0 + shift, at, inner - shift, height - 2.0) };
            at += if top { t.step } else { height };
            (row, a)
        };
        self.rows().into_iter().map(place).collect()
    }
    /// Part of the list that a tab joins when it lands on this one. Live folders only take what their feed has.
    fn section(&self, i: usize) -> (bool, u64) {
        let o = &self.tabs[i];
        (o.kept, self.folder(o.folder).map_or(0, |f| if f.feed.is_empty() { f.id } else { f.parent }))
    }
    /// The same for a folder.
    fn inside(&self, i: usize) -> u64 {
        let f = &self.folders[i];
        if f.feed.is_empty() { f.id } else { f.parent }
    }

    /// Where a tab dropped at this position goes.
    pub(super) fn drop_place(&self, at: f32) -> DropPlace {
        let top = self.tabs_on_top();
        let edges = |a: &R| if top { (a.left, a.right) } else { (a.top, a.bottom) };
        let free = DropPlace { index: None, kept: false, folder: 0, mark: self.tab_list().start };
        let mut last = free;
        for (row, a) in self.row_places() {
            let (from, to) = edges(&a);
            let before = at < (from + to) / 2.0;
            let (index, (kept, folder)) = match row {
                Row::Tab(i) => (Some(if before { i } else { i + 1 }), self.section(i)),
                Row::Folder(i) => (None, (true, self.inside(i))),
                Row::Line => (None, (before, 0)),
            };
            // A tab lands inside a folder, so the mark goes under it.
            let mark = if before && !matches!(row, Row::Folder(_)) { from - 1.0 } else { to + 1.0 };
            last = DropPlace { index, kept, folder, mark };
            if at < to {
                return last;
            }
        }
        // Under the list, a tab is never pinned by accident.
        DropPlace { kept: false, folder: 0, ..last }
    }
    /// Whether the cursor has left the tab list for good, in the window that a tab is dragged from.
    pub fn is_far_from_tabs(&self, x: f32, y: f32) -> bool {
        let (w, h) = self.size();
        let far = if self.small {
            false
        } else if self.tabs_on_top() {
            y > STRIP + 60.0
        } else {
            self.frame(true).side.is_some_and(|a| x < a.left - 60.0 || x > a.right + 60.0)
        };
        far || x < -20.0 || y < -20.0 || x > w + 20.0 || y > h + 20.0
    }
    pub fn zone_rect(&self, z: Zone) -> Option<R> {
        self.all_zones().into_iter().find(|x| x.0 == z).map(|x| x.1)
    }
    pub fn hit_test(&self, x: f32, y: f32) -> Zone {
        // The top of the screen stops the mouse just over the first row, which must answer there too.
        let y = if y < TOP_SPACE && window::is_maximized(self.hwnd) { TOP_SPACE } else { y };
        let v = self.zones();
        let covered = self.overlays().iter().any(|a| contains(a, x, y));
        let behind = |z: Zone| {
            covered
                && matches!(
                    z,
                    Zone::Pane(_)
                        | Zone::HomeSearch
                        | Zone::HomeTile(_)
                        | Zone::AddTile
                        | Zone::CustomizeHome
                        | Zone::Splitter(_)
                        | Zone::Unlock
                        | Zone::StripButton
                        | Zone::StripClose
                        | Zone::CountYes
                        | Zone::CountNo
                        | Zone::CountMore
                )
        };
        let behind = |z: Zone| {
            behind(z)
                || covered && matches!(z, Zone::AsideEdge | Zone::AsideReload | Zone::AsideOpen | Zone::AsideClose)
        };
        let free = |z: &&(Zone, R)| !behind(z.0) && z.0 != Zone::Edge && z.0 != Zone::SpaceName && contains(&z.1, x, y);
        v.iter()
            .rev()
            .find(free)
            .or_else(|| v.iter().find(|z| z.0 == Zone::Edge && contains(&z.1, x, y)))
            .map_or(Zone::Nothing, |z| z.0)
    }
    pub fn shown_favorites(&self) -> usize {
        self.all_zones().iter().filter(|z| matches!(z.0, Zone::Favorite(_))).count()
    }
    pub fn scroll_by(&mut self, d: f32) {
        let top = self.tabs_on_top();
        let t = self.tab_list();
        // A wheel notch moves one tab on top, so small steps must not be rounded away.
        let d = if top && d != 0.0 { d.signum() * t.step } else { d };
        self.scroll = (self.scroll - d).clamp(0.0, t.max_scroll(top));
        self.invalidate();
    }
    pub(super) fn scroll_to(&mut self, id: u64) {
        self.scroll_to_row(|app, row| matches!(row, Row::Tab(i) if app.tabs[i].id == id));
    }
    pub(super) fn scroll_to_folder(&mut self, id: u64) {
        self.scroll_to_row(|app, row| matches!(row, Row::Folder(i) if app.folders[i].id == id));
    }
    fn scroll_to_row(&mut self, is_it: impl Fn(&App, Row) -> bool) {
        let (t, top) = (self.tab_list(), self.tabs_on_top());
        let Some((_, a)) = self.row_places().into_iter().find(|x| is_it(self, x.0)) else { return };
        let from = if top { a.left } else { a.top } - t.start + self.scroll;
        let length = if top { t.step } else { ROW };
        let visible = if top { (t.len / t.step + 0.01).floor() * t.step } else { t.len };
        self.scroll = self.scroll.min(from).max(from + length - visible).clamp(0.0, t.max_scroll(top));
    }
    /// Moves a dragged tab to the position under the cursor.
    pub fn drag_tab(&mut self, id: u64, at: f32) {
        let (t, top) = (self.tab_list(), self.tabs_on_top());
        let over = |a: &R| {
            if top { at >= a.left && at < a.right } else { at >= a.top && at < a.bottom }
        };
        let Some(i) = self.index_of(id).filter(|_| at >= t.start && at < t.start + t.len) else { return };
        let Some((row, _)) = self.row_places().into_iter().find(|x| over(&x.1)) else { return };
        let (target, (kept, folder)) = match row {
            Row::Tab(j) if j == i => return,
            Row::Tab(j) => (Some(self.tabs[j].id), self.section(j)),
            Row::Folder(j) => (None, (true, self.inside(j))),
            // Crossing the line pins the tab, or lets it go.
            Row::Line => (None, (!self.tabs[i].kept, 0)),
        };
        if target.is_none() && (self.tabs[i].kept, self.tabs[i].folder) == (kept, folder) {
            return;
        }
        let j = match target {
            Some(id) => self.index_of(id),
            // Entering from above or below, next to the edge that was crossed.
            None => {
                let same = |o: &Tab| self.is_listed(o) && (o.kept, o.folder) == (kept, folder);
                let mut places = (0..self.tabs.len()).filter(|k| *k != i && same(&self.tabs[*k]));
                if kept && folder == 0 { places.next_back() } else { places.next() }
            }
        };
        self.place_tab(id, kept, folder);
        if let Some(j) = j {
            let o = self.tabs.remove(i);
            let j = if target.is_none() && i < j { j - 1 } else { j };
            let j = if target.is_none() && kept && folder == 0 { j + 1 } else { j };
            self.tabs.insert(j, o);
        }
        self.data.dirty = true;
        self.invalidate();
    }
    pub(super) fn measure_favorites(&mut self) {
        let entries = folder_entries(self.favorites(), &[]);
        let width = |i: usize| self.d.measure(entry_name(&self.favorites()[i], 0), &self.d.small).min(140.0) + 42.0;
        self.favorite_bar = entries.into_iter().map(|i| (i, width(i))).collect();
    }

    // Painting
    /// Colors behind everything, and their grain.
    fn ground(&self) -> (Vec<D2D1_COLOR_F>, f32) {
        let e = &self.data.spaces[self.current_space];
        if self.contrast.is_some() || self.private {
            return (vec![self.theme().base], 0.0);
        }
        (colors::ground(e.hue, &e.colors, e.intensity, self.dark()), e.grain / 100.0)
    }
    fn extension_icon(&mut self, i: usize) -> Option<ID2D1Bitmap> {
        let id = &self.data.extensions.get(i)?.id;
        if let Some(icon) = self.icon_cache.get(id) {
            return icon.clone();
        }
        let icon = self.canvas.as_ref().zip(extensions::icon(id)).and_then(|(t, data)| self.d.image(t, &data).ok());
        self.icon_cache.insert(id.clone(), icon.clone());
        icon
    }
    fn site_icon(&mut self, url: &str) -> Option<ID2D1Bitmap> {
        let h = host(url).to_string();
        if h.is_empty() {
            return None;
        }
        if let Some(i) = self.icon_cache.get(&h) {
            return i.clone();
        }
        let data = self.private_icons.get(&h).cloned().or_else(|| std::fs::read(icon_path(url)).ok());
        let i = self.canvas.as_ref().zip(data).and_then(|(t, data)| self.d.image(t, &data).ok());
        self.icon_cache.insert(h, i.clone());
        i
    }
    pub(super) fn can_go(&self, back: bool) -> bool {
        let Some(p) = self.active_tab().and_then(Tab::page) else { return false };
        let mut b = Default::default();
        unsafe { if back { p.web.CanGoBack(&mut b) } else { p.web.CanGoForward(&mut b) } }.is_ok() && b.as_bool()
    }
    pub fn paint(&mut self) {
        if self.canvas.is_none() {
            self.icon_cache.clear();
            self.home_picture = None;
            self.canvas = self.d.canvas(self.hwnd, self.dpi, self.glass).ok();
        }
        let zones = self.zones();
        let urls: Vec<_> = self.tabs.iter().map(|o| o.url.clone()).collect();
        let tab_icons: Vec<_> = urls.iter().map(|u| self.site_icon(u)).collect();
        let shown = zones.iter().filter(|z| matches!(z.0, Zone::Favorite(_))).count();
        let urls: Vec<_> =
            self.favorite_bar.iter().take(shown).map(|(i, _)| (*i, self.favorites()[*i].url.clone())).collect();
        let favorite_icons: HashMap<_, _> = urls.iter().map(|(i, u)| (*i, self.site_icon(u))).collect();
        let urls: Vec<_> = self.data.settings.panels.iter().map(|p| p.url.clone()).collect();
        let panel_icons: Vec<_> = urls.iter().map(|u| self.site_icon(u)).collect();
        let urls: Vec<_> = self.tiles.iter().map(|f| f.url.clone()).collect();
        let tile_icons: Vec<_> = urls.iter().map(|u| self.site_icon(u)).collect();
        let picture = self.home_picture();
        let home = self.home_theme();
        let buttons = zones.iter().filter_map(|z| if let Zone::Extension(i) = z.0 { Some(i) } else { None });
        let extension_icons: HashMap<_, _> = buttons.map(|i| (i, self.extension_icon(i))).collect();

        let (width, height) = self.size();
        let (page, side) = (self.page_rect(), self.frame(true).side.unwrap_or_default());
        let (kept, rows) = (self.tabs_on_top() as i32, self.address_height() as i32);
        let edges = [width, height, page.left, page.right, page.top, side.left].map(|v| v as i32);
        let painted = [edges[0], edges[1], edges[2], edges[3], edges[4], edges[5], kept, rows];
        let still = !self.animated || std::mem::replace(&mut self.painted, painted) != painted;
        let Some(tl) = self.canvas.as_ref() else { return };
        let (c, d, m) = (self.theme(), &self.d, &self.motion);
        m.begin(still);
        let (collapsed, top) = (self.collapsed(), self.tabs_on_top());
        tl.begin(c.base);
        let (ground, grain) = self.ground();
        let whole = r(0.0, 0.0, width, height);
        if self.glass || ground.len() > 1 || grain > 0.0 {
            tl.ground(whole, &ground, grain);
        }

        let panes = self.panes(self.area());
        if panes.is_empty() {
            let a = self.page_rect();
            tl.fill(a, 0.0, c.field);
            if self.is_locked() {
                let (middle, width) = ((a.top + a.bottom) / 2.0, a.right - a.left);
                let x = (a.left + a.right) / 2.0;
                d.logo(tl, x - 32.0, middle - 108.0, 64.0, c.accent);
                let name = t("space_locked").replace("{0}", &self.data.spaces[self.current_space].name);
                tl.text(&name, r(a.left + 16.0, middle - 24.0, width - 32.0, 24.0), &d.center, c.ink);
                tl.text(
                    &t("space_locked_hint"),
                    r(a.left + 16.0, middle + 2.0, width - 32.0, 24.0),
                    &d.center,
                    c.muted,
                );
            }
        }
        if panes.is_empty() && !self.is_locked() {
            let a = self.page_rect();
            let (x, y) = (a.left + 32.0, a.top + 28.0);
            tl.text(&t("empty"), r(x, y, a.right - x, 24.0), &d.bold, c.ink);
            tl.text(&t("empty_hint"), r(x, y + 24.0, a.right - x, 24.0), &d.small, c.ink);
        }
        for (id, a) in &panes {
            let (a, active) = (*a, *id == self.active);
            if active && panes.len() > 1 {
                tl.outline(grown(a, 3.0), 0.0, 2.0, c.accent);
            }
            let Some(o) = self.index_of(*id).map(|i| &self.tabs[i]).filter(|o| o.page.is_none()) else { continue };
            tl.fill(a, 0.0, c.field);
            if o.is_home() {
                let (x, y, width) = ((a.left + a.right) / 2.0, home_top(a), a.right - a.left);
                if let Some(b) = &picture {
                    tl.cover(b, a, 0.0);
                    // Keeps the names readable on a bright picture.
                    tl.fill(a, 0.0, D2D1_COLOR_F { a: 0.38, ..Default::default() });
                } else if let Some(color) = self.home_color() {
                    tl.fill(a, 0.0, color);
                }
                d.logo(tl, x - 37.0, y, 74.0, home.accent);
                if self.private && active && y + 260.0 < a.bottom {
                    tl.text(&t("private_window"), r(a.left, y + 176.0, width, 24.0), &d.center, c.ink);
                    for (i, line) in ["private_hint", "private_limit"].iter().enumerate() {
                        let y = y + 206.0 + i as f32 * 22.0;
                        tl.text(&t(line), r(a.left + 16.0, y, width - 32.0, 22.0), &d.center, c.muted);
                    }
                }
            }
        }

        if let (Some(a), Some(o)) = (self.aside_rect().filter(|_| !self.is_full()), self.aside()) {
            tl.fill(a, 0.0, c.field);
            let room = (a.right - a.left - 140.0).max(1.0);
            tl.text(&o.name(), r(a.left + 14.0, a.top, room, ASIDE_HEAD), &d.bold, c.ink);
        }

        if let (Some(a), Some(button)) =
            (self.strip_area(), zones.iter().find(|z| z.0 == Zone::StripButton).map(|z| z.1))
        {
            tl.fill(a, 8.0, c.field);
            d.logo(tl, a.left + 10.0, a.top + 9.0, 18.0, c.accent);
            let x = a.left + 36.0;
            let text = self.strip_text();
            tl.text(&text, r(x, a.top, (button.left - x - 8.0).max(1.0), a.bottom - a.top), &d.text, c.ink);
        }

        if let Some(a) = self.count_area() {
            tl.fill(a, 8.0, c.field);
            let y = (a.top + a.bottom) / 2.0;
            d.logo(tl, a.left + 10.0, y - 9.0, 18.0, c.accent);
            let answers = zones.iter().filter(|z| matches!(z.0, Zone::CountYes | Zone::CountNo | Zone::CountMore));
            let end = answers.map(|z| z.1.left).fold(a.right, f32::min) - 8.0;
            let x = a.left + 36.0;
            let (ask, room) = (t("count_ask"), (end - x).max(1.0));
            // A short text rather than half a question.
            let ask = if d.measure(&ask, &d.text) > room { t("count") } else { ask };
            tl.text(&ask, r(x, a.top, room, a.bottom - a.top), &d.text, c.ink);
        }

        // A site icon, or the first letter of its name while the icon is unknown.
        let badge = |name: &str, icon: &Option<ID2D1Bitmap>, a: R, state: TabState, ink: D2D1_COLOR_F| {
            let opacity = match state {
                TabState::Awake => 1.0,
                TabState::Asleep => 0.65,
                TabState::Unloaded => 0.45,
            };
            if let Some(b) = icon {
                return tl.image(b, a, opacity);
            }
            // Letters need a little more room than pictures.
            let a = r(a.left - 2.0, a.top - 2.0, a.right - a.left + 4.0, a.bottom - a.top + 4.0);
            tl.fill(a, if a.right - a.left > 24.0 { 8.0 } else { 4.0 }, fade(ink, 0.16 * opacity));
            let n: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            tl.text(&n, a, &d.letter, fade(ink, opacity));
        };
        let tab_icon = |i: usize, x: f32, y: f32| {
            let o = &self.tabs[i];
            match o.url.as_str() {
                _ if !o.icon.is_empty() => tl.text(&o.icon, r(x - 4.0, y - 4.0, 24.0, 24.0), &d.icon, c.ink),
                HOME_URL => d.logo(tl, x - 1.0, y - 1.0, 18.0, c.accent),
                u if o.is_app_page() => tl.text(page_glyph(u), r(x - 4.0, y - 4.0, 24.0, 24.0), &d.icon, c.ink),
                _ => badge(&o.name(), &tab_icons[i], r(x, y, 16.0, 16.0), o.state, c.ink),
            }
            if o.is_recording() {
                tl.fill(r(x + 8.0, y + 8.0, 12.0, 12.0), 6.0, c.base);
                tl.fill(r(x + 10.0, y + 10.0, 8.0, 8.0), 4.0, c.danger);
            }
        };
        let mut overlays = self.overlays();
        for (z, a) in &zones {
            let (z, mut a) = (*z, *a);
            // Bars that hide come after the pages, and cover them.
            if !overlays.is_empty() && access::group_of(z) != Some(access::PAGE) {
                tl.zoom(R::default(), 1.0);
                for a in overlays.drain(..) {
                    tl.ground(a, &ground, grain);
                }
            }
            let hovered = self.hover == z;
            let hover = m.switch(Key::Hover(z), hovered, SMOOTH);
            let press = m.switch(Key::Press(z), self.pressed == z, QUICK);
            if z == Zone::NewTab {
                let at = if top { a.left } else { a.top };
                let d = m.ease(Key::Start(z), at, at, SMOOTH) - at;
                a = if top { r(at + d, a.top, a.right - at, a.bottom - a.top) } else { shifted(a, d) };
            }
            // Pressed buttons sink in, the smaller the deeper.
            let depth = match z {
                Zone::Minimize | Zone::Maximize | Zone::Close | Zone::Edge => 0.0,
                _ => (5.0 / (a.right - a.left).max(1.0)).min(0.12),
            };
            tl.zoom(a, 1.0 - depth * press);
            let (width, middle) = (a.right - a.left, (a.left + a.right) / 2.0);
            let glyph = |g: &str, strong: bool| {
                tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover));
                tl.text(g, a, &d.icon, if strong { c.ink } else { c.muted });
            };
            match z {
                Zone::Menu => {
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Menu), SMOOTH);
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover.max(open)));
                    let y = (a.top + a.bottom) / 2.0 - 11.0;
                    if width > 60.0 {
                        d.logo(tl, a.left + 8.0, y, 22.0, c.accent);
                        tl.text(window::APP_NAME, r(a.left + 38.0, a.top, width - 40.0, 36.0), &d.bold, c.ink);
                    } else {
                        d.logo(tl, middle - 11.0, y, 22.0, c.accent);
                    }
                }
                Zone::Unlock => {
                    tl.fill(a, 12.0, fade(c.ink, 0.12 + 0.06 * hover));
                    tl.text(&t("space_unlock"), a, &d.center, c.ink);
                }
                Zone::StripButton => {
                    tl.fill(a, 8.0, fade(c.ink, 0.12 + 0.06 * hover));
                    tl.text(&t(self.strip().map_or("", |s| s.button())), a, &d.center, c.ink);
                }
                Zone::StripClose => glyph("\u{E711}", true),
                Zone::CountYes | Zone::CountNo => {
                    tl.fill(a, 8.0, fade(c.ink, 0.12 + 0.06 * hover));
                    tl.text(&t(if z == Zone::CountYes { "count_yes" } else { "count_no" }), a, &d.center, c.ink);
                }
                Zone::CountMore => {
                    tl.fill(a, 8.0, fade(c.ink, 0.06 * hover));
                    tl.text(&t("count_more"), a, &d.center, c.muted);
                }
                Zone::Tool(i) => glyph(TOOLS[i].1, true),
                Zone::WebPanel(i) => {
                    let Some(p) = self.data.settings.panels.get(i) else { continue };
                    let on = m.switch(Key::On(z), self.is_panel_shown(i), SMOOTH);
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover.max(on)));
                    let icon = panel_icons.get(i).cloned().flatten();
                    let y = (a.top + a.bottom) / 2.0;
                    badge(&p.name, &icon, r(middle - 8.0, y - 8.0, 16.0, 16.0), TabState::Awake, c.ink);
                }
                Zone::AsideReload => glyph("\u{E72C}", true),
                Zone::AsideOpen => glyph("\u{E8A7}", true),
                Zone::AsideClose => glyph("\u{E711}", true),
                Zone::AsideEdge => {
                    let held = m.switch(Key::On(z), self.resizing_aside, SMOOTH);
                    let y = (a.top + a.bottom) / 2.0;
                    tl.fill(r(middle - 2.0, y - 20.0, 4.0, 40.0), 2.0, mix(c.surface, c.accent, hover.max(held)));
                }
                Zone::PlayerMenu => {
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Player), SMOOTH);
                    tl.fill(a, 8.0, fade(c.surface, open * (1.0 - hover)));
                    glyph("\u{E8D6}", true);
                }
                Zone::Player => {
                    let Some((i, p)) = self.playing().and_then(|o| Some((self.index_of(o.id)?, o.player.as_ref()?)))
                    else {
                        continue;
                    };
                    tl.zoom(a, 1.0);
                    tl.fill(a, 10.0, mix(c.field, c.surface, hover));
                    tab_icon(i, a.left + 12.0, a.top + 14.0);
                    let o = &self.tabs[i];
                    let title = if p.title.is_empty() { o.name() } else { p.title.clone() };
                    let artist = if p.artist.is_empty() { host(&o.url) } else { &p.artist };
                    tl.text(&title, r(a.left + 38.0, a.top + 4.0, width - 72.0, 20.0), &d.small, c.ink);
                    tl.text(artist, r(a.left + 38.0, a.top + 23.0, width - 48.0, 18.0), &d.small, c.muted);
                }
                Zone::PlayerKey(k) => {
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover));
                    let small = k == PlayerKey::Dismiss;
                    tl.text(self.player_glyph(k), a, if small { &d.tiny } else { &d.icon }, c.ink);
                }
                Zone::ToggleSidebar if self.is_on_right() => glyph("\u{E90D}", true),
                Zone::ToggleSidebar => glyph("\u{E90C}", true),
                Zone::Settings => glyph("\u{E713}", true),
                Zone::Back => glyph("\u{E72B}", self.can_go(true)),
                Zone::Forward => glyph("\u{E72A}", self.can_go(false)),
                Zone::Reload => {
                    glyph(if self.active_tab().is_some_and(|o| o.loading) { "\u{E711}" } else { "\u{E72C}" }, true)
                }
                Zone::Downloads => {
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Downloads), SMOOTH);
                    tl.fill(a, 8.0, fade(c.surface, open * (1.0 - hover)));
                    glyph("\u{E896}", true);
                    if let Some(p) = self.download_progress() {
                        let p = m.ease(Key::Progress, p, p, SLOW);
                        let track = r(a.left + 7.0, a.bottom - 6.0, width - 14.0, 3.0);
                        tl.fill(track, 1.5, c.raised);
                        tl.fill(r(track.left, track.top, (width - 14.0) * p, 3.0), 1.5, c.accent);
                    }
                }
                Zone::Minimize | Zone::Maximize | Zone::Close => {
                    let rgb = |r, g, b| D2D1_COLOR_F { r, g, b, a: 1.0 };
                    let closing = z == Zone::Close;
                    tl.fill(a, 0.0, fade(if closing { rgb(0.77, 0.17, 0.11) } else { c.surface }, hover));
                    let g = match z {
                        Zone::Minimize => "\u{E921}",
                        Zone::Maximize if unsafe { IsZoomed(self.hwnd).as_bool() } => "\u{E923}",
                        Zone::Maximize => "\u{E922}",
                        _ => "\u{E8BB}",
                    };
                    tl.text(g, a, &d.tiny, if closing { mix(c.ink, rgb(1.0, 1.0, 1.0), hover) } else { c.ink });
                }
                Zone::Address | Zone::HomeSearch => {
                    let home = z == Zone::HomeSearch;
                    let fill = if home { mix(c.base, c.surface, hover) } else { mix(c.field, c.raised, hover) };
                    tl.fill(a, if home { 12.0 } else { 8.0 }, fill);
                    let inset = if home { 12.0 } else { 4.0 };
                    if !home && width < 60.0 {
                        glyph("\u{E721}", true);
                        continue;
                    }
                    let site = zones.iter().find(|z| !home && z.0 == Zone::Site).map(|z| z.1);
                    if site.is_none() {
                        tl.text("\u{E721}", r(a.left + inset, a.top, 32.0, a.bottom - a.top), &d.icon, c.ink);
                    }
                    let s = match self.active_tab() {
                        // Addresses go from left to right in every language.
                        Some(o) if o.is_site() && i18n::is_rtl() => format!("\u{202A}{}\u{202C}", display_url(&o.url)),
                        Some(o) if o.is_site() => display_url(&o.url).to_string(),
                        Some(o) if !o.is_home() => {
                            if o.is_app_page() {
                                o.name()
                            } else {
                                o.url.clone()
                            }
                        }
                        _ => String::new(),
                    };
                    let (s, ink) = if s.is_empty() { (t("search_placeholder"), c.muted) } else { (s, c.ink) };
                    // The text stops before the first button.
                    let inside = |z: &&(Zone, R)| {
                        z.1.top < a.bottom
                            && matches!(z.0, Zone::Shield | Zone::Logins | Zone::Install | Zone::Zoom | Zone::Float)
                    };
                    let end = zones.iter().filter(inside).map(|z| a.right - z.1.left + 6.0).fold(10.0, f32::max);
                    let x = site.map_or(a.left + inset + 36.0, |s| s.right + 6.0);
                    tl.text(&s, r(x, a.top, (a.right - end - x).max(1.0), a.bottom - a.top), &d.text, ink);
                }
                Zone::Site => {
                    let Some(o) = self.active_tab() else { continue };
                    let open = self.popover.is_open(PopoverKind::Site) || self.popover.is_open(PopoverKind::Ask);
                    let open = m.switch(Key::On(z), open, SMOOTH);
                    tl.fill(a, 6.0, fade(c.base, hover.max(open)));
                    let connection = self.connection(o);
                    let (g, ink) = match (o.requests.first(), o.media()) {
                        (Some(q), _) => (engine::PERMISSIONS[q.kind].2, c.accent),
                        (_, m) if m & tasks::CAMERA != 0 => ("\u{E722}", c.danger),
                        (_, m) if m & tasks::MICROPHONE != 0 => ("\u{E720}", c.danger),
                        (_, m) if m & tasks::SCREEN != 0 => ("\u{E7F4}", c.danger),
                        (_, m) if m & tasks::POSITION != 0 => ("\u{E707}", c.accent),
                        _ if connection.is_safe() => (connection.glyph(), c.ink),
                        _ => (connection.glyph(), c.danger),
                    };
                    tl.text(g, r(a.left, a.top, 32.0, 32.0), &d.icon, ink);
                    if let Some(s) = self.site_warning().filter(|_| width > 40.0) {
                        tl.text(&s, r(a.left + 32.0, a.top, width - 32.0, 32.0), &d.small, c.danger);
                    }
                }
                Zone::Split => {
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Split), SMOOTH);
                    tl.fill(a, 8.0, fade(c.surface, open * (1.0 - hover)));
                    glyph(SPLIT_GLYPH, true);
                }
                Zone::Splitter(i) => {
                    let held = m.switch(Key::On(z), self.splitting == Some(i), SMOOTH);
                    let (x, y, tall) = (middle, (a.top + a.bottom) / 2.0, a.bottom - a.top > width);
                    let mark = if tall { r(x - 2.0, y - 20.0, 4.0, 40.0) } else { r(x - 20.0, y - 2.0, 40.0, 4.0) };
                    tl.fill(mark, 2.0, mix(c.surface, c.accent, hover.max(held)));
                }
                Zone::Zoom => {
                    let zoom = self.active_tab().map_or(1.0, |o| o.zoom);
                    tl.fill(a, 6.0, mix(c.base, c.surface, hover));
                    let s = format!("{} %", (zoom * 100.0).round());
                    let w = self.d.measure(&s, &d.small);
                    tl.text(&s, r(a.left + (width - w) / 2.0, a.top, w + 2.0, 28.0), &d.small, c.ink);
                }
                Zone::Float => {
                    tl.fill(a, 6.0, fade(c.base, hover));
                    tl.text(tools::FLOAT_GLYPH, a, &d.icon, c.ink);
                }
                Zone::Logins => {
                    tl.fill(a, 6.0, fade(c.base, hover));
                    tl.text("\u{E8D7}", a, &d.icon, c.ink);
                }
                Zone::OpenInMain => {
                    tl.fill(a, 6.0, mix(c.surface, c.raised, hover));
                    tl.text(&t("open_in_main"), r(a.left + 12.0, a.top, width, 28.0), &d.small, c.ink);
                }
                Zone::Install => {
                    tl.fill(a, 6.0, mix(c.base, c.surface, hover));
                    tl.text(&self.install_label(), r(a.left + 12.0, a.top, width, 28.0), &d.small, c.ink);
                }
                Zone::Extension(i) => {
                    let (Some(x), Some(icon)) = (self.data.extensions.get(i), extension_icons.get(&i)) else {
                        continue;
                    };
                    let open = m.switch(Key::On(z), self.is_panel_of(i), SMOOTH);
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover.max(open)));
                    badge(&x.name, icon, r(a.left + 9.0, a.top + 9.0, 18.0, 18.0), TabState::Awake, c.ink);
                }
                Zone::MoreExtensions => {
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Extensions), QUICK);
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover.max(open)));
                    tl.text("\u{EA86}", r(a.left + 1.0, a.top, 24.0, 36.0), &d.icon, c.ink);
                    // The arrow points up while the list is open.
                    tl.turned("\u{E70D}", r(a.left + 21.0, a.top, 14.0, 36.0), &d.tiny, c.muted, open / 2.0);
                }
                Zone::Shield => {
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Shield), QUICK);
                    tl.fill(a, 6.0, fade(c.base, hover.max(open)));
                    let off = (!self.data.settings.blocker || self.is_site_allowed()) as u8 as f32;
                    let count = self.active_tab().map_or(0, |o| o.blocked);
                    if count > 0 && off == 0.0 {
                        // The shield goes up a little to leave room for the number.
                        tl.text("\u{EA18}", r(a.left, a.top - 5.0, width, 32.0), &d.icon, c.ink);
                        let text = if count > 999 { "999+".into() } else { count.to_string() };
                        tl.text(&text, r(a.left, a.top + 18.0, width, 13.0), &d.tiny, c.muted);
                    } else {
                        tl.text("\u{EA18}", a, &d.icon, c.ink);
                    }
                    let line = m.ease(Key::Shield(self.active), off, off, SMOOTH);
                    if line > 0.0 {
                        let x = a.left + 7.0;
                        tl.line(x, x + (width - 14.0) * line, (a.top + a.bottom) / 2.0, c.ink);
                    }
                }
                Zone::Star => {
                    tl.fill(a, 6.0, fade(c.base, hover));
                    let on = self.active_tab().is_some_and(|o| self.favorite_index(&o.url).is_some());
                    let v = m.ease(Key::Star(self.active), on as u8 as f32, on as u8 as f32, SLOW);
                    // The star grows for a moment when it is switched.
                    tl.zoom(a, 1.0 - depth * press + 0.45 * (v * std::f32::consts::PI).sin().max(0.0));
                    tl.text(if on { "\u{E735}" } else { "\u{E734}" }, a, &d.icon, mix(c.ink, c.accent, v));
                }
                Zone::Favorite(i) => {
                    let (Some(f), Some(icon)) = (self.favorites().get(i), favorite_icons.get(&i)) else { continue };
                    let open = m.switch(Key::On(z), self.popover.is_open(PopoverKind::Folder(i, 1)), SMOOTH);
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover.max(open)));
                    let name = entry_name(f, 0);
                    if !f.folder.is_empty() {
                        tl.text("\u{E8B7}", r(a.left + 4.0, a.top, 28.0, 28.0), &d.icon, c.ink);
                    } else {
                        badge(name, icon, r(a.left + 10.0, a.top + 6.0, 16.0, 16.0), TabState::Awake, c.ink);
                    }
                    tl.text(name, r(a.left + 34.0, a.top, width - 40.0, 28.0), &d.small, c.ink);
                }
                Zone::MoreFavorites => glyph("\u{E712}", true),
                Zone::HomeTile(i) => {
                    let (Some(f), Some(icon)) = (self.tiles.get(i), tile_icons.get(i)) else { continue };
                    tl.fill(a, 12.0, fade(home.base, hover));
                    let name = favorite_name(f);
                    let size = if icon.is_some() { 28.0 } else { 24.0 };
                    let place = r(middle - size / 2.0, a.top + 30.0 - size / 2.0 - 3.0 * hover, size, size);
                    badge(name, icon, place, TabState::Awake, home.ink);
                    tl.text(name, r(a.left + 4.0, a.top + 52.0, width - 8.0, 24.0), &d.center, home.ink);
                }
                Zone::AddTile => {
                    tl.fill(a, 12.0, fade(home.base, hover));
                    let ring = r(middle - 18.0, a.top + 12.0 - 3.0 * hover, 36.0, 36.0);
                    tl.fill(ring, 18.0, fade(home.ink, 0.12 + 0.08 * hover));
                    tl.text("\u{E710}", ring, &d.icon, home.ink);
                    tl.text(&t("add"), r(a.left + 4.0, a.top + 52.0, width - 8.0, 24.0), &d.center, home.ink);
                }
                Zone::CustomizeHome => {
                    tl.fill(a, 8.0, fade(home.base, hover));
                    tl.text("\u{E70F}", a, &d.icon, home.ink);
                }
                Zone::Local(i) => {
                    let (glyph, name, action) = LOCAL_TOOLS[i];
                    let narrow = self.active_tab().is_some_and(|o| o.phone) && action == Action::Tool(Tool::PhoneWidth);
                    let on = m.switch(Key::On(z), narrow, SMOOTH);
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover.max(on)));
                    tl.text(glyph, r(a.left + 4.0, a.top, 28.0, 28.0), &d.icon, c.ink);
                    if width > 40.0 {
                        tl.text(&t(name), r(a.left + 36.0, a.top, width - 38.0, 28.0), &d.small, c.ink);
                    }
                }
                Zone::Pinned(id) => {
                    let Some(i) = self.index_of(id) else { continue };
                    let on = m.switch(Key::On(z), id == self.active, SMOOTH).max(hover);
                    tl.fill(a, 8.0, mix(c.field, c.raised, on));
                    tab_icon(i, middle - 8.0, (a.top + a.bottom) / 2.0 - 8.0);
                }
                Zone::SpaceName => {
                    let private = self.private.then(|| t("private_window"));
                    let name = private.as_ref().unwrap_or(&self.data.spaces[self.current_space].name);
                    tl.text(name, r(a.left + 12.0, a.top, width - 16.0, 28.0), &d.bold, c.ink);
                }
                Zone::NewTab if collapsed || top => glyph("\u{E710}", true),
                Zone::NewTab => {
                    tl.fill(a, 8.0, fade(mix(c.surface, c.raised, press), hover));
                    tl.text("\u{E710}", r(a.left + 8.0, a.top, 24.0, 36.0), &d.icon, c.ink);
                    tl.text(&t("new_tab"), r(a.left + 42.0, a.top, width - 46.0, 36.0), &d.text, c.ink);
                }
                // Painted with the list, which can be moving.
                Zone::Tab(_) | Zone::CloseTab(_) | Zone::Sound(_) | Zone::Folder(_) | Zone::ClearTabs => {}
                // Painted by their own windows.
                Zone::CloseGlance | Zone::OpenGlance | Zone::SplitGlance => {}
                Zone::PopoverItem(_) | Zone::Suggestion(_) => {}
                Zone::Space(i) => {
                    let i = if collapsed { self.current_space } else { i };
                    let on = m.switch(Key::On(z), i == self.current_space, SMOOTH);
                    tl.fill(a, 8.0, fade(c.surface, on.max(hover)));
                    let ink = mix(c.muted, c.ink, on);
                    tl.text(SPACE_ICONS[self.data.spaces[i].icon % 10], a, &d.icon, ink);
                }
                Zone::Edge | Zone::Pane(_) | Zone::Nothing => {}
            }
            // Contrast themes have too few colors to tell these apart.
            if self.contrast.is_some() {
                match z {
                    Zone::Address | Zone::HomeSearch => tl.outline(a, 8.0, 1.0, c.ink),
                    Zone::Edge | Zone::Pane(_) | Zone::Splitter(_) | Zone::AsideEdge => {}
                    Zone::Tab(_) | Zone::CloseTab(_) | Zone::Sound(_) | Zone::Folder(_) | Zone::ClearTabs => {}
                    _ => tl.outline(a, 8.0, 1.0, fade(c.accent, hover)),
                }
            }
        }
        tl.zoom(R::default(), 1.0);
        self.paint_tabs(tl, &c, tab_icon);
        if let Some((_, a)) = self.focus.and_then(|f| zones.iter().find(|z| z.0 == f)) {
            tl.outline(*a, 8.0, 2.0, c.ink);
        }
        if top && self.strip_spaces() > 0 && !self.is_full() && self.frame(false).bar.is_some() {
            let x = 48.0 + self.strip_spaces() as f32 * 40.0 + 3.0;
            tl.fill(r(x, 12.0, 1.0, 20.0), 0.0, c.muted);
        }
        if !tl.end() {
            self.canvas = None;
            self.invalidate();
        } else if m.end() {
            self.invalidate();
        }
    }
    /// Tabs glide to their place when the list changes or scrolls.
    fn paint_tabs(&self, tl: &Canvas, c: &Theme, tab_icon: impl Fn(usize, f32, f32)) {
        let (frame, whole) = (self.frame(false), self.frame(true));
        if self.small || self.is_full() || frame.side.is_none() && (frame.bar.is_none() || !self.tabs_on_top()) {
            return;
        }
        let side = whole.side.unwrap_or_default();
        let (m, d) = (&self.motion, &self.d);
        let (collapsed, top) = (self.collapsed(), self.tabs_on_top());
        let list = self.tab_list();
        let area = if top {
            r(list.start, 0.0, list.len, STRIP)
        } else {
            r(side.left, list.start, side.right - side.left, list.len)
        };
        // The tabs of a space come from its side of the others.
        let space = self.data.spaces.get(self.current_space).map_or(0, |e| e.id);
        let slide = m.ease(Key::Slide(space), self.came_from * 40.0, 0.0, SMOOTH);
        tl.clip(Some(area));
        let rows: Vec<_> = self
            .row_places()
            .into_iter()
            .map(|(row, a)| {
                let (z, id) = match row {
                    Row::Tab(i) => (Zone::Tab(self.tabs[i].id), self.tabs[i].id),
                    Row::Folder(i) => (Zone::Folder(self.folders[i].id), self.folders[i].id),
                    Row::Line => (Zone::ClearTabs, 0),
                };
                let appear = if id == 0 { 1.0 } else { m.switch(Key::Appear(id), true, SMOOTH) };
                let appear = appear * (1.0 - slide.abs() / 40.0).clamp(0.0, 1.0);
                let a = R { left: a.left + slide, right: a.right + slide, ..a };
                let a = if top {
                    let x = m.ease(Key::Start(z), a.left, a.left, SMOOTH);
                    let width = a.right - a.left;
                    r(x, a.top, m.ease(Key::Length(z), width, width, SMOOTH), a.bottom - a.top)
                } else {
                    let y = m.ease(Key::Start(z), a.top, a.top, SMOOTH);
                    r(a.left - 10.0 * (1.0 - appear), y, a.right - a.left, a.bottom - a.top)
                };
                (row, z, a, appear)
            })
            .collect();
        // Tabs shown together share a background.
        let split = |row: Row| if let Row::Tab(i) = row { self.tabs[i].split } else { 0 };
        for group in rows.chunk_by(|a, b| split(a.0) == split(b.0)) {
            if split(group[0].0) != 0 && group.len() > 1 {
                let (from, to) = (group[0].2, group[group.len() - 1].2);
                tl.fill(R { right: to.right, bottom: to.bottom, ..from }, 8.0, c.field);
            }
        }
        for (row, z, a, appear) in rows {
            if a.right < area.left || a.left > area.right || a.bottom < area.top || a.top > area.bottom {
                continue;
            }
            match row {
                Row::Tab(i) => self.paint_tab(tl, c, i, a, appear, &tab_icon),
                Row::Folder(i) => self.paint_folder(tl, c, i, a, appear),
                Row::Line => {
                    tl.opacity(1.0);
                    tl.zoom(R::default(), 1.0);
                    let y = (a.top + a.bottom) / 2.0;
                    let text = t("clear_tabs");
                    let shown = !collapsed && !self.unpinned().is_empty();
                    let width = if shown { d.measure(&text, &d.small) + 20.0 } else { 0.0 };
                    tl.fill(r(a.left + 4.0, y, a.right - a.left - 8.0 - width, 1.0), 0.0, fade(c.muted, 0.5));
                    if shown {
                        let hover = m.switch(Key::Hover(z), self.hover == z, SMOOTH);
                        let b = r(a.right - width, a.top + 1.0, width, a.bottom - a.top - 2.0);
                        tl.fill(b, 6.0, fade(c.surface, hover));
                        tl.text(
                            &text,
                            r(b.left + 10.0, b.top, width, b.bottom - b.top),
                            &d.small,
                            mix(c.muted, c.ink, hover),
                        );
                    }
                }
            }
        }
        tl.zoom(R::default(), 1.0);
        tl.opacity(1.0);
        if top {
            // The same line as in the sidebar, between two tabs.
            let places = self.row_places();
            let loose = |row: Row| matches!(row, Row::Tab(i) if !self.tabs[i].kept);
            if let Some(i) = places.iter().position(|x| loose(x.0)).filter(|i| *i > 0) {
                tl.fill(r(places[i].1.left - 2.5, 12.0, 1.0, 20.0), 0.0, c.muted);
            }
        }
        if let Some(at) = self.drop_at {
            let at = self.drop_place(at).mark.clamp(list.start, list.start + list.len - 2.0);
            let mark = if top {
                r(at - 1.0, 8.0, 3.0, 28.0)
            } else {
                r(side.left + GAP, at - 1.0, side.right - side.left - 2.0 * GAP, 3.0)
            };
            tl.fill(mark, 1.5, c.accent);
        }
        tl.clip(None);
    }
    fn paint_tab(&self, tl: &Canvas, c: &Theme, i: usize, a: R, appear: f32, tab_icon: &impl Fn(usize, f32, f32)) {
        let (m, d, o) = (&self.motion, &self.d, &self.tabs[i]);
        let z = Zone::Tab(o.id);
        let highlighted = [z, Zone::CloseTab(o.id), Zone::Sound(o.id)].contains(&self.hover);
        let hover = m.switch(Key::Hover(z), highlighted, SMOOTH);
        let active = m.switch(Key::On(z), o.id == self.active, SMOOTH);
        let press = m.switch(Key::Press(z), self.pressed == z, QUICK);
        let chosen = self.selection.contains(&o.id);
        let (width, height, middle) = (a.right - a.left, a.bottom - a.top, (a.left + a.right) / 2.0);
        tl.opacity(appear);
        tl.zoom(a, 1.0 - (5.0 / width.max(1.0)).min(0.08) * press);
        tl.fill(a, 8.0, fade(c.surface, if chosen { 1.0 } else { hover * (1.0 - active) }));
        tl.fill(a, 8.0, fade(c.raised, active));
        if chosen {
            tl.fill(r(a.left, a.top + 8.0, 3.0, height - 16.0), 1.5, c.accent);
        }
        if self.contrast.is_some() {
            tl.outline(a, 8.0, if o.id == self.active { 2.0 } else { 1.0 }, fade(c.accent, active.max(hover)));
        }
        let mut buttons = vec![];
        if !self.collapsed() {
            self.tab_buttons(&mut buttons, o, a, 4.0);
        }
        let narrow = self.collapsed() || width < 60.0;
        tab_icon(i, if narrow { middle - 8.0 } else { a.left + 12.0 }, a.top + height / 2.0 - 8.0);
        if !narrow {
            let close =
                (o.id == self.active || highlighted) && buttons.iter().any(|b| matches!(b.0, Zone::CloseTab(_)));
            let sound = buttons.iter().any(|b| matches!(b.0, Zone::Sound(_)));
            let end = if close { 36.0 } else { 10.0 } + if sound { 30.0 } else { 0.0 };
            let ink = if o.state == TabState::Awake || o.is_home() { c.ink } else { c.muted };
            tl.text(&o.name(), r(a.left + 40.0, a.top, (width - 40.0 - end).max(1.0), height), &d.text, ink);
        }
        for (z, b) in buttons {
            let over = m.switch(Key::Hover(z), self.hover == z, SMOOTH);
            let press = m.switch(Key::Press(z), self.pressed == z, QUICK);
            let close = matches!(z, Zone::CloseTab(_));
            tl.opacity(appear * if close { active.max(hover) } else { 1.0 });
            tl.zoom(b, 1.0 - 0.12 * press);
            tl.fill(b, 6.0, fade(c.base, over));
            let glyph = if o.muted { "\u{E74F}" } else { "\u{E767}" };
            tl.text(if close { "\u{E8BB}" } else { glyph }, b, if close { &d.tiny } else { &d.icon }, c.ink);
        }
    }
    fn paint_folder(&self, tl: &Canvas, c: &Theme, i: usize, a: R, appear: f32) {
        let (m, d, f) = (&self.motion, &self.d, &self.folders[i]);
        let z = Zone::Folder(f.id);
        let hover = m.switch(Key::Hover(z), self.hover == z, SMOOTH);
        let press = m.switch(Key::Press(z), self.pressed == z, QUICK);
        let (width, height, middle) = (a.right - a.left, a.bottom - a.top, (a.left + a.right) / 2.0);
        tl.opacity(appear);
        tl.zoom(a, 1.0 - (5.0 / width.max(1.0)).min(0.08) * press);
        tl.fill(a, 8.0, fade(c.surface, hover));
        if self.contrast.is_some() {
            tl.outline(a, 8.0, 1.0, fade(c.accent, hover));
        }
        let glyph = match f.icon.as_str() {
            "" if !f.feed.is_empty() => "\u{E789}",
            "" if f.closed => "\u{E8B7}",
            "" => "\u{E838}",
            icon => icon,
        };
        let narrow = self.collapsed() || width < 60.0;
        let x = if narrow { middle - 12.0 } else { a.left + 8.0 };
        tl.text(glyph, r(x, a.top, 24.0, height), &d.icon, if f.failed { c.danger } else { c.ink });
        if !narrow {
            tl.text(&f.name, r(a.left + 40.0, a.top, (width - 68.0).max(1.0), height), &d.text, c.ink);
            let arrow = if f.closed { "\u{E76C}" } else { "\u{E70D}" };
            tl.text(arrow, r(a.right - 32.0, a.top, 24.0, height), &d.tiny, c.muted);
        }
    }
    /// The preview of a link: a title and its buttons over the page.
    pub fn paint_glance(&mut self) {
        let (Some(a), Some(i)) = (self.glance_rect(), self.glance().and_then(|o| self.index_of(o.id))) else { return };
        if self.glance_canvas.is_none() {
            self.glance_canvas = self.d.canvas(self.glance_hwnd, self.dpi, false).ok();
        }
        let (c, d, zones) = (self.theme(), &self.d, self.zones());
        let Some(tl) = &self.glance_canvas else { return };
        let (o, width) = (&self.tabs[i], a.right - a.left);
        tl.begin(c.raised);
        let buttons = zones.iter().filter(|z| matches!(z.0, Zone::CloseGlance | Zone::OpenGlance | Zone::SplitGlance));
        let mut end = width;
        for (z, b) in buttons {
            let b = r(b.left - a.left, b.top - a.top, 36.0, 36.0);
            end = end.min(b.left);
            if self.hover == *z {
                tl.fill(b, 8.0, c.surface);
            }
            let glyph = match z {
                Zone::CloseGlance => "\u{E711}",
                Zone::OpenGlance => "\u{E8A7}",
                _ => SPLIT_GLYPH,
            };
            tl.text(glyph, b, &d.icon, c.ink);
            if self.focus == Some(*z) {
                tl.outline(b, 8.0, 2.0, c.ink);
            }
        }
        let name = o.name();
        let title = (d.measure(&name, &d.bold) + 4.0).min((end - 32.0) * 0.6);
        tl.text(&name, r(16.0, 0.0, title.max(1.0), GLANCE_HEAD), &d.bold, c.ink);
        let address = r(title + 28.0, 0.0, (end - title - 36.0).max(1.0), GLANCE_HEAD);
        tl.text(host(&o.url), address, &d.small, c.muted);
        let height = a.bottom - a.top;
        tl.outline(r(0.0, 0.0, width, height), 8.0, 1.0, if self.contrast.is_some() { c.ink } else { c.surface });
        if !tl.end() {
            self.glance_canvas = None;
        }
    }
}

fn row_height(row: Row) -> f32 {
    if row == Row::Line { LINE } else { ROW }
}
fn home_top(a: R) -> f32 {
    a.top + ((a.bottom - a.top - 260.0) / 2.0).max(8.0)
}
fn grown(a: R, d: f32) -> R {
    R { left: a.left - d, top: a.top - d, right: a.right + d, bottom: a.bottom + d }
}
fn shifted(a: R, y: f32) -> R {
    R { top: a.top + y, bottom: a.bottom + y, ..a }
}

/// What a folder shows: its own favorites, and the first favorite of each folder inside it.
pub(super) fn folder_entries(favorites: &[Favorite], path: &[String]) -> Vec<usize> {
    let mut folders = HashSet::new();
    let inside = favorites.iter().enumerate().filter(|(_, f)| f.folder.starts_with(path));
    inside.filter(|(_, f)| f.folder.get(path.len()).is_none_or(|n| folders.insert(n))).map(|x| x.0).collect()
}
/// Name of an entry listed at a given depth: a favorite, or the folder it stands for.
pub(super) fn entry_name(f: &Favorite, depth: usize) -> &str {
    f.folder.get(depth).map_or_else(|| favorite_name(f), |n| n)
}
pub fn favorite_name(f: &Favorite) -> &str {
    if f.title.trim().is_empty() { host(&f.url) } else { &f.title }
}
fn page_glyph(url: &str) -> &'static str {
    match url {
        HISTORY_URL => "\u{E81C}",
        DOWNLOADS_URL => "\u{E896}",
        FAVORITES_URL => "\u{E734}",
        READING_URL => "\u{E736}",
        LEGAL_URL => "\u{E8A5}",
        PDF_URL => "\u{EA90}",
        WELCOME_URL => "\u{E76E}",
        NEWS_URL => "\u{E789}",
        TASKS_URL => "\u{E9D9}",
        _ => "\u{E713}",
    }
}
