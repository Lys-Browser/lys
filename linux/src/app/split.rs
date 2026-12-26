//! Pages shown together: split views, and a link previewed over its page.
use super::*;

pub(super) const MAX_PANES: usize = 4;
/// Room between two panes.
/// What most phones show.
const PHONE_WIDTH: f32 = 390.0;
const GAP: f32 = 8.0;
pub(super) const GLANCE_HEAD: f32 = 44.0;
/// Smallest share of a pane compared with an even split.
const MIN_SHARE: f32 = 0.35;

/// The first of the two shares it changes, whether its panes are side by side, and where it is.
type Splitter = (usize, bool, R);

impl Split {
    fn share(&self, i: usize) -> f32 {
        if self.sizes[i] > 0.0 { self.sizes[i] } else { 1.0 }
    }
    /// Start and length of `n` parts along one side, from the share number `first`.
    fn parts(&self, from: f32, len: f32, first: usize, n: usize) -> Vec<(f32, f32)> {
        let shares: Vec<_> = (first..first + n).map(|i| self.share(i)).collect();
        let (room, total) = (len - GAP * (n - 1) as f32, shares.iter().sum::<f32>());
        let mut at = from;
        let part = |s: f32| {
            let part = (at, (room * s / total).max(1.0));
            at += part.1 + GAP;
            part
        };
        shares.into_iter().map(part).collect()
    }
    /// Cuts an area into `n` panes.
    fn cut(&self, a: R, n: usize) -> Vec<R> {
        let (w, h) = (a.right - a.left, a.bottom - a.top);
        match self.layout {
            SplitLayout::Stacked => self.parts(a.top, h, 0, n).into_iter().map(|(y, h)| r(a.left, y, w, h)).collect(),
            SplitLayout::Grid if n > 2 => {
                let (x, y) = (self.parts(a.left, w, 0, 2), self.parts(a.top, h, 2, 2));
                let cell = |i: usize, j: usize| r(x[i].0, y[j].0, x[i].1, y[j].1);
                if n == 3 {
                    vec![r(x[0].0, a.top, x[0].1, h), cell(1, 0), cell(1, 1)]
                } else {
                    vec![cell(0, 0), cell(1, 0), cell(0, 1), cell(1, 1)]
                }
            }
            _ => self.parts(a.left, w, 0, n).into_iter().map(|(x, w)| r(x, a.top, w, h)).collect(),
        }
    }
    fn splitters(&self, panes: &[R]) -> Vec<Splitter> {
        let beside = |i: usize, p: R| (i, true, r(p.right, p.top, GAP, p.bottom - p.top));
        let under = |i: usize, p: R| (i, false, r(p.left, p.bottom, p.right - p.left, GAP));
        match (self.layout, panes.len()) {
            (SplitLayout::Stacked, n) => (0..n - 1).map(|i| under(i, panes[i])).collect(),
            (SplitLayout::Grid, 3) => vec![beside(0, panes[0]), under(2, panes[1])],
            (SplitLayout::Grid, 4) => vec![
                beside(0, R { bottom: panes[2].bottom, ..panes[0] }),
                under(2, R { right: panes[1].right, ..panes[0] }),
            ],
            (_, n) => (0..n - 1).map(|i| beside(i, panes[i])).collect(),
        }
    }
}

impl App {
    /// Tabs shown together with this one, in the order of the list. Empty without a split view.
    pub(super) fn split_members(&self, id: u64) -> Vec<u64> {
        let Some(split) = self.index_of(id).map(|i| self.tabs[i].split).filter(|s| *s != 0) else { return vec![] };
        self.tabs.iter().filter(|o| o.split == split).map(|o| o.id).collect()
    }
    pub(super) fn active_split(&self) -> Option<&Split> {
        let split = self.active_tab()?.split;
        self.splits.iter().find(|s| s.id == split)
    }
    /// Area of each tab on screen, the preview of a link left aside.
    pub(super) fn panes(&self, area: R) -> Vec<(u64, R)> {
        match self.active_split() {
            Some(split) if !self.page_fullscreen => {
                let ids = self.split_members(self.active);
                let areas = split.cut(area, ids.len());
                ids.into_iter().zip(areas).collect()
            }
            _ if self.active == 0 => vec![],
            _ if self.active_tab().is_some_and(|o| o.phone) && !self.is_full() => {
                let side = ((area.right - area.left - PHONE_WIDTH) / 2.0).max(0.0).round();
                vec![(self.active, R { left: area.left + side, right: area.right - side, ..area })]
            }
            _ => vec![(self.active, area)],
        }
    }
    pub(super) fn splitters(&self) -> Vec<Splitter> {
        let panes: Vec<_> = self.panes(self.area()).into_iter().map(|p| p.1).collect();
        match self.active_split() {
            Some(split) if panes.len() > 1 => split.splitters(&panes),
            _ => vec![],
        }
    }
    /// The preview opened over the active tab.
    pub(super) fn glance(&self) -> Option<&Tab> {
        self.tabs.iter().find(|o| o.glance_of == Some(self.active))
    }
    pub(super) fn shown_tabs(&self) -> Vec<u64> {
        let mut v: Vec<_> = self.panes(R::default()).into_iter().map(|p| p.0).collect();
        v.extend(self.glance().filter(|_| !self.page_fullscreen).map(|o| o.id));
        v.extend(self.aside().map(|o| o.id));
        v
    }
    pub(super) fn host_of(&self, id: u64) -> Handle {
        if self.is_in_panel(id) {
            return self.aside_hwnd;
        }
        let over = self.index_of(id).is_some_and(|i| self.tabs[i].glance_of.is_some());
        if over { self.glance_hwnd } else { self.page_host }
    }
    /// Shows the pages that belong to the active tab, and hides those that were on screen before.
    pub(super) fn show_pages(&mut self) {
        // The settings page stops waiting for a shortcut when something else comes to the front.
        shortcuts::RECORDING.set(false);
        let shown = self.shown_tabs();
        for id in std::mem::take(&mut self.visible) {
            if let Some(o) = self.tab_mut(id).filter(|o| !shown.contains(&o.id)) {
                o.last_used = Instant::now();
                o.used = store::now();
                if let Some(p) = &o.page {
                    p.visible(false);
                }
            }
        }
        for id in &shown {
            self.wake(*id);
            if let Some(p) = self.index_of(*id).and_then(|i| self.tabs[i].page()) {
                p.visible(true);
            }
        }
        self.visible = shown;
        window::enable(self.page_host, self.glance().is_none());
    }
    /// The user clicked in one of the pages on screen.
    pub(super) fn page_focused(&mut self, id: u64) {
        // The keyboard can be back in the interface by the time this arrives.
        if self.focus.is_some() && window::has_focus(self.hwnd) {
            return;
        }
        self.focus = None;
        // Not while a tab is held: the other selected ones follow it.
        if self.drag.is_none() && !window::has_focus(self.hwnd) {
            self.clear_selection();
        }
        if id != self.active && self.split_members(self.active).contains(&id) {
            self.select(id);
        }
    }

    // Split views
    /// Shows these tabs together, with the layout of a split view that one of them already has.
    pub(super) fn split(&mut self, ids: &[u64]) {
        let mut members: Vec<u64> = vec![];
        for id in ids {
            let group = self.split_members(*id);
            for x in if group.is_empty() { vec![*id] } else { group } {
                if !members.contains(&x) {
                    members.push(x);
                }
            }
        }
        if members.len() < 2 || members.len() > MAX_PANES {
            return;
        }
        let known = members.iter().filter_map(|id| self.index_of(*id)).map(|i| self.tabs[i].split).find(|s| *s != 0);
        let split = known.unwrap_or_else(|| {
            let id = self.data.next_id;
            self.data.next_id += 1;
            self.splits.push(Split { id, ..Default::default() });
            id
        });
        // The tabs come together in the list, right after the first of them. Essentials stay where they are.
        let listed: Vec<_> = members.iter().copied().filter(|id| !self.is_essential(*id)).collect();
        if let Some(i) = listed.first().and_then(|id| self.index_of(*id)) {
            let (kept, folder, space) = (self.tabs[i].kept, self.tabs[i].folder, self.tabs[i].space);
            for pair in listed.windows(2) {
                self.place_tab(pair[1], kept, folder);
                let Some(from) = self.index_of(pair[1]) else { continue };
                let mut o = self.tabs.remove(from);
                o.space = space;
                let at = self.index_of(pair[0]).map_or(from, |i| i + 1);
                self.tabs.insert(at, o);
            }
        }
        for id in &members {
            if let Some(o) = self.tab_mut(*id) {
                o.split = split;
            }
        }
        if let Some(s) = self.splits.iter_mut().find(|s| s.id == split) {
            s.sizes = [1.0; 4];
        }
        self.drop_small_splits();
        self.selection.clear();
        self.data.dirty = true;
    }
    fn is_essential(&self, id: u64) -> bool {
        self.index_of(id).is_some_and(|i| self.tabs[i].pinned)
    }
    /// A split view needs two tabs.
    pub(super) fn drop_small_splits(&mut self) {
        let count = |id| self.tabs.iter().filter(|o| o.split == id).count();
        let gone: Vec<_> = self.splits.iter().map(|s| s.id).filter(|id| count(*id) < 2).collect();
        for o in self.tabs.iter_mut().filter(|o| gone.contains(&o.split)) {
            o.split = 0;
        }
        self.splits.retain(|s| !gone.contains(&s.id));
    }
    pub(super) fn can_split(&self, id: u64) -> bool {
        let members = self.split_members(self.active);
        id != self.active && self.active != 0 && !members.contains(&id) && members.len() < MAX_PANES
    }
    pub(super) fn split_with(&mut self, id: u64) {
        if self.can_split(id) {
            self.split(&[self.active, id]);
            self.select(id);
        }
    }
    pub(super) fn split_selected(&mut self) {
        let Some(first) = self.selection.iter().next().copied() else { return };
        let ids = self.targets(first);
        self.split(&ids);
        self.select(if ids.contains(&self.active) { self.active } else { ids[0] });
    }
    pub(super) fn split_new(&mut self) {
        if self.active == 0 || self.split_members(self.active).len() >= MAX_PANES {
            return;
        }
        let id = self.add_tab(HOME_URL, Some(self.active));
        self.split_with(id);
        self.open_search();
    }
    pub(super) fn arrange_split(&mut self, layout: SplitLayout) {
        let Some(id) = self.active_split().map(|s| s.id) else { return };
        if let Some(s) = self.splits.iter_mut().find(|s| s.id == id) {
            (s.layout, s.sizes) = (layout, [1.0; 4]);
        }
        self.data.dirty = true;
        self.layout();
    }
    /// Takes a tab out of its split view.
    pub(super) fn leave_split(&mut self, id: u64) {
        self.separate(&[id]);
    }
    pub(super) fn unsplit(&mut self, id: u64) {
        self.separate(&self.split_members(id));
    }
    fn separate(&mut self, ids: &[u64]) {
        for o in self.tabs.iter_mut().filter(|o| ids.contains(&o.id)) {
            o.split = 0;
        }
        self.drop_small_splits();
        self.show_pages();
        self.layout();
        self.data.dirty = true;
    }
    /// Moves a splitter to this point of the window.
    pub fn move_splitter(&mut self, i: usize, x: f32, y: f32) {
        let Some((_, beside, _)) = self.splitters().into_iter().find(|s| s.0 == i) else { return };
        let (id, a) = (self.active_split().map_or(0, |s| s.id), self.area());
        let n = self.panes(a).len();
        let Some(s) = self.splits.iter_mut().find(|s| s.id == id) else { return };
        let (from, len, at) = if beside { (a.left, a.right - a.left, x) } else { (a.top, a.bottom - a.top, y) };
        let (first, n) = if s.layout == SplitLayout::Grid && n > 2 { (i, 2) } else { (0, n) };
        let parts = s.parts(from, len, first, n);
        let (start, end) = (parts[i - first].0, parts[i - first + 1]);
        let total = s.share(i) + s.share(i + 1);
        let least = MIN_SHARE * total / 2.0;
        let part = (at - GAP / 2.0 - start) / (end.0 + end.1 - start - GAP).max(1.0) * total;
        s.sizes[i] = part.clamp(least, total - least);
        s.sizes[i + 1] = total - s.sizes[i];
        self.data.dirty = true;
        self.layout();
        self.invalidate();
    }
    /// The same with the keyboard, one step at a time.
    pub(super) fn nudge_splitter(&mut self, i: usize, d: f32) {
        if let Some((_, _, a)) = self.splitters().into_iter().find(|s| s.0 == i) {
            self.move_splitter(i, (a.left + a.right) / 2.0 + d, (a.top + a.bottom) / 2.0 + d);
        }
    }

    // Links
    pub(super) fn open_link(&mut self, from: u64, url: &str, place: LinkPlace) {
        // A page can only lead to another site, never to the pages of Lys or to a file.
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return;
        }
        let Some(source) = self.index_of(from).map(|i| &self.tabs[i]) else { return };
        // A link of the preview opens over or beside the page that the preview covers.
        let parent = source.glance_of.unwrap_or(from);
        if parent != self.active {
            return;
        }
        if place == LinkPlace::Glance {
            self.close_glance();
        }
        let id = self.add_tab(url, Some(parent));
        if place == LinkPlace::Split {
            return if self.can_split(id) { self.split_with(id) } else { self.select(id) };
        }
        if let Some(o) = self.tab_mut(id) {
            o.glance_of = Some(parent);
        }
        self.show_pages();
        self.layout();
    }
    pub(super) fn close_glance(&mut self) {
        let Some(i) = self.glance().and_then(|o| self.index_of(o.id)) else { return };
        self.keep_downloading(i);
        self.tabs.remove(i);
        self.show_pages();
        self.layout();
        if let Some(p) = self.active_tab().and_then(Tab::page).filter(|_| window::is_front(self.hwnd)) {
            p.focus();
        }
        self.invalidate();
    }
    /// Turns the preview into a tab of its own, beside the page or in its place.
    pub(super) fn open_glance(&mut self, beside: bool) {
        let Some(id) = self.glance().map(|o| o.id) else { return };
        let host = self.page_host;
        if let Some(o) = self.tab_mut(id) {
            o.glance_of = None;
            if let Some(p) = &o.page {
                p.set_parent(host);
            }
        }
        if beside && self.can_split(id) { self.split_with(id) } else { self.select(id) }
    }
    pub(super) fn focus_glance(&self) {
        if let Some(p) = self.glance().and_then(Tab::page).filter(|_| window::is_front(self.hwnd)) {
            p.focus();
        }
    }
    pub(super) fn glance_rect(&self) -> Option<R> {
        self.glance()?;
        let a = self.area();
        let (w, h) = (a.right - a.left, a.bottom - a.top);
        let width = (w * 0.88).min(1200.0);
        Some(r(a.left + (w - width) / 2.0, a.top + 16.0, width, (h - 32.0).max(1.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cuts_the_page() {
        let area = r(10.0, 20.0, 808.0, 408.0);
        let size = |a: &R| (a.right - a.left, a.bottom - a.top);
        let mut s = Split { id: 1, ..Default::default() };
        assert_eq!(s.cut(area, 2).iter().map(size).collect::<Vec<_>>(), [(400.0, 408.0); 2]);
        s.layout = SplitLayout::Stacked;
        assert_eq!(s.cut(area, 2).iter().map(size).collect::<Vec<_>>(), [(808.0, 200.0); 2]);
        s.layout = SplitLayout::Grid;
        for n in 2..=4 {
            let panes = s.cut(area, n);
            assert_eq!(panes.len(), n);
            assert!(panes.iter().all(|p| p.left >= area.left && p.right <= area.right && p.bottom <= area.bottom));
            assert_eq!(s.splitters(&panes).len(), if n == 2 { 1 } else { 2 });
        }
        s.sizes = [3.0, 1.0, 1.0, 1.0];
        assert_eq!(size(&s.cut(area, 4)[0]), (600.0, 200.0));
    }
}
