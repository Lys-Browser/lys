//! What stays beside the page: web panels, the library, and the player of another tab.
use super::{
    frame::{GAP, TOOLBAR},
    *,
};

/// Parent of the pages in the panel, which are not listed with the tabs.
const PANEL: u64 = u64::MAX;
/// They belong to no space, and use the shared accounts.
const NOWHERE: usize = usize::MAX / 2;
pub(super) const ASIDE_HEAD: f32 = 44.0;
const MIN_WIDTH: f32 = 280.0;
const MAX_PANELS: usize = 8;

/// What a page is playing.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(default)]
pub struct Player {
    pub title: String,
    pub artist: String,
    pub paused: bool,
    pub previous: bool,
    pub next: bool,
    /// Whether there is a picture with the sound.
    pub video: bool,
}
impl Default for Player {
    fn default() -> Self {
        Player { title: String::new(), artist: String::new(), paused: true, previous: false, next: false, video: false }
    }
}
/// The side panel of an extension. Closing it ends its page.
pub(super) struct Side {
    pub extension: String,
    /// Runs before the scripts of the page.
    pub script: String,
    /// It only shows with this tab. The others stay beside every tab.
    pub tab: Option<u64>,
    /// Waits for its tab to come back on screen.
    pub waits: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PlayerKey {
    Previous,
    Toggle,
    Next,
    Dismiss,
}

impl App {
    // Panel
    pub(super) fn aside(&self) -> Option<&Tab> {
        self.tabs.iter().find(|o| self.aside != 0 && o.id == self.aside)
    }
    pub(super) fn is_in_panel(&self, id: u64) -> bool {
        self.index_of(id).is_some_and(|i| self.tabs[i].glance_of == Some(PANEL))
    }
    /// On the side away from the tabs.
    pub(super) fn aside_rect(&self) -> Option<R> {
        self.aside()?;
        let a = self.frame(false).page;
        let width = self.data.settings.panel_width.min(a.right - a.left - 260.0).max(180.0);
        Some(if self.is_on_right() { R { right: a.left + width, ..a } } else { R { left: a.right - width, ..a } })
    }
    pub fn resize_aside(&mut self, x: f32) {
        let a = self.frame(false).page;
        let width = if self.is_on_right() { x - a.left } else { a.right - x };
        self.data.settings.panel_width = width.min(a.right - a.left - 260.0).clamp(MIN_WIDTH, 900.0);
        self.data.dirty = true;
        self.data.changed.layout = true;
        self.layout();
        self.invalidate();
    }
    pub(super) fn widen_aside(&mut self, d: f32) {
        let Some(a) = self.aside_rect() else { return };
        self.resize_aside(if self.is_on_right() { a.right + d } else { a.left - d });
    }
    fn show_in_panel(&mut self, url: &str) {
        // Each panel keeps its page, so that a chat is still there when it opens again.
        let known = self.tabs.iter().find(|o| o.glance_of == Some(PANEL) && o.original == url).map(|o| o.id);
        let id = known.unwrap_or_else(|| {
            let id = self.data.next_id;
            self.data.next_id += 1;
            let mut o = Tab::new(SavedTab { id, url: url.into(), space: NOWHERE, ..Default::default() });
            (o.glance_of, o.original) = (Some(PANEL), url.into());
            self.tabs.push(o);
            id
        });
        self.show_panel_page(id);
    }
    pub(super) fn show_panel_page(&mut self, id: u64) {
        let before = std::mem::replace(&mut self.aside, id);
        self.tabs.retain(|o| o.id != before || o.id == id || o.side.is_none());
        self.show_pages();
        self.layout();
        self.focus_aside();
        self.library_sent.clear();
        self.send_list(id);
        self.invalidate();
    }
    pub(super) fn focus_aside(&self) {
        if let Some(p) = self.aside().and_then(Tab::page).filter(|_| window::is_front(self.hwnd)) {
            p.focus();
        }
    }
    pub(super) fn close_aside(&mut self) {
        let id = std::mem::take(&mut self.aside);
        if id != 0 {
            self.tabs.retain(|o| o.id != id || o.side.is_none());
            self.show_pages();
            self.layout();
            self.focus_page();
        }
    }
    /// Ends a page of the panel for good.
    pub(super) fn end_panel_page(&mut self, id: u64) {
        if self.aside == id {
            self.close_aside();
        }
        if let Some(i) = self.index_of(id) {
            self.keep_downloading(i);
            self.tabs.remove(i);
        }
        self.show_pages();
        self.layout();
        self.invalidate();
    }
    pub(super) fn toggle_panel(&mut self, i: usize) {
        let Some(url) = self.data.settings.panels.get(i).map(|p| p.url.clone()) else { return };
        if self.is_panel_shown(i) { self.close_aside() } else { self.show_in_panel(&url) }
    }
    pub(super) fn is_panel_shown(&self, i: usize) -> bool {
        let url = self.data.settings.panels.get(i).map(|p| p.url.as_str());
        self.aside().is_some_and(|o| Some(o.original.as_str()) == url)
    }
    pub(super) fn has_panel(&self, url: &str) -> bool {
        self.data.settings.panels.iter().any(|p| p.url == url)
    }
    /// Keeps a site in the list of panels.
    pub(super) fn add_panel(&mut self, url: String, name: String) -> bool {
        let v = &mut self.data.settings.panels;
        if v.len() >= MAX_PANELS || v.iter().any(|p| p.url == url) {
            return false;
        }
        v.push(WebPanel { url, name });
        self.panels_changed();
        true
    }
    pub(super) fn remove_panel(&mut self, url: &str) {
        self.data.settings.panels.retain(|p| p.url != url);
        let page = self.tabs.iter().find(|o| o.glance_of == Some(PANEL) && o.original == url).map(|o| o.id);
        if let Some(id) = page {
            self.end_panel_page(id);
        }
        self.panels_changed();
    }
    pub(super) fn move_panel(&mut self, url: &str, d: i32) {
        let v = &mut self.data.settings.panels;
        let Some(i) = v.iter().position(|p| p.url == url) else { return };
        let to = (i as i32 + d).clamp(0, v.len() as i32 - 1) as usize;
        let p = v.remove(i);
        v.insert(to, p);
        self.panels_changed();
    }
    fn panels_changed(&mut self) {
        (self.data.dirty, self.data.changed.settings) = (true, true);
        self.scroll_by(0.0);
        self.layout();
        self.invalidate();
        let panels = serde_json::json!(self.data.settings.panels);
        for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
            self.send(o.id, "panels", panels.clone());
        }
    }
    /// Opens the page of a tab as a panel, and closes the tab.
    pub(super) fn tab_to_panel(&mut self, id: u64) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]).filter(|o| o.is_site()) else { return };
        let (url, name, stays) = (o.url.clone(), o.name(), o.pinned || o.kept);
        if self.add_panel(url.clone(), name) {
            if !stays {
                self.close_tab(id);
            }
            self.show_in_panel(&url);
        }
    }
    pub(super) fn aside_to_tab(&mut self) {
        let Some(o) = self.aside().filter(|o| o.is_site()) else { return };
        let (id, url) = (o.id, o.url.clone());
        self.end_panel_page(id);
        self.open_tab(&url);
    }
    pub(super) fn reload_aside(&mut self) {
        let Some(o) = self.aside() else { return };
        match &o.page {
            Some(p) if o.is_site() => unsafe { drop(p.web.Reload()) },
            _ => self.load(o.id),
        }
    }
    pub(super) fn aside_zones(&self, v: &mut Vec<(Zone, R)>) {
        let Some(a) = self.aside_rect() else { return };
        let edge = if self.is_on_right() { a.right } else { a.left - GAP };
        v.push((Zone::AsideEdge, r(edge, a.top, GAP, a.bottom - a.top)));
        let site = self.aside().is_some_and(Tab::is_site);
        let buttons = [Zone::AsideClose, Zone::AsideOpen, Zone::AsideReload];
        for (i, z) in buttons.into_iter().take(if site { 3 } else { 1 }).enumerate() {
            v.push((z, r(a.right - 40.0 - i as f32 * 38.0, a.top + 4.0, 36.0, 36.0)));
        }
    }

    // Side panels of extensions
    pub(super) fn side_of(&self, extension: &str) -> Option<u64> {
        self.aside().filter(|o| o.side.as_ref().is_some_and(|s| s.extension == extension)).map(|o| o.id)
    }
    pub(super) fn open_side(&mut self, url: &str, name: String, side: Side) {
        let active = self.active_tab().map(|o| (o.space, self.profile_of(o)));
        // It has the accounts of the tab.
        let space = active.filter(|(i, p)| self.space_profile(*i) == *p).map_or(NOWHERE, |x| x.0);
        let id = self.data.next_id;
        self.data.next_id += 1;
        let mut o = Tab::new(SavedTab { id, url: url.into(), title: name, space, ..Default::default() });
        (o.glance_of, o.side) = (Some(PANEL), Some(side));
        self.tabs.push(o);
        self.show_panel_page(id);
    }
    /// A side panel leaves the screen with its tab, and comes back with it.
    pub(super) fn follow_side(&mut self) {
        let (active, aside) = (self.active, self.aside);
        if let Some(s) = self.tab_mut(aside).and_then(|o| o.side.as_mut()) {
            if s.tab.is_some_and(|t| t != active) {
                s.waits = true;
                self.aside = 0;
            }
        }
        if self.aside != 0 {
            return;
        }
        for o in &mut self.tabs {
            if let Some(s) = o.side.as_mut().filter(|s| s.waits && s.tab == Some(active)) {
                s.waits = false;
                self.aside = o.id;
            }
        }
    }
    pub(super) fn drop_sides(&mut self, gone: impl Fn(&Side) -> bool) {
        let ids: Vec<_> = self.tabs.iter().filter(|o| o.side.as_ref().is_some_and(&gone)).map(|o| o.id).collect();
        for id in ids {
            self.end_panel_page(id);
        }
    }
    pub(super) fn side_message(&mut self, id: u64, m: &str) {
        if m == "close" {
            self.end_panel_page(id);
        } else if let Some(url) = m.strip_prefix("open").filter(|u| u.starts_with("http")) {
            self.open_tab(url);
        } else if let Some(url) = m.strip_prefix("show") {
            if let Some(id) = self.tabs.iter().find(|o| o.url == url).map(|o| o.id) {
                self.select(id);
            }
        }
    }

    // Library
    pub(super) fn toggle_library(&mut self) {
        if self.aside().is_some_and(|o| o.url == LIBRARY_URL) {
            self.close_aside()
        } else {
            self.show_in_panel(LIBRARY_URL)
        }
    }
    /// Spaces with their tabs, for the library.
    fn library_spaces(&self) -> serde_json::Value {
        let spaces = if self.private { &[][..] } else { &self.data.spaces };
        let tab =
            |o: &Tab| serde_json::json!({ "id": o.id, "title": o.name(), "url": o.url, "active": o.id == self.active });
        let space = |(i, e): (usize, &Space)| {
            let of = |o: &&Tab| o.space == i && !o.pinned && o.glance_of.is_none();
            let locked = self.tabs.iter().filter(of).any(|o| self.is_hidden(o));
            let tabs: Vec<_> = self.tabs.iter().filter(of).filter(|o| !self.is_hidden(o)).map(tab).collect();
            let icon = SPACE_ICONS[e.icon % 10];
            serde_json::json!({ "name": e.name, "icon": icon, "current": i == self.current_space, "locked": locked, "tabs": tabs })
        };
        spaces.iter().enumerate().map(space).collect()
    }
    /// Keeps the open library up to date, without sending it the same thing twice.
    pub(super) fn refresh_library(&mut self) {
        let Some(id) = self.aside().filter(|o| o.url == LIBRARY_URL && o.page.is_some()).map(|o| o.id) else { return };
        let spaces = self.library_spaces();
        let text = spaces.to_string();
        if self.library_sent != text {
            self.library_sent = text;
            self.send(id, "spaces", spaces);
        }
    }

    // Player
    /// The last tab out of sight that has played something.
    pub(super) fn playing(&self) -> Option<&Tab> {
        let heard = |o: &&Tab| o.player.is_some() && !self.visible.contains(&o.id) && !self.is_hidden(o);
        self.tabs.iter().filter(heard).max_by_key(|o| o.played)
    }
    pub(super) fn player_changed(&mut self, id: u64, player: Option<Player>) {
        let Some(o) = self.tab_mut(id) else { return };
        let starts = player.as_ref().is_some_and(|p| !p.paused);
        // Something that never played here, like a paused advert, is not worth a place.
        if o.player.is_none() && !starts {
            return;
        }
        if starts && o.player.as_ref().is_none_or(|p| p.paused) {
            o.played = Some(Instant::now());
        }
        o.player = player;
        self.refresh_popover();
        self.scroll_by(0.0);
    }
    pub(super) fn press_player(&mut self, key: PlayerKey) {
        // Without another tab, the shortcut is for the page on screen.
        let id = self.playing().map_or(self.active, |o| o.id);
        let Some(o) = self.tab_mut(id) else { return };
        let Some(p) = &o.page else { return };
        p.tell(match key {
            PlayerKey::Previous => "lys-previous",
            PlayerKey::Toggle => "lys-toggle",
            PlayerKey::Next => "lys-next",
            PlayerKey::Dismiss => "lys-pause",
        });
        if key == PlayerKey::Dismiss {
            o.player = None;
            self.close_popover();
            self.scroll_by(0.0);
        }
    }
    pub(super) fn show_player(&mut self) {
        let Some(id) = self.playing().map(|o| o.id) else { return };
        if self.is_in_panel(id) { self.show_panel_page(id) } else { self.select(id) }
    }
    /// The player has a card in the open sidebar, and a button everywhere else.
    pub(super) fn has_player_card(&self) -> bool {
        self.has_sidebar() && !self.collapsed() && self.playing().is_some()
    }
    pub(super) fn player_zones(&self, v: &mut Vec<(Zone, R)>, a: R) {
        let Some(p) = self.playing().and_then(|o| o.player.as_ref()) else { return };
        v.push((Zone::Player, a));
        v.push((Zone::PlayerKey(PlayerKey::Dismiss), r(a.right - 32.0, a.top + 4.0, 28.0, 28.0)));
        let keys = [(p.previous, PlayerKey::Previous), (true, PlayerKey::Toggle), (p.next, PlayerKey::Next)];
        let keys: Vec<_> = keys.into_iter().filter(|k| k.0).map(|k| k.1).collect();
        let x = (a.left + a.right) / 2.0 - keys.len() as f32 * 20.0 + 2.0;
        for (i, k) in keys.into_iter().enumerate() {
            v.push((Zone::PlayerKey(k), r(x + i as f32 * 40.0, a.bottom - 38.0, 36.0, 34.0)));
        }
    }
    pub(super) fn player_glyph(&self, key: PlayerKey) -> &'static str {
        let paused = self.playing().and_then(|o| o.player.as_ref()).is_none_or(|p| p.paused);
        match key {
            PlayerKey::Previous => "\u{E892}",
            PlayerKey::Toggle if paused => "\u{E768}",
            PlayerKey::Toggle => "\u{E769}",
            PlayerKey::Next => "\u{E893}",
            PlayerKey::Dismiss => "\u{E8BB}",
        }
    }
    /// Top of the page in the panel, under its title.
    pub(super) fn aside_page(&self) -> Option<R> {
        self.aside_rect().map(|a| R { top: a.top + ASIDE_HEAD.min(TOOLBAR), ..a })
    }
}
