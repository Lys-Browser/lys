//! The interface without a mouse: moving with the keyboard, and what screen readers are told.
use super::{arrange::Row, *};
use crate::keys::*;

/// Distance covered by one arrow key when something is resized.
const STEP: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    Button,
    Tab,
    Edit,
    Text,
    MenuItem,
    ListItem,
    /// A button that is on or off.
    Switch(bool),
    /// A folder, open or not.
    Folder(bool),
    Splitter,
}

/// One element of the interface.
#[derive(Clone)]
pub struct Node {
    pub zone: Zone,
    /// Position in `GROUPS`, or zero in the windows that have a single list.
    pub group: usize,
    pub role: Role,
    pub name: String,
    pub area: R,
    pub focused: bool,
}

/// Parts of the window, in the order of the Tab key. The page comes after the last but one.
pub const GROUPS: [&str; 5] = ["tabs", "toolbar", "favorites_bar", "page_controls", "window_buttons"];
pub(super) const PAGE: usize = 3;

pub(super) fn group_of(z: Zone) -> Option<usize> {
    Some(match z {
        Zone::Menu | Zone::ToggleSidebar | Zone::Settings | Zone::Pinned(_) | Zone::NewTab | Zone::Tab(_) => 0,
        Zone::Folder(_) | Zone::ClearTabs | Zone::Space(_) | Zone::Edge => 0,
        Zone::Back | Zone::Forward | Zone::Reload | Zone::Address | Zone::Site | Zone::Logins | Zone::Shield => 1,
        Zone::Zoom | Zone::Float => 1,
        Zone::Star | Zone::Install | Zone::Extension(_) | Zone::MoreExtensions | Zone::Downloads => 1,
        Zone::Split | Zone::OpenInMain | Zone::Tool(_) | Zone::PlayerMenu => 1,
        Zone::WebPanel(_) | Zone::Player | Zone::PlayerKey(_) => 0,
        Zone::AsideReload | Zone::AsideOpen | Zone::AsideClose | Zone::AsideEdge | Zone::Unlock => PAGE,
        Zone::StripButton | Zone::StripClose | Zone::CountMore | Zone::CountNo | Zone::CountYes => PAGE,
        Zone::Favorite(_) | Zone::MoreFavorites => 2,
        Zone::HomeSearch | Zone::HomeTile(_) | Zone::AddTile | Zone::CustomizeHome | Zone::Local(_) => PAGE,
        Zone::Pane(_) | Zone::Splitter(_) => PAGE,
        Zone::CloseGlance | Zone::OpenGlance | Zone::SplitGlance => PAGE,
        Zone::Minimize | Zone::Maximize | Zone::Close => 4,
        // Reached with the keys of their tab.
        Zone::CloseTab(_) | Zone::Sound(_) | Zone::SpaceName | Zone::Nothing => return None,
        Zone::PopoverItem(_) | Zone::Suggestion(_) => return None,
    })
}
/// Elements that the Tab key crosses in one step, and the arrows one by one.
fn list_of(z: Zone) -> u8 {
    match z {
        Zone::Pinned(_) => 1,
        Zone::Tab(_) | Zone::Folder(_) => 2,
        Zone::Space(_) => 3,
        Zone::Favorite(_) | Zone::MoreFavorites => 4,
        Zone::HomeTile(_) | Zone::AddTile => 5,
        Zone::WebPanel(_) => 6,
        _ => 0,
    }
}

impl App {
    /// What the keyboard can reach, in order.
    fn stops(&self) -> Vec<Zone> {
        let zones: Vec<_> = self.all_zones().into_iter().map(|z| z.0).collect();
        let mut v = vec![];
        for group in 0..GROUPS.len() {
            let mut part: Vec<_> = zones.iter().copied().filter(|z| group_of(*z) == Some(group)).collect();
            if group == 0 {
                // Rows out of sight can be reached too.
                part.retain(|z| list_of(*z) != 2 && *z != Zone::ClearTabs);
                let mut rows: Vec<_> = self.rows().into_iter().map(|(row, _)| self.row_zone(row)).collect();
                if self.zone_rect(Zone::ClearTabs).is_none() {
                    rows.retain(|z| *z != Zone::ClearTabs);
                }
                let at = part.iter().position(|z| *z == Zone::NewTab).unwrap_or(part.len());
                if !self.small {
                    part.splice(at..at, rows);
                }
                let order = |z: &Zone| match z {
                    Zone::Menu => 0,
                    Zone::ToggleSidebar => 1,
                    Zone::Space(_) if self.tabs_on_top() => 2,
                    Zone::Pinned(_) => 3,
                    Zone::Player | Zone::PlayerKey(_) => 5,
                    Zone::WebPanel(_) => 6,
                    Zone::Space(_) => 7,
                    Zone::Settings => 8,
                    Zone::Edge => 9,
                    _ => 4,
                };
                part.sort_by_key(order);
                if self.collapsed() {
                    part.retain(|z| *z != Zone::Edge);
                }
            }
            if group == 1 {
                // Row by row, then from left to right. The connection comes before the address it is in.
                let place = |z: &Zone| {
                    let a = self.zone_rect(*z).unwrap_or_default();
                    let inset = if *z == Zone::Address { 3.0 } else { 0.0 };
                    (((a.top + a.bottom) / 2.0) as i32 / 8, (a.left + inset) as i32)
                };
                part.sort_by_cached_key(place);
            }
            v.extend(part);
        }
        v
    }
    fn row_zone(&self, row: Row) -> Zone {
        match row {
            Row::Tab(i) => Zone::Tab(self.tabs[i].id),
            Row::Folder(i) => Zone::Folder(self.folders[i].id),
            Row::Line => Zone::ClearTabs,
        }
    }
    /// Gives the keyboard to a part of the interface.
    pub fn focus_zone(&mut self, z: Zone) {
        match z {
            Zone::Tab(id) => self.scroll_to(id),
            Zone::Folder(id) => self.scroll_to_folder(id),
            _ => {}
        }
        self.reveal(z);
        self.focus = Some(z);
        self.focus_window();
        self.invalidate();
        let over = matches!(z, Zone::CloseGlance | Zone::OpenGlance | Zone::SplitGlance);
        window::announce(if over { self.glance_hwnd } else { self.hwnd });
    }
    /// Gives the keyboard back to the page.
    pub(super) fn focus_page(&mut self) {
        self.focus = None;
        self.invalidate();
        match self.glance().or(self.active_tab()).and_then(Tab::page) {
            Some(p) => p.focus(),
            None => self.focus_window(),
        }
    }
    /// Enters a list on the element in use.
    fn entry_of(&self, stops: &[Zone], z: Zone) -> Zone {
        let in_use = match list_of(z) {
            1 => Zone::Pinned(self.active),
            2 => Zone::Tab(self.active),
            3 => Zone::Space(self.current_space),
            _ => return z,
        };
        if stops.contains(&in_use) { in_use } else { z }
    }
    /// What the Tab key goes through, a list counting once. `None` is the page.
    fn tab_stops(&self) -> Vec<Option<Vec<Zone>>> {
        let mut v: Vec<Option<Vec<Zone>>> = vec![];
        let mut page = self.active_tab().and_then(Tab::page).is_some();
        for z in self.stops() {
            if page && group_of(z) > Some(PAGE) {
                v.push(None);
                page = false;
            }
            match v.last_mut() {
                Some(Some(list)) if list_of(z) > 0 && list_of(list[0]) == list_of(z) => list.push(z),
                _ => v.push(Some(vec![z])),
            }
        }
        v
    }
    fn go_to_stop(&mut self, stop: Option<Vec<Zone>>, forward: bool) {
        match stop {
            Some(list) => self.focus_zone(self.entry_of(&list, list[0])),
            None => {
                self.focus = None;
                self.invalidate();
                if let Some(p) = self.glance().or(self.active_tab()).and_then(Tab::page) {
                    p.enter(forward);
                }
            }
        }
    }
    /// The Tab key.
    fn next_stop(&mut self, forward: bool) {
        let mut v = self.tab_stops();
        let here = |x: &Option<Vec<Zone>>| match (x, self.focus) {
            (Some(list), Some(f)) => list.contains(&f),
            (None, None) => true,
            _ => false,
        };
        // On a new tab, the first element is its search field.
        let of_page = |x: &Option<Vec<Zone>>| x.as_ref().is_some_and(|list| group_of(list[0]) == Some(PAGE));
        let next = match v.iter().position(here) {
            Some(at) if forward => (at + 1) % v.len(),
            Some(at) => (at + v.len() - 1) % v.len(),
            None => v.iter().position(of_page).unwrap_or(0),
        };
        if next < v.len() {
            self.go_to_stop(v.swap_remove(next), forward);
        }
    }
    /// The Tab key went out of the page.
    pub(super) fn page_left(&mut self, id: u64, forward: bool) {
        if self.visible.contains(&id) {
            self.focus = None;
            self.next_stop(forward);
        }
    }
    /// Goes from one part of the window to the next: tabs, address, favorites, page.
    pub(super) fn focus_part(&mut self, d: i32) {
        let stops = self.stops();
        let mut v: Vec<Option<Zone>> = vec![];
        let tabs = [Zone::Tab(self.active), Zone::Pinned(self.active), Zone::NewTab];
        v.extend(tabs.iter().find(|z| stops.contains(z)).map(|z| Some(*z)));
        let address = [Zone::Address, Zone::HomeSearch];
        v.extend(address.iter().find(|z| stops.contains(z)).map(|z| Some(*z)));
        v.extend(stops.iter().find(|z| group_of(**z) == Some(2)).map(|z| Some(*z)));
        if self.active_tab().and_then(Tab::page).is_some() || v.is_empty() {
            v.push(None);
        }
        let part = |z: Zone| group_of(z);
        let at = match self.focus {
            Some(f) => v.iter().position(|z| z.is_some_and(|z| part(z) == part(f))),
            None => v.iter().position(Option::is_none),
        };
        // From an empty tab, the first part is the list of tabs.
        let at = at.unwrap_or(if d > 0 { v.len() - 1 } else { 0 });
        match v[(at as i32 + d).rem_euclid(v.len() as i32) as usize] {
            Some(z) => self.focus_zone(z),
            None => self.focus_page(),
        }
    }
    /// An arrow key inside a list or a group.
    fn neighbour(&mut self, from: Zone, d: i32) {
        let stops = self.stops();
        let list = list_of(from);
        let same = |z: &Zone| if list > 0 { list_of(*z) == list } else { group_of(*z) == group_of(from) };
        let near: Vec<_> = stops.into_iter().filter(same).collect();
        let at = near.iter().position(|z| *z == from).unwrap_or(0) as i32 + d;
        if let Some(z) = usize::try_from(at).ok().and_then(|at| near.get(at)) {
            self.focus_zone(*z);
        }
    }
    /// A key pressed while the interface has the keyboard. Returns whether it was used.
    pub fn focus_key(&mut self, key: u16, ctrl: bool, shift: bool) -> bool {
        let k = KeyCode(key);
        if k == VK_TAB && !ctrl {
            self.next_stop(!shift);
            return true;
        }
        let Some(f) = self.focus else {
            if k == VK_ESCAPE && !self.selection.is_empty() {
                self.clear_selection();
                self.focus_page();
                return true;
            }
            // The preview of a link closes with the page under it still there.
            return k == VK_ESCAPE && self.glance().is_some() && {
                self.close_glance();
                true
            };
        };
        let k = match k {
            VK_LEFT if i18n::is_rtl() => VK_RIGHT,
            VK_RIGHT if i18n::is_rtl() => VK_LEFT,
            k => k,
        };
        let sideways = match k {
            VK_LEFT => -1,
            VK_RIGHT => 1,
            _ => 0,
        };
        let upright = match k {
            VK_UP => -1,
            VK_DOWN => 1,
            _ => 0,
        };
        let arrow = sideways + upright;
        match (f, k) {
            (_, VK_ESCAPE) => {
                self.clear_selection();
                self.focus_page();
            }
            (Zone::Edge, _) if arrow != 0 => {
                self.widen_sidebar(arrow as f32 * STEP);
                window::announce(self.hwnd);
            }
            (Zone::AsideEdge, _) if arrow != 0 => {
                self.widen_aside(arrow as f32 * STEP);
                window::announce(self.hwnd);
            }
            (Zone::Splitter(i), _) if arrow != 0 => self.nudge_splitter(i, arrow as f32 * STEP),
            (Zone::Tab(id), _) if ctrl && k == VK_SPACE => self.choose_tab(id, false),
            (Zone::Tab(id), _) if shift && arrow != 0 => {
                if self.selection.is_empty() {
                    self.selection.insert(id);
                    self.anchor = id;
                }
                self.neighbour(f, arrow);
                if let Some(Zone::Tab(id)) = self.focus {
                    self.choose_tab(id, true);
                }
            }
            // Left closes an open folder, or goes up to the folder of a tab.
            (Zone::Folder(id), _) if sideways != 0 && !self.tabs_on_top() => {
                let closed = self.folder(id).is_some_and(|f| f.closed);
                let parent = self.folder(id).map_or(0, |f| f.parent);
                match (sideways, closed) {
                    (1, true) | (-1, false) => self.toggle_folder(id),
                    (1, false) => self.neighbour(f, 1),
                    _ if parent != 0 => self.focus_zone(Zone::Folder(parent)),
                    _ => {}
                }
                window::announce(self.hwnd);
            }
            (Zone::Tab(id), VK_LEFT) if !self.tabs_on_top() => {
                let folder = self.index_of(id).map_or(0, |i| self.tabs[i].folder);
                if folder != 0 {
                    self.focus_zone(Zone::Folder(folder));
                }
            }
            (Zone::Tab(id) | Zone::Pinned(id), VK_F2) => self.open_editor(BarMode::RenameTab(id)),
            (Zone::HomeTile(i), VK_F2) => self.open_editor(BarMode::RenameTile(i)),
            (Zone::HomeTile(i), VK_DELETE) => post(Event::Action(Action::RemoveTile(i))),
            (Zone::Folder(id), VK_F2) => self.open_editor(BarMode::RenameFolder(id)),
            (Zone::Tab(id) | Zone::Pinned(id), VK_DELETE) => {
                self.neighbour(f, 1);
                if self.focus == Some(f) {
                    self.neighbour(f, -1);
                }
                let next = self.focus;
                let group = self.targets(id);
                self.close_tabs(group);
                let stays = next.filter(|z| *z != f && self.stops().contains(z));
                self.focus_zone(stays.unwrap_or(Zone::NewTab));
            }
            (_, VK_HOME | VK_END) => {
                let d = if k == VK_HOME { -1 } else { 1 };
                for _ in 0..self.tabs.len() + self.folders.len() + 20 {
                    let before = self.focus;
                    self.neighbour(before.unwrap_or(f), d);
                    if self.focus == before {
                        break;
                    }
                }
            }
            _ if arrow != 0 => self.neighbour(f, arrow),
            _ => return false,
        }
        true
    }

    /// What pressing a part of the interface does. The buttons of the window are handled by the window itself.
    pub fn action_of(&self, z: Zone) -> Option<Action> {
        Some(match z {
            Zone::ToggleSidebar => Action::ToggleSidebar,
            Zone::Unlock => Action::Unlock,
            Zone::StripButton if matches!(self.strip(), Some(Strip::Update(_))) => Action::Update,
            Zone::StripClose if matches!(self.strip(), Some(Strip::Update(_))) => Action::CloseUpdate,
            Zone::StripButton => Action::ChooseDefault,
            Zone::StripClose => Action::CloseDefault,
            Zone::CountYes => Action::Count(true),
            Zone::CountNo => Action::Count(false),
            Zone::CountMore => Action::ShowSetting("count"),
            Zone::Tool(i) => ui::TOOLS[i].3,
            Zone::WebPanel(i) => Action::TogglePanel(i),
            Zone::AsideReload => Action::ReloadAside,
            Zone::AsideOpen => Action::AsideToTab,
            Zone::AsideClose => Action::CloseAside,
            Zone::Player => Action::ShowPlayer,
            Zone::PlayerKey(k) => Action::Player(k),
            Zone::PlayerMenu => Action::TogglePopover(PopoverKind::Player),
            Zone::Settings => Action::OpenSettings,
            Zone::Back => Action::Back,
            Zone::Forward => Action::Forward,
            Zone::Reload => Action::Reload,
            Zone::Address => Action::FocusAddress,
            Zone::HomeSearch => Action::FocusSearch,
            Zone::Star => Action::ToggleFavorite,
            Zone::Site => Action::OpenSitePanel,
            Zone::Logins => Action::OpenLogins,
            Zone::Zoom => Action::TogglePopover(PopoverKind::Zoom),
            Zone::Float => Action::Tool(Tool::Float),
            Zone::Install => Action::GetExtension,
            Zone::Extension(i) => Action::OpenExtension(i),
            Zone::MoreExtensions => Action::TogglePopover(PopoverKind::Extensions),
            Zone::Favorite(i) => Action::OpenFavorite(i),
            Zone::HomeTile(i) => Action::OpenTile(i),
            Zone::AddTile => Action::AddTile,
            Zone::CustomizeHome => Action::CustomizeHome,
            Zone::Local(i) => ui::LOCAL_TOOLS[i].2,
            Zone::Menu => Action::TogglePopover(PopoverKind::Menu),
            Zone::Downloads => Action::TogglePopover(PopoverKind::Downloads),
            Zone::Split => Action::TogglePopover(PopoverKind::Split),
            Zone::MoreFavorites => Action::TogglePopover(PopoverKind::Favorites),
            Zone::Shield => Action::TogglePopover(PopoverKind::Shield),
            Zone::NewTab => Action::NewTab,
            Zone::CloseTab(i) => Action::CloseTab(i),
            Zone::Sound(i) => Action::ToggleMute(i),
            Zone::Space(i) => Action::SwitchSpace(i),
            Zone::Folder(id) => Action::ToggleFolder(id),
            Zone::ClearTabs => Action::CloseUnpinned,
            Zone::Pane(_) if self.glance().is_some() => Action::CloseGlance,
            Zone::Pane(id) => Action::Select(id),
            Zone::CloseGlance => Action::CloseGlance,
            Zone::OpenGlance => Action::OpenGlance,
            Zone::SplitGlance => Action::SplitGlance,
            Zone::OpenInMain => Action::OpenInMain,
            // Tabs are selected as soon as the button is down.
            Zone::Tab(_) | Zone::Pinned(_) | Zone::Splitter(_) | Zone::Edge | Zone::SpaceName => return None,
            Zone::AsideEdge => return None,
            Zone::Minimize | Zone::Maximize | Zone::Close | Zone::Nothing => return None,
            Zone::PopoverItem(_) | Zone::Suggestion(_) => return None,
        })
    }

    // Screen readers
    /// Elements of one of the windows.
    pub fn nodes(&self, h: Handle) -> Vec<Node> {
        if h == self.popover_hwnd {
            return self.popover_nodes();
        }
        if h == self.bar_hwnd {
            return self.bar_nodes();
        }
        let over = |z: &Zone| matches!(z, Zone::CloseGlance | Zone::OpenGlance | Zone::SplitGlance);
        let glance = h == self.glance_hwnd;
        let zones = self.all_zones();
        let origin = self.glance_rect().filter(|_| glance).map_or((0.0, 0.0), |a| (a.left, a.top));
        let node = |z: Zone| {
            let a = zones.iter().find(|x| x.0 == z).map(|x| x.1).unwrap_or_default();
            let (w, h) = (a.right - a.left, a.bottom - a.top);
            Node {
                zone: z,
                group: group_of(z).unwrap_or(0),
                role: self.role_of(z),
                name: self.name_of(z),
                area: r(a.left - origin.0, a.top - origin.1, w, h),
                focused: self.focus == Some(z),
            }
        };
        self.stops().into_iter().filter(|z| over(z) == glance).map(node).collect()
    }
    fn role_of(&self, z: Zone) -> Role {
        match z {
            Zone::Tab(_) | Zone::Pinned(_) => Role::Tab,
            Zone::Folder(id) => Role::Folder(self.folder(id).is_some_and(|f| !f.closed)),
            Zone::Address | Zone::HomeSearch => Role::Edit,
            Zone::Star => Role::Switch(self.active_tab().is_some_and(|o| self.favorite_index(&o.url).is_some())),
            Zone::Space(i) => Role::Switch(i == self.current_space),
            Zone::WebPanel(i) => Role::Switch(self.is_panel_shown(i)),
            Zone::Edge | Zone::AsideEdge | Zone::Splitter(_) => Role::Splitter,
            _ => Role::Button,
        }
    }
    /// Whether a tab is shown, or chosen with others.
    pub fn is_selected(&self, z: Zone) -> bool {
        matches!(z, Zone::Tab(id) | Zone::Pinned(id) if id == self.active || self.selection.contains(&id))
    }
    fn tab_name(&self, id: u64) -> String {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]) else { return String::new() };
        let mut s = o.name();
        let mut add = |text: &str| s = format!("{s}, {}", t(text));
        if o.pinned {
            add("essential_tab");
        }
        if o.kept {
            add("pinned_tab");
        }
        if o.split != 0 {
            add("split_view");
        }
        if o.audio && !o.muted {
            add("plays_sound");
        }
        if o.state != TabState::Awake && !o.is_home() {
            add("asleep_tab");
        }
        s
    }
    fn name_of(&self, z: Zone) -> String {
        let loading = self.active_tab().is_some_and(|o| o.loading);
        t(match z {
            Zone::Menu => "menu",
            Zone::ToggleSidebar => "toggle_sidebar",
            Zone::Unlock => "space_unlock",
            Zone::StripButton => self.strip().and_then(Strip::button).unwrap_or_default(),
            Zone::StripClose => "close",
            Zone::CountYes => "count_yes",
            Zone::CountNo => "count_no",
            Zone::CountMore => "count_more",
            Zone::Tool(i) => ui::TOOLS[i].2,
            Zone::WebPanel(i) => return self.data.settings.panels.get(i).map_or(String::new(), |p| p.name.clone()),
            Zone::AsideReload => "reload_panel",
            Zone::AsideOpen => "open_in_new_tab",
            Zone::AsideClose => "close_panel",
            Zone::AsideEdge => "panel_width",
            Zone::Player | Zone::PlayerMenu => {
                let title = self.playing().map(|o| {
                    let title = o.player.as_ref().map_or("", |p| p.title.as_str());
                    if title.is_empty() { o.name() } else { title.to_string() }
                });
                return format!("{}, {}", t("player"), title.unwrap_or_default());
            }
            Zone::PlayerKey(k) => match k {
                PlayerKey::Previous => "player_previous",
                PlayerKey::Toggle => "player_toggle",
                PlayerKey::Next => "player_next",
                PlayerKey::Dismiss => "player_dismiss",
            },
            Zone::Settings => "settings",
            Zone::Back => "go_back",
            Zone::Forward => "go_forward",
            Zone::Reload => {
                if loading {
                    "stop_loading"
                } else {
                    "reload"
                }
            }
            Zone::Address => {
                let url = self.active_tab().filter(|o| !o.is_app_page()).map_or("", |o| display_url(&o.url));
                return format!("{} {url}", t("address")).trim().into();
            }
            Zone::HomeSearch => "search_placeholder",
            Zone::AddTile => "add_site",
            Zone::CustomizeHome => "customize_home",
            Zone::Local(i) => ui::LOCAL_TOOLS[i].1,
            Zone::Site => {
                return self.active_tab().map_or(String::new(), |o| self.connection(o).text());
            }
            Zone::Logins => "passwords_title",
            Zone::Zoom => {
                let zoom = self.active_tab().map_or(1.0, |o| o.zoom);
                return format!("{}, {} %", t("zoom"), (zoom * 100.0).round());
            }
            Zone::Float => "float_video",
            Zone::Shield => "blocker",
            Zone::Star => "add_favorite",
            Zone::Install => return self.install_label(),
            Zone::Extension(i) => return self.data.extensions.get(i).map_or(String::new(), |x| x.name.clone()),
            Zone::MoreExtensions => "extensions",
            Zone::Downloads => "downloads",
            Zone::Split => "split_view",
            Zone::OpenInMain => "open_in_main",
            Zone::Minimize => "minimize",
            Zone::Maximize => "maximize",
            Zone::Close => "close",
            Zone::Favorite(i) => {
                return self.favorites().get(i).map_or(String::new(), |f| ui::entry_name(f, 0).into());
            }
            Zone::MoreFavorites => "all_favorites",
            Zone::HomeTile(i) => return self.tiles.get(i).map_or(String::new(), |f| ui::favorite_name(f).into()),
            Zone::Pinned(id) | Zone::Tab(id) => return self.tab_name(id),
            Zone::Folder(id) => {
                let Some(f) = self.folder(id) else { return String::new() };
                let kind = if f.feed.is_empty() { "folder" } else { "live_folder" };
                let name = format!("{}, {}", f.name, t(kind));
                return if f.failed { format!("{name}, {}", t("feed_failed")) } else { name };
            }
            Zone::NewTab => "new_tab",
            Zone::ClearTabs => "close_unpinned",
            Zone::Space(i) => return self.data.spaces.get(i).map_or(String::new(), |e| e.name.clone()),
            Zone::Edge => "sidebar_width",
            Zone::Splitter(_) => "split_size",
            Zone::Pane(id) => return self.tab_name(id),
            Zone::CloseGlance => "close_glance",
            Zone::OpenGlance => "open_in_new_tab",
            Zone::SplitGlance => "open_beside",
            _ => return String::new(),
        })
    }
    /// A screen reader presses an element. Returns what the window has to do itself.
    pub fn press_node(&mut self, h: Handle, z: Zone) -> Option<Zone> {
        if h == self.popover_hwnd || h == self.bar_hwnd {
            self.press_entry(z);
            return None;
        }
        match (z, self.action_of(z)) {
            (Zone::Tab(id) | Zone::Pinned(id), _) => self.select(id),
            (_, Some(a)) => self.run(a),
            _ => return Some(z),
        }
        None
    }
}
