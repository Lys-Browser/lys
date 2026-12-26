//! The card shown when the mouse rests on a tab, and the list of Ctrl+Tab.
use super::*;

const WIDTH: f32 = 320.0;
const TEXT: f32 = 52.0;
/// Height of a line about what the tab uses.
const FACT: f32 = 24.0;
const MAX_PICTURE: f32 = 190.0;
/// Width of the pictures kept in memory, sharp enough for large screens.
pub const PICTURE_WIDTH: u32 = 480;
/// A page is not photographed again before this time.
const FRESH: Duration = Duration::from_secs(2);

pub(super) struct Preview {
    tab: u64,
    shown: bool,
}

pub(super) struct RecentTabs {
    /// Last used first.
    tabs: Vec<u64>,
    at: usize,
}

impl App {
    /// Follows the mouse over the tab list.
    pub fn set_hover(&mut self, z: Zone) {
        if self.hover == z {
            return;
        }
        let tab = |z| match z {
            Zone::Tab(id) | Zone::Pinned(id) | Zone::CloseTab(id) | Zone::Sound(id) => Some(id),
            _ => None,
        };
        let (before, now) = (tab(self.hover), tab(z));
        self.hover = z;
        self.invalidate();
        if before == now {
            return;
        }
        let busy = self.drag.is_some() || self.bar.open || self.popover.is_any_open();
        let wanted = now.filter(|_| self.data.settings.tab_previews && !busy);
        if now.is_some() && self.data.settings.tab_previews && !privacy::savers(&self.data.settings).1 {
            self.take_pictures();
        }
        match wanted {
            // Moving along the list, the next card shows at once.
            Some(id) if self.preview.as_ref().is_some_and(|p| p.shown) => self.show_preview(id),
            Some(tab) => {
                self.preview = Some(Preview { tab, shown: false });
                window::set_timer(self.hwnd, window::PREVIEW_TIMER, 450);
            }
            None => self.hide_preview(),
        }
    }
    /// Pictures of the pages on screen, ready for when they are hidden.
    fn take_pictures(&mut self) {
        for id in self.visible.clone() {
            let Some(o) = self.tab_mut(id).filter(|o| o.is_site() && !o.loading) else { continue };
            if o.preview_time.is_some_and(|at| at.elapsed() < FRESH) {
                continue;
            }
            o.preview_time = Some(Instant::now());
            if let Some(p) = &o.page {
                let behind = p.backdrop();
                p.capture(move |picture| window::shrink_picture(id, picture, behind));
            }
        }
    }
    pub(super) fn preview_taken(&mut self, id: u64, picture: Vec<u8>) {
        if let Some(o) = self.tab_mut(id) {
            o.preview = Some(Rc::new(picture));
        }
    }
    pub fn hide_preview(&mut self) {
        if let Some(p) = self.preview.take() {
            window::stop_timer(self.hwnd, window::PREVIEW_TIMER);
            if p.shown {
                window::hide(self.preview_hwnd);
            }
        }
    }
    /// The mouse stayed on the tab.
    pub fn preview_due(&mut self) {
        window::stop_timer(self.hwnd, window::PREVIEW_TIMER);
        if let Some(id) = self.preview.as_ref().filter(|p| !p.shown).map(|p| p.tab) {
            self.show_preview(id);
        }
    }
    fn show_preview(&mut self, id: u64) {
        self.place_preview(id);
        self.measure();
    }
    /// The memory of the tab is known.
    pub(super) fn refresh_preview(&mut self) {
        if let Some(id) = self.preview.as_ref().filter(|p| p.shown).map(|p| p.tab) {
            self.place_preview(id);
        }
    }
    /// The page of a visible tab needs no picture.
    fn picture_of(&self, o: &Tab) -> Option<Rc<Vec<u8>>> {
        o.preview.clone().filter(|_| !self.visible.contains(&o.id))
    }
    fn place_preview(&mut self, id: u64) {
        let place = self.zone_rect(Zone::Tab(id)).or_else(|| self.zone_rect(Zone::Pinned(id)));
        let (Some(a), Some(i)) = (place, self.index_of(id)) else { return self.hide_preview() };
        self.preview = Some(Preview { tab: id, shown: true });
        let o = &self.tabs[i];
        let h =
            TEXT + self.facts(o).len() as f32 * FACT + self.picture_of(o).map_or(0.0, |_| self.picture_height()) + 8.0;
        let (width, height) = self.size();
        let side = self.frame(true).side.unwrap_or_default();
        let (x, y) = if self.tabs_on_top() {
            (a.left.min(width - WIDTH - 8.0).max(8.0), a.bottom + 6.0)
        } else {
            let x = if self.is_on_right() { side.left - WIDTH - 2.0 } else { side.right + 2.0 };
            (x, a.top.min(height - h - 8.0).max(8.0))
        };
        self.preview_canvas = None;
        window::place_preview(self, r(x, y, WIDTH, h));
        window::show_quietly(self.preview_hwnd);
    }
    /// Pages have the shape of the window.
    fn picture_height(&self) -> f32 {
        let a = self.page_rect();
        (WIDTH * (a.bottom - a.top) / (a.right - a.left)).min(MAX_PICTURE)
    }
    pub fn paint_preview(&mut self) {
        if self.preview_canvas.is_none() {
            self.preview_canvas = self.d.canvas(self.preview_hwnd, self.dpi, false).ok();
        }
        let Some(i) = self.preview.as_ref().and_then(|p| self.index_of(p.tab)) else { return };
        let (c, d, o) = (self.theme(), &self.d, &self.tabs[i]);
        let Some(tl) = &self.preview_canvas else { return };
        tl.begin(c.raised);
        let detail = if o.is_site() { host(&o.url) } else { "" };
        tl.text(&o.name(), r(14.0, 8.0, WIDTH - 28.0, 22.0), &d.bold, c.ink);
        tl.text(detail, r(14.0, 28.0, WIDTH - 28.0, 20.0), &d.small, c.muted);
        let mut y = TEXT;
        for f in self.facts(o) {
            tl.text(f.icon, r(10.0, y, 24.0, FACT), &d.icon, if f.strong { c.danger } else { c.muted });
            tl.text(&f.text, r(38.0, y, WIDTH - 52.0, FACT), &d.small, c.ink);
            y += FACT;
        }
        let y = y + 8.0;
        let picture = self.picture_of(o).and_then(|p| d.image(tl, &p).ok());
        if let Some(b) = picture {
            // The bottom is cut when the page is taller than the card.
            let (width, height) = b.size();
            let area = r(0.0, y, WIDTH, self.picture_height());
            tl.clip(Some(area));
            tl.image(&b, r(0.0, y, WIDTH, WIDTH * height / width.max(1.0)), 1.0);
            tl.clip(None);
        }
        if self.contrast.is_some() {
            tl.frame(c.ink);
        }
        if !tl.end() {
            self.preview_canvas = None;
        }
    }

    // Ctrl+Tab
    pub(super) fn recent_ids(&self) -> &[u64] {
        self.recent_tabs.as_ref().map_or(&[], |r| &r.tabs)
    }
    /// Moves in the list, which closes when Ctrl is released.
    pub(super) fn cycle_recent(&mut self, d: i32) {
        if self.recent_tabs.is_none() {
            let order = self.tab_order();
            let mut tabs: Vec<_> = self.usage.iter().copied().filter(|id| order.contains(id)).collect();
            tabs.extend(order.into_iter().filter(|id| !self.usage.contains(id)));
            if tabs.len() < 2 {
                return;
            }
            let at = tabs.iter().position(|id| *id == self.active);
            // Without an active tab, the first one is the last used.
            let at = at.unwrap_or(if d > 0 { tabs.len() - 1 } else { 0 });
            tabs.truncate(12);
            self.close_popover();
            self.recent_tabs = Some(RecentTabs { at: at.min(tabs.len() - 1), tabs });
            self.open_popover(PopoverKind::Recent);
            window::set_timer(self.hwnd, window::RECENT_TIMER, 30);
        }
        if let Some(r) = &mut self.recent_tabs {
            r.at = (r.at as i32 + d).rem_euclid(r.tabs.len() as i32) as usize;
            self.popover.selected = Some(r.at);
            window::repaint(self.popover_hwnd);
            window::announce(self.popover_hwnd);
        }
    }
    /// Shows the chosen tab once Ctrl is no longer held.
    pub fn recent_chosen(&mut self) {
        let chosen = self.recent_tabs.as_ref().map(|r| r.tabs[r.at]);
        window::stop_timer(self.hwnd, window::RECENT_TIMER);
        self.close_popover();
        if let Some(id) = chosen {
            self.select(id);
        }
    }
}
