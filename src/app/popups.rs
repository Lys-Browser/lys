//! The address field with its suggestions, and the menus opened by toolbar buttons.
use super::{
    motion::{Key, QUICK, SMOOTH, fade},
    panel::{Install, access_texts},
    split::MAX_PANES,
    ui::{SPLIT_GLYPH, entry_name, favorite_name, folder_entries},
    *,
};
use crate::{calculator, sharing::QrCode, webtools::PageMenu};

/// Height of the text field, the same as the address field it covers.
pub const BAR_HEAD: f32 = 36.0;
const BAR_ROW: f32 = 40.0;
/// Suggestions under the address field.
const BAR_ITEMS: usize = 8;
const POPOVER_WIDTH: f32 = 320.0;
/// Side of an icon in the editor of a tab or folder.
const ICON_CELL: f32 = 36.0;
const ICON_COLUMNS: usize = 8;
/// The first one stands for the usual icon.
const ICONS: [&str; 24] = [
    "", "\u{E734}", "\u{EB51}", "\u{E80F}", "\u{E821}", "\u{E715}", "\u{E787}", "\u{E8F2}", "\u{E7BF}", "\u{E8D6}",
    "\u{E714}", "\u{E722}", "\u{E7FC}", "\u{E82D}", "\u{E7BE}", "\u{E943}", "\u{E774}", "\u{E707}", "\u{E909}",
    "\u{E8C7}", "\u{E7C3}", "\u{E90F}", "\u{E77B}", "\u{E8EC}",
];

pub(super) enum Target {
    Navigate(String),
    Run(Action),
    /// The result of a calculation.
    Copy(String),
    /// A command of the engine, for the menu of a page.
    Engine(i32),
    Call(Box<dyn FnOnce(&mut App)>),
    /// Other entries that take the place of these.
    Inside(Vec<Item>),
    /// The entries that `Inside` replaced, and the one that was chosen.
    Back(Vec<Item>, usize),
    /// Only there to be read.
    Info,
    Separator,
}
pub(super) struct Item {
    pub icon: &'static str,
    title: String,
    detail: String,
    target: Target,
    progress: Option<f32>,
    height: f32,
    /// Drawn instead of the text.
    code: Option<QrCode>,
    /// Extension whose picture replaces the icon.
    extension: Option<String>,
    /// Second line, under the title.
    below: String,
    /// Button at the end of the line, and what it does.
    mark: Option<(Mark, Action)>,
}
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    /// Star of an extension, full when it is in the toolbar.
    Star(bool),
    /// Cross that takes the line off the list.
    Remove,
}
impl Item {
    pub fn new(icon: &'static str, title: String, detail: impl Into<String>, target: Target) -> Self {
        Item {
            icon,
            title,
            detail: detail.into(),
            target,
            progress: None,
            height: BAR_ROW,
            code: None,
            extension: None,
            below: String::new(),
            mark: None,
        }
    }
    pub fn action(icon: &'static str, title: &str, detail: &str, a: Action) -> Self {
        Item::new(icon, t(title), key_names(detail), Target::Run(a))
    }
    pub fn info(icon: &'static str, title: String, detail: impl Into<String>) -> Self {
        Item::new(icon, title, detail, Target::Info)
    }
    pub fn with_progress(self, part: f32) -> Self {
        Item { progress: Some(part), ..self }
    }
    pub fn separator() -> Self {
        Item { height: 11.0, ..Item::new("", String::new(), "", Target::Separator) }
    }
    pub fn code(code: QrCode) -> Self {
        let empty = Item::new("", t("qr_code"), "", Target::Info);
        Item { height: POPOVER_WIDTH - 12.0, code: Some(code), ..empty }
    }
    /// For menus that have many entries.
    pub fn low(self) -> Self {
        Item { height: 32.0, ..self }
    }
    pub fn is_line(&self) -> bool {
        matches!(self.target, Target::Separator)
    }
    fn is_usable(&self) -> bool {
        !matches!(self.target, Target::Info | Target::Separator)
    }
    fn height(&self) -> f32 {
        self.height
    }
}

/// What the text field is for.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum BarMode {
    #[default]
    Address,
    /// Name and icon of a tab, over its row.
    RenameTab(u64),
    RenameFolder(u64),
    /// Address of a new live folder, inside this one.
    Feed(u64),
    /// Address of a site for the new tab page.
    AddTile,
    RenameTile(usize),
    /// Text to look for in the page.
    Find,
}
impl BarMode {
    fn has_icons(self) -> bool {
        matches!(self, BarMode::RenameTab(_) | BarMode::RenameFolder(_))
    }
}

#[derive(Default)]
pub struct CommandBar {
    pub open: bool,
    /// Inside the search field of a new tab, rather than over the address.
    in_page: bool,
    mode: BarMode,
    /// Position in `ICONS`.
    icon: usize,
    items: Vec<Item>,
    selected: usize,
    width: f32,
    /// Text of the field, without the part that Lys added.
    typed: String,
    /// Text of the field with the end that Lys added, and the address it stands for.
    completion: Option<(String, String)>,
    /// Last answer of the search engine.
    suggested: Vec<String>,
    /// Place of the current match of a search, and their number.
    pub(super) count: Option<(i32, i32)>,
}
impl CommandBar {
    pub(super) fn is_for(&self, mode: BarMode) -> bool {
        self.mode == mode
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PopoverKind {
    Menu,
    Downloads,
    /// Layout of the tabs shown together.
    Split,
    /// Tabs in the order of use, while Ctrl is held.
    Recent,
    /// Connection, permissions and data of the site.
    Site,
    /// A permission that the page asks for.
    Ask,
    /// Accounts that can fill in the sign-in form.
    Logins,
    /// Offers to save the password that was just used.
    SaveLogin,
    /// What the blocker did in the page.
    Shield,
    /// What an extension can do, before it is added.
    Install,
    /// A space that was just deleted, which can come back.
    Deleted,
    /// What another tab plays, where the sidebar has no room for it.
    Player,
    /// Extensions whose button does not fit.
    Extensions,
    /// Entries that do not fit in the favorites bar.
    Favorites,
    /// Any favorite inside a folder, and the depth of that folder.
    Folder(usize, usize),
    /// Menu of a page, where the mouse was pressed.
    Page,
    /// What Lys can do with the page.
    Tools,
    Zoom,
    /// How something went.
    Answer,
    /// Something to decide about the downloads, in the middle of the window.
    Question,
}
#[derive(Default)]
pub struct Popover {
    open: Option<PopoverKind>,
    items: Vec<Item>,
    pub(super) selected: Option<usize>,
    /// How far a list longer than the window has moved up.
    scroll: f32,
    /// The mouse is over the button of the selected line.
    on_mark: bool,
    /// Where the menu of a page opens.
    pub(super) point: (f32, f32),
    closed: Option<(PopoverKind, Instant)>,
    opened: Option<Instant>,
}
impl Popover {
    pub fn is_open(&self, k: PopoverKind) -> bool {
        self.open == Some(k)
    }
    pub fn is_any_open(&self) -> bool {
        self.open.is_some()
    }
    fn length(&self) -> f32 {
        self.items.iter().map(Item::height).sum::<f32>() + 12.0
    }
    fn at(&self, y: f32) -> Option<usize> {
        let mut top = 6.0 - self.scroll;
        for (i, x) in self.items.iter().enumerate() {
            if y >= top && y < top + x.height() {
                return x.is_usable().then_some(i);
            }
            top += x.height();
        }
        None
    }
}

/// Names the keys of a shortcut the way keyboards do in each language.
pub(super) fn key_names(shortcut: &str) -> String {
    let name = |k: &str| match k {
        "Ctrl" => t("key_ctrl"),
        "Shift" => t("key_shift"),
        "Home" => t("key_home"),
        "Esc" => t("key_esc"),
        "PageUp" => t("key_page_up"),
        "PageDown" => t("key_page_down"),
        "Left" => "\u{2190}".into(),
        "Right" => "\u{2192}".into(),
        "Up" => "\u{2191}".into(),
        "Down" => "\u{2193}".into(),
        k => k.into(),
    };
    shortcut.split('+').map(name).collect::<Vec<_>>().join("+")
}

fn profile_items() -> Vec<Item> {
    let line = |p: profiles::Profile| {
        let icon = if profiles::is_current(&p) { "\u{E73E}" } else { "\u{E77B}" };
        let open = move |_: &mut App| profiles::open(&p.folder);
        Item::new(icon, p.name.clone(), "", Target::Call(Box::new(open)))
    };
    let mut v: Vec<_> = profiles::list().into_iter().map(line).collect();
    v.extend([Item::separator(), Item::action("\u{E713}", "profile_manage", "", Action::ManageProfiles)]);
    v
}

impl App {
    // Address field
    pub(super) fn open_bar(&mut self) {
        self.open_bar_in(false);
    }
    /// The same in the middle of a new tab, except when the address has its place in the sidebar.
    pub(super) fn open_search(&mut self) {
        self.open_bar_in(self.active_tab().is_some_and(Tab::is_home) && !self.single_toolbar());
    }
    fn open_bar_in(&mut self, in_page: bool) {
        self.close_popover();
        self.close_bar();
        if !in_page {
            self.reveal(Zone::Address);
        }
        self.bar = CommandBar { open: true, in_page, ..Default::default() };
        self.bar_motion = Motion::default();
        let u = match self.active_tab() {
            Some(o) if !o.is_app_page() => o.url.clone(),
            _ => String::new(),
        };
        self.bar.typed = u.clone();
        let c = self.theme();
        window::show_bar(self, &u, colorref(c.raised), colorref(c.ink));
        self.update_suggestions();
    }
    /// Opens the text field over the tab, the folder or the button it is for.
    pub(super) fn open_editor(&mut self, mode: BarMode) {
        self.close_popover();
        self.close_bar();
        match mode {
            BarMode::RenameTab(id) => self.scroll_to(id),
            BarMode::RenameFolder(id) => self.scroll_to_folder(id),
            _ => {}
        }
        if !matches!(mode, BarMode::Find | BarMode::AddTile | BarMode::RenameTile(_)) {
            self.reveal(Zone::NewTab);
        }
        let (mut name, icon) = self.name_and_icon(mode);
        if mode == BarMode::Find {
            name.clone_from(&self.find_text);
        }
        let icon = ICONS.iter().position(|i| *i == icon).unwrap_or(0);
        self.bar = CommandBar { open: true, mode, icon, ..Default::default() };
        self.bar_motion = Motion::default();
        let c = self.theme();
        window::show_bar(self, &name, colorref(c.raised), colorref(c.ink));
    }
    pub fn placeholder(&self) -> String {
        t(match self.bar.mode {
            BarMode::Feed(_) => "feed_placeholder",
            BarMode::Find => "find_placeholder",
            BarMode::AddTile => "address",
            _ => "search_placeholder",
        })
    }
    /// The user clicked elsewhere. A name is kept, as when renaming a file.
    pub(super) fn leave_bar(&mut self) {
        if self.bar.open && (self.bar.mode.has_icons() || matches!(self.bar.mode, BarMode::RenameTile(_))) {
            self.accept_editor();
        } else if !self.is_finding() {
            // A search stays while the user reads the page.
            self.close_bar();
        }
    }
    fn accept_editor(&mut self) {
        let (mode, icon, text) = (self.bar.mode, self.bar.icon, window::text(self.edit));
        self.close_bar();
        if let BarMode::Feed(parent) = mode {
            return self.add_live_folder(parent, text.trim());
        }
        match mode {
            BarMode::AddTile => return self.add_tile(&text),
            BarMode::RenameTile(i) => return self.rename_tile(i, &text),
            _ => {}
        }
        self.rename(mode, &text);
        self.set_icon(mode, ICONS[icon]);
    }
    pub(super) fn close_bar(&mut self) {
        if self.bar.open {
            if self.is_finding() {
                self.stop_finding();
            }
            self.bar.open = false;
            unsafe {
                let _ = ShowWindow(self.bar_hwnd, SW_HIDE);
            }
        }
    }
    /// Position and size of the bar, over the address field.
    pub fn bar_rect(&mut self) -> R {
        if self.bar.mode == BarMode::Find {
            let a = self.area();
            self.bar.width = (a.right - a.left - 32.0).clamp(240.0, 420.0);
            return r(a.right - self.bar.width - 16.0, a.top + 12.0, self.bar.width, BAR_HEAD);
        }
        if self.bar.mode != BarMode::Address {
            let zones = match self.bar.mode {
                BarMode::RenameTab(id) => [Zone::Tab(id), Zone::Pinned(id)],
                BarMode::RenameFolder(id) => [Zone::Folder(id), Zone::NewTab],
                BarMode::AddTile => [Zone::AddTile, Zone::HomeSearch],
                BarMode::RenameTile(i) => [Zone::HomeTile(i), Zone::HomeSearch],
                _ => [Zone::NewTab, Zone::NewTab],
            };
            let a = zones.into_iter().find_map(|z| self.zone_rect(z)).unwrap_or(r(40.0, 16.0, 300.0, BAR_HEAD));
            let grid = ICON_COLUMNS as f32 * ICON_CELL + 12.0;
            self.bar.width = (a.right - a.left).max(grid);
            let rows = if self.bar.mode.has_icons() { ICONS.len().div_ceil(ICON_COLUMNS) as f32 } else { 0.0 };
            let height = BAR_HEAD + if rows > 0.0 { rows * ICON_CELL + 12.0 } else { 0.0 };
            let x = a.left.min(self.size().0 - self.bar.width - 8.0).max(8.0);
            return r(x, a.top, self.bar.width, height);
        }
        let a = if self.fullscreen || self.page_fullscreen {
            None
        } else {
            let inside = |a: R| r(a.left + 8.0, a.top + 6.0, a.right - a.left - 16.0, BAR_HEAD);
            let address = self.zone_rect(Zone::Address).filter(|_| !self.bar.in_page);
            address.or_else(|| self.zone_rect(Zone::HomeSearch).map(inside))
        };
        let a = a.unwrap_or(r(40.0, 16.0, 620.0, BAR_HEAD));
        self.bar.width = (a.right - a.left).max(360.0);
        let n = self.bar.items.len() as f32;
        r(a.left, a.top, self.bar.width, BAR_HEAD + if n > 0.0 { n * BAR_ROW + 12.0 } else { 0.0 })
    }
    /// Writes the end of a known address after what the user types. Returns what was really typed.
    fn complete_address(&mut self) -> String {
        let s = window::text(self.edit);
        if self.bar.completion.as_ref().is_some_and(|(shown, _)| *shown == s) {
            return self.bar.typed.clone();
        }
        let before = std::mem::replace(&mut self.bar.typed, s.clone());
        self.bar.completion = None;
        // Nothing comes back while the user deletes. One letter over a whole address replaces it.
        let replaced = s.chars().count() == 1 && before.chars().count() > 2;
        if before.starts_with(&s) && !replaced || !window::is_caret_at_end(self.edit) {
            return s;
        }
        if let Some((rest, url)) = links::complete(&s, &self.data.history, self.favorites()) {
            self.bar.completion = Some((format!("{s}{rest}"), url));
            window::write_after(self.edit, &rest);
        }
        s
    }
    pub(super) fn update_suggestions(&mut self) {
        if self.bar.mode != BarMode::Address {
            return;
        }
        let (before, s) = (self.bar.typed.clone(), self.complete_address());
        let (engine, words) = self.engine_for(&s);
        let address = parse_address(&s).is_some() || s.contains("://");
        let allowed = self.data.settings.suggestions && !self.private && s.len() <= 100;
        if allowed && s != before && !words.is_empty() && !address {
            window::ask_suggestions(engine, words, s.clone());
        }
        self.fill_bar(&s);
        self.bar.selected = 0;
        window::resize_bar(self);
        window::announce(self.bar_hwnd);
    }
    /// The search engine has answered.
    pub(super) fn suggested(&mut self, text: &str, list: Vec<String>) {
        // The list does not move once the user goes through it.
        if self.bar.open && self.bar.mode == BarMode::Address && self.bar.typed == text && self.bar.selected == 0 {
            self.bar.suggested = list;
            self.fill_bar(text);
            window::resize_bar(self);
        }
    }
    /// Search engine and words for this text, which can start with a keyword.
    fn engine_for(&self, s: &str) -> (SearchEngine, String) {
        if let Some((key, words)) = s.trim().split_once(char::is_whitespace) {
            let same = |x: &&SearchEngine| !x.keyword.is_empty() && x.keyword.to_lowercase() == key.to_lowercase();
            if let Some(x) = self.data.settings.engines.iter().find(same) {
                return (x.clone(), words.trim().into());
            }
        }
        (self.search_engine(), s.trim().into())
    }
    fn fill_bar(&mut self, s: &str) {
        let q = s.trim().to_lowercase();
        // The current address, untouched, gives the same suggestions as an empty field, after the page itself.
        let same = !q.is_empty() && self.active_tab().is_some_and(|o| o.url.to_lowercase() == q);
        let q = if same { String::new() } else { q };
        self.bar.items = if !q.is_empty() {
            self.found_items(s, &q)
        } else if self.active_tab().is_some_and(Tab::is_home) {
            // A new tab already shows favorites, so nothing covers it until the user types.
            vec![]
        } else {
            self.first_items()
        };
        if same {
            let reload = Item::new("\u{E72C}", s.trim().into(), t("reload"), Target::Run(Action::Reload));
            self.bar.items.insert(0, reload);
            self.bar.items.truncate(BAR_ITEMS);
        }
    }
    /// Before anything is typed: other tabs, then common commands.
    fn first_items(&self) -> Vec<Item> {
        let mut v = self.tab_items("", 5);
        let commands = [
            (Action::NewWindow, "new_window"),
            (Action::NewPrivateWindow, "new_private_window"),
            (Action::OpenSettings, "settings"),
            (Action::OpenHistory, "history"),
            (Action::OpenDownloads, "downloads"),
            (Action::OpenFavorites, "favorites"),
            (Action::ReopenClosed, self.reopen_name()),
        ];
        v.extend(commands.map(|(a, name)| Item::action("\u{E756}", name, &t("action"), a)));
        v.truncate(BAR_ITEMS);
        v
    }
    fn tab_items(&self, q: &str, n: usize) -> Vec<Item> {
        let found = |o: &&Tab| {
            o.id != self.active
                && !o.is_home()
                && !self.is_hidden(o)
                && (o.name().to_lowercase().contains(q) || o.url.to_lowercase().contains(q))
        };
        let item = |o: &Tab| Item::new("\u{E8A7}", o.name(), t("open_tab"), Target::Run(Action::Select(o.id)));
        self.tabs.iter().filter(found).take(n).map(item).collect()
    }
    fn found_items(&self, s: &str, q: &str) -> Vec<Item> {
        let search = |engine: &SearchEngine, words: &str| {
            let detail = format!("{} {}", t("search_with"), engine.name);
            Item::new("\u{E721}", words.into(), detail, Target::Navigate(engine.search(words)))
        };
        let (engine, words) = self.engine_for(s);
        let mut v = vec![];
        if words != s.trim() {
            v.push(search(&engine, &words));
        }
        let mut addresses = vec![];
        if let Some((shown, url)) = &self.bar.completion {
            addresses.push((shown.trim().to_string(), url.clone()));
        }
        if let Some(u) = parse_address(s).filter(|_| self.bar.completion.is_none()) {
            addresses.push((u.clone(), u));
        }
        v.extend(addresses.into_iter().map(|(a, u)| Item::new("\u{E774}", a, t("go_to"), Target::Navigate(u))));
        v.push(search(&self.search_engine(), s.trim()));
        if let Some(answer) = calculator::answer(s, i18n::decimal_comma()) {
            v.push(Item::new("\u{E8EF}", format!("= {answer}"), t("copy"), Target::Copy(answer)));
        }
        let command = |x: commands::Found| Item::new(x.icon, x.title, x.detail, Target::Run(x.action));
        let mut commands = self.find_commands(q).into_iter().map(command);
        let reserved: Vec<_> = commands.by_ref().take(if q.chars().count() > 1 { 3 } else { 1 }).collect();
        let suggested = self.bar.suggested.iter().filter(|x| x.to_lowercase().starts_with(&words.to_lowercase()));
        let suggested: Vec<_> = suggested.take(4).collect();
        // Every kind keeps some room, whatever the history has.
        let room = BAR_ITEMS.saturating_sub(v.len() + reserved.len() + suggested.len().min(3));
        v.extend(self.known_items(q).into_iter().take(room));
        let room = BAR_ITEMS.saturating_sub(v.len() + reserved.len());
        v.extend(suggested.into_iter().take(room).map(|x| search(&engine, x)));
        v.extend(reserved);
        v.extend(commands);
        v.truncate(BAR_ITEMS);
        v
    }
    /// Tabs, favorites and visited pages with this text.
    fn known_items(&self, q: &str) -> Vec<Item> {
        let matches = |a: &str| a.to_lowercase().contains(q);
        let mut v = self.tab_items(q, 3);
        let is_open = |u: &str| self.tabs.iter().any(|o| o.url == u);
        let named = |f: &Favorite| matches(&f.title) || matches(&f.url) || f.tags.iter().any(|x| matches(x));
        let favorites = self.favorites().iter().filter(|f| named(f) && !is_open(&f.url));
        for f in favorites.take(3) {
            v.push(Item::new("\u{E734}", favorite_name(f).into(), host(&f.url), Target::Navigate(f.url.clone())));
        }
        let new = |x: &&Visit| {
            (matches(&x.title) || matches(&x.url)) && !is_open(&x.url) && self.favorite_index(&x.url).is_none()
        };
        let mut h: Vec<_> = self.data.history.iter().filter(new).collect();
        h.sort_by_key(|x| std::cmp::Reverse(x.count));
        for x in h.into_iter().take(4) {
            let title = if x.title.is_empty() { &x.url } else { &x.title };
            v.push(Item::new("\u{E81C}", title.clone(), host(&x.url), Target::Navigate(x.url.clone())));
        }
        v
    }
    fn accept(&mut self, i: usize) {
        if i >= self.bar.items.len() {
            return;
        }
        let item = self.bar.items.swap_remove(i);
        self.close_bar();
        self.follow(item.target, None);
    }
    pub(super) fn bar_key(&mut self, k: u16) {
        let n = self.bar.items.len();
        let icons = self.bar.mode.has_icons().then_some(ICONS.len());
        if self.bar.mode == BarMode::Find {
            return match k {
                13 => self.find_step(!window::is_shift_held()),
                38 | 40 => self.find_step(k == 40),
                27 => self.leave_find(),
                _ => {}
            };
        }
        match (k, icons) {
            (13, _) if self.bar.mode != BarMode::Address => return self.accept_editor(),
            (38, Some(n)) => self.bar.icon = (self.bar.icon + n - 1) % n,
            (9 | 40, Some(n)) => self.bar.icon = (self.bar.icon + 1) % n,
            _ => {}
        }
        match k {
            13 => self.accept(self.bar.selected),
            27 => {
                self.close_bar();
                self.focus_page();
            }
            38 if n > 0 => self.bar.selected = (self.bar.selected + n - 1) % n,
            _ if n > 0 => self.bar.selected = (self.bar.selected + 1) % n,
            _ => {}
        }
        redraw(self.bar_hwnd);
        window::announce(self.bar_hwnd);
    }
    fn leave_find(&mut self) {
        self.close_bar();
        self.focus_page();
    }
    /// Buttons of the search in a page: previous, next and close.
    fn find_rect(&self, i: usize) -> R {
        r(self.bar.width - 100.0 + i as f32 * 32.0, 2.0, 32.0, BAR_HEAD - 4.0)
    }
    fn press_find(&mut self, i: usize) {
        match i {
            0 => self.find_step(false),
            1 => self.find_step(true),
            _ => self.leave_find(),
        }
    }
    fn icon_rect(i: usize) -> R {
        let (x, y) = ((i % ICON_COLUMNS) as f32, (i / ICON_COLUMNS) as f32);
        r(6.0 + x * ICON_CELL, BAR_HEAD + 6.0 + y * ICON_CELL, ICON_CELL - 2.0, ICON_CELL - 2.0)
    }
    pub(super) fn bar_mouse(&mut self, x: f32, y: f32, clicked: bool) {
        if self.bar.mode == BarMode::Find {
            if let Some(i) = (0..3).find(|i| clicked && contains(&self.find_rect(*i), x, y)) {
                self.press_find(i);
            }
            return;
        }
        if self.bar.mode.has_icons() {
            if let Some(i) = (0..ICONS.len()).find(|i| clicked && contains(&Self::icon_rect(*i), x, y)) {
                self.bar.icon = i;
                redraw(self.bar_hwnd);
            }
            return;
        }
        let i = ((y - BAR_HEAD - 6.0) / BAR_ROW).floor();
        if i < 0.0 || i as usize >= self.bar.items.len() {
            return;
        }
        if clicked {
            self.accept(i as usize);
        } else if self.bar.selected != i as usize {
            self.bar.selected = i as usize;
            redraw(self.bar_hwnd);
        }
    }
    pub fn paint_bar(&mut self) {
        if self.bar_canvas.is_none() {
            self.bar_canvas = self.d.canvas(self.bar_hwnd, self.dpi, false).ok();
        }
        let (c, d) = (self.theme(), &self.d);
        let Some(tl) = &self.bar_canvas else { return };
        tl.begin(c.raised);
        let head = match self.bar.mode {
            BarMode::Address | BarMode::Find => "\u{E721}",
            BarMode::Feed(_) => "\u{E789}",
            BarMode::AddTile => "\u{E774}",
            _ if self.bar.icon > 0 => ICONS[self.bar.icon],
            _ => "\u{E8AC}",
        };
        tl.text(head, r(4.0, 0.0, 32.0, BAR_HEAD), &d.icon, c.ink);
        if self.bar.mode == BarMode::Find {
            if let Some((at, n)) = self.bar.count {
                let ink = if n == 0 { c.danger } else { c.muted };
                let count = format!("{at}/{n}");
                let w = d.measure(&count, &d.small) + 2.0;
                tl.text(&count, r(self.bar.width - 104.0 - w, 0.0, w, BAR_HEAD), &d.small, ink);
            }
            for (i, glyph) in ["\u{E70E}", "\u{E70D}", "\u{E711}"].into_iter().enumerate() {
                tl.text(glyph, self.find_rect(i), &d.icon, c.ink);
            }
        }
        if self.bar.mode.has_icons() {
            for (i, icon) in ICONS.iter().enumerate() {
                let a = Self::icon_rect(i);
                if i == self.bar.icon {
                    tl.fill(a, 8.0, c.surface);
                    tl.outline(a, 8.0, 1.5, c.accent);
                }
                tl.text(
                    if icon.is_empty() { "\u{E711}" } else { icon },
                    a,
                    &d.icon,
                    if i == 0 { c.muted } else { c.ink },
                );
            }
        }
        if !self.bar.items.is_empty() || self.bar.mode.has_icons() {
            tl.line(0.0, self.bar.width, BAR_HEAD + 0.5, c.surface);
        }
        let m = &self.bar_motion;
        m.begin(!self.animated);
        let row = |y: f32| r(6.0, BAR_HEAD + 6.0 + y, self.bar.width - 12.0, BAR_ROW - 2.0);
        if !self.bar.items.is_empty() {
            let y = self.bar.selected as f32 * BAR_ROW;
            let a = row(m.ease(Key::Row, y, y, QUICK));
            tl.fill(a, 8.0, c.surface);
            if self.contrast.is_some() {
                tl.outline(a, 8.0, 2.0, c.accent);
            }
        }
        for (i, x) in self.bar.items.iter().enumerate() {
            paint_item(tl, d, &c, x, row(i as f32 * BAR_ROW), None);
        }
        if self.contrast.is_some() {
            tl.frame(c.ink);
        }
        if !tl.end() {
            self.bar_canvas = None;
        } else if m.end() {
            redraw(self.bar_hwnd);
        }
    }

    // Popovers
    pub(super) fn toggle_popover(&mut self, k: PopoverKind) {
        // Pressing the button already closed the popover, which must not open again on release.
        if self.popover.closed.take().is_some_and(|(x, at)| x == k && at.elapsed() < Duration::from_millis(300)) {
            return;
        }
        self.open_popover(k);
    }
    /// Opens a menu with these entries.
    pub(super) fn show_items(&mut self, k: PopoverKind, items: Vec<Item>) {
        self.popover.items = items;
        self.open_popover(k);
    }
    pub(super) fn open_popover(&mut self, k: PopoverKind) {
        self.popover.open = Some(k);
        if let Some(z) = self.anchor_of(k) {
            self.reveal(z);
        }
        self.popover.opened = Some(Instant::now());
        self.popover.selected = None;
        self.popover.scroll = 0.0;
        self.popover_motion = Motion::default();
        self.fill_popover();
        if let Some(a) = self.popover_rect() {
            window::place_popover(self, a);
            if k == PopoverKind::Recent { window::show_quietly(self.popover_hwnd) } else { window::show_popover(self) }
        }
    }
    pub(super) fn close_popover(&mut self) {
        self.recent_tabs = None;
        self.waiting_menu = None;
        if let Some(k) = self.popover.open.take() {
            if k == PopoverKind::Question && self.removing.is_some() {
                // Sent later, as the answer comes after the popover is closed.
                post_to(self.hwnd, Event::RemovalClosed);
            }
            self.popover.closed = Some((k, Instant::now()));
            unsafe {
                let _ = ShowWindow(self.popover_hwnd, SW_HIDE);
            }
        }
    }
    /// Moves the bar of an answer that shows one. False when there is none on screen.
    pub(super) fn set_progress(&mut self, part: f32) -> bool {
        let shown = self.popover.is_open(PopoverKind::Answer);
        let Some(x) = self.popover.items.iter_mut().find(|x| shown && x.progress.is_some()) else { return false };
        x.progress = Some(part);
        redraw(self.popover_hwnd);
        true
    }
    /// Updates progress while the downloads popover stays open.
    pub(super) fn refresh_popover(&mut self) {
        self.refresh_if_open(PopoverKind::Downloads);
    }
    pub(super) fn refresh_site_panel(&mut self) {
        self.refresh_if_open(PopoverKind::Site);
    }
    pub(super) fn refresh_shield(&mut self) {
        self.refresh_if_open(PopoverKind::Shield);
    }
    fn refresh_if_open(&mut self, k: PopoverKind) {
        if self.popover.is_open(k) {
            self.fill_popover();
            if let Some(a) = self.popover_rect() {
                window::place_popover(self, a);
            }
        }
    }
    /// Button that a menu opens from.
    fn anchor_of(&self, kind: PopoverKind) -> Option<Zone> {
        Some(match kind {
            PopoverKind::Menu | PopoverKind::Tools | PopoverKind::Answer => Zone::Menu,
            PopoverKind::Page => Zone::Nothing,
            PopoverKind::Zoom => Zone::Zoom,
            PopoverKind::Downloads => Zone::Downloads,
            PopoverKind::Split => Zone::Split,
            PopoverKind::Recent | PopoverKind::Question => Zone::Nothing,
            PopoverKind::Deleted if self.zone_rect(Zone::Space(self.current_space)).is_none() => Zone::Menu,
            PopoverKind::Deleted => Zone::Space(self.current_space),
            PopoverKind::Site | PopoverKind::Ask => Zone::Site,
            PopoverKind::Logins | PopoverKind::SaveLogin => Zone::Logins,
            PopoverKind::Install if self.zone_rect(Zone::Install).is_none() => Zone::Site,
            PopoverKind::Install => Zone::Install,
            PopoverKind::Extensions => Zone::MoreExtensions,
            PopoverKind::Shield => Zone::Shield,
            PopoverKind::Player => Zone::PlayerMenu,
            PopoverKind::Favorites => Zone::MoreFavorites,
            PopoverKind::Folder(i, _) => {
                let name = self.favorites().get(i)?.folder.first();
                let shown = self.favorite_bar.iter().take(self.shown_favorites());
                let entry = shown.map(|x| x.0).find(|i| self.favorites()[*i].folder.first() == name);
                entry.map_or(Zone::MoreFavorites, Zone::Favorite)
            }
        })
    }
    fn popover_rect(&self) -> Option<R> {
        if self.popover.is_open(PopoverKind::Recent) {
            let (a, w) = (self.area(), POPOVER_WIDTH + 60.0);
            let h = self.popover.items.iter().map(Item::height).sum::<f32>() + 12.0;
            let (x, y) = ((a.left + a.right - w) / 2.0, (a.top + a.bottom - h) / 2.0);
            return Some(r(x, y.max(a.top + 8.0), w, h));
        }
        let width = self.popover_width();
        let room = self.size();
        if self.popover.is_open(PopoverKind::Question) {
            let h = self.popover.items.iter().map(Item::height).sum::<f32>() + 12.0;
            return Some(r((room.0 - width) / 2.0, ((room.1 - h) / 2.0).max(8.0), width, h));
        }
        if self.popover.is_open(PopoverKind::Page) {
            let h = self.popover.items.iter().map(Item::height).sum::<f32>() + 12.0;
            let (x, y) = self.popover.point;
            return Some(r(x.min(room.0 - width - 8.0).max(8.0), y.min(room.1 - h - 8.0).max(8.0), width, h));
        }
        let a = self.zone_rect(self.anchor_of(self.popover.open?)?)?;
        let x = match self.popover.open? {
            PopoverKind::Menu | PopoverKind::Tools | PopoverKind::Answer => {
                a.left.min(self.size().0 - width - 8.0).max(8.0)
            }
            _ if self
                .zone_rect(Zone::Menu)
                .is_some_and(|m| self.single_toolbar() && (a.left - m.left).abs() < 420.0) =>
            {
                a.left.min(self.size().0 - width - 8.0).max(8.0)
            }
            PopoverKind::Deleted | PopoverKind::Folder(..) | PopoverKind::Site | PopoverKind::Ask => {
                a.left.min(self.size().0 - width - 8.0).max(8.0)
            }
            _ => (a.right - width).max(8.0),
        };
        let h = self.popover.length();
        // At the bottom of the window, it opens upwards.
        let below = a.bottom + 4.0;
        let y = if below + h > self.size().1 && a.top - h > 12.0 { a.top - 4.0 - h } else { below };
        // Favorites can be longer than the window, and then scroll.
        let long = matches!(self.popover.open?, PopoverKind::Favorites | PopoverKind::Folder(..));
        let h = if long { h.min((self.size().1 - y - 8.0).max(4.0 * BAR_ROW)) } else { h };
        Some(r(x, y, width, h))
    }
    /// Height of the menu on screen.
    fn popover_height(&self) -> f32 {
        self.popover_rect().map_or(0.0, |a| a.bottom - a.top)
    }
    fn scroll_popover(&mut self, to: f32) {
        self.popover.scroll = to.clamp(0.0, (self.popover.length() - self.popover_height()).max(0.0));
    }
    pub(super) fn popover_wheel(&mut self, at: (f32, f32), d: f32) {
        let before = self.popover.scroll;
        self.scroll_popover(before - d);
        if self.popover.scroll != before {
            // Another line is under the mouse now.
            self.popover_mouse(at, false);
            redraw(self.popover_hwnd);
        }
    }
    /// Brings the line chosen with the keyboard on screen.
    fn show_selected(&mut self) {
        let Some(i) = self.popover.selected.filter(|i| *i < self.popover.items.len()) else { return };
        let top = self.popover.items.iter().take(i).map(Item::height).sum::<f32>();
        let end = top + self.popover.items[i].height() + 12.0;
        self.scroll_popover(self.popover.scroll.max(end - self.popover_height()).min(top));
    }
    /// Wider when it holds sentences, which must be read in full.
    fn popover_width(&self) -> f32 {
        if self.popover.is_open(PopoverKind::Recent) {
            return POPOVER_WIDTH + 60.0;
        }
        let sentences = [PopoverKind::Page, PopoverKind::Tools, PopoverKind::Answer, PopoverKind::Question];
        if sentences.iter().any(|k| self.popover.is_open(*k)) {
            let wide = |x: &Item| self.d.measure(&x.title, &self.d.text) + self.d.measure(&x.detail, &self.d.small);
            let longest = self.popover.items.iter().map(wide).fold(0.0, f32::max);
            let least = if self.popover.is_open(PopoverKind::Page) { 240.0 } else { POPOVER_WIDTH };
            return (longest + 84.0).clamp(least, 480.0).min(self.size().0 - 16.0);
        }
        if !self.popover.is_open(PopoverKind::Install) {
            return POPOVER_WIDTH;
        }
        let longest = self.popover.items.iter().map(|x| self.d.measure(&x.title, &self.d.text)).fold(0.0, f32::max);
        (longest + 74.0).clamp(POPOVER_WIDTH, 560.0).min(self.size().0 - 16.0)
    }
    fn fill_popover(&mut self) {
        let Some(k) = self.popover.open else { return };
        self.popover.items = match k {
            PopoverKind::Page | PopoverKind::Answer | PopoverKind::Question => return,
            PopoverKind::Tools => {
                let mut v = self.tool_items();
                let back = Action::TogglePopover(PopoverKind::Menu);
                v.insert(0, Item::action("\u{E72B}", "back", "", back).low());
                v
            }
            PopoverKind::Zoom => self.zoom_items(),
            PopoverKind::Menu => {
                let bar = if self.data.settings.show_favorites { "hide_favorites" } else { "show_favorites" };
                let mut v = vec![
                    Item::action("\u{E710}", "new_tab", &shortcuts::of("new_tab"), Action::NewTab),
                    Item::action("\u{E78B}", "new_window", &shortcuts::of("new_window"), Action::NewWindow),
                    Item::action(
                        "\u{E727}",
                        "new_private_window",
                        &shortcuts::of("new_private_window"),
                        Action::NewPrivateWindow,
                    ),
                    Item::action("\u{E7A7}", self.reopen_name(), &shortcuts::of("reopen_closed"), Action::ReopenClosed),
                    Item::separator(),
                    Item::action("\u{E734}", "favorites", "", Action::OpenFavorites),
                    Item::action("\u{E736}", "reading", &shortcuts::of("reading"), Action::OpenReading),
                    Item::action("\u{E81C}", "history", &shortcuts::of("history"), Action::OpenHistory),
                    Item::action("\u{E896}", "downloads", &shortcuts::of("downloads"), Action::OpenDownloads),
                    Item::action("\u{E8F1}", "library", &shortcuts::of("library"), Action::OpenLibrary),
                    Item::action("\u{E9D9}", "task_manager", &shortcuts::of("task_manager"), Action::OpenTasks),
                    Item::separator(),
                    Item::action(
                        "\u{E90C}",
                        if self.data.settings.tabs_top { "tabs_left" } else { "tabs_top" },
                        "",
                        Action::ToggleTabsTop,
                    ),
                    Item::action("\u{E728}", bar, &shortcuts::of("favorites_bar"), Action::ToggleFavoritesBar),
                    Item::action("\u{E740}", "full_screen", &shortcuts::of("full_screen"), Action::FullScreen),
                    Item::separator(),
                    Item::action("\u{E713}", "settings", &shortcuts::of("settings"), Action::OpenSettings),
                ];
                if !self.private {
                    v.insert(4, Item::action("\u{E80A}", "new_space", "", Action::NewSpace));
                }
                if self.active != 0 && self.split_members(self.active).len() < MAX_PANES {
                    let at = v.len() - 3;
                    v.insert(
                        at,
                        Item::action(SPLIT_GLYPH, "split_view", &shortcuts::of("split_new"), Action::SplitNew),
                    );
                }
                if !self.tool_items().is_empty() {
                    let tools = Target::Run(Action::TogglePopover(PopoverKind::Tools));
                    let at = v.len() - 2;
                    v.insert(at, Item::new("\u{E90F}", t("page_tools"), "", tools));
                }
                v.push(Item::new("\u{E77B}", t("profiles"), "\u{203A}", Target::Inside(profile_items())));
                v.push(Item::action("\u{E939}", "report", "", Action::ShowSetting("report")));
                if self.data.windows > 1 {
                    v.push(Item::action("\u{E7E8}", "quit", "", Action::Quit));
                }
                v
            }
            PopoverKind::Downloads => {
                let mut v: Vec<_> = self
                    .listed_downloads()
                    .rev()
                    .take(5)
                    .map(|x| {
                        let done = x.saved.state == DownloadState::Done;
                        let a = if done { Action::OpenDownload(x.saved.id) } else { Action::OpenDownloads };
                        let (name, detail) = (x.saved.file_name().into(), download_detail(&x.saved));
                        let ended = x.operation.is_none();
                        Item {
                            progress: x.saved.progress(),
                            height: 52.0,
                            below: download_size(x),
                            mark: ended.then_some((Mark::Remove, Action::ForgetDownload(x.saved.id))),
                            ..Item::new("\u{E7C3}", name, detail, Target::Run(a))
                        }
                    })
                    .collect();
                if !v.is_empty() {
                    v.push(Item::separator());
                }
                let title = if v.is_empty() { "no_downloads" } else { "all_downloads" };
                v.push(Item::action("\u{E896}", title, &shortcuts::of("downloads"), Action::OpenDownloads));
                v
            }
            PopoverKind::Deleted => {
                let Some(Closed::Space(d)) = self.data.closed.last() else { return };
                let name = t("space_deleted").replace("{0}", &d.space.name);
                let tabs = format!("{} · {}", t("tabs"), d.tabs.len());
                vec![
                    Item::info("\u{E74D}", name, tabs),
                    Item::separator(),
                    Item::action("\u{E7A7}", "undo", &shortcuts::of("reopen_closed"), Action::ReopenClosed),
                ]
            }
            PopoverKind::Player => {
                let Some(o) = self.playing() else { return self.close_popover() };
                let Some(p) = &o.player else { return };
                let title = if p.title.is_empty() { o.name() } else { p.title.clone() };
                let artist = if p.artist.is_empty() { host(&o.url).to_string() } else { p.artist.clone() };
                let mut v = vec![Item::info("\u{E8D6}", title, artist), Item::separator()];
                let mut add = |key, text| v.push(Item::action(self.player_glyph(key), text, "", Action::Player(key)));
                add(PlayerKey::Toggle, if p.paused { "player_play" } else { "pause" });
                if p.previous {
                    add(PlayerKey::Previous, "player_previous");
                }
                if p.next {
                    add(PlayerKey::Next, "player_next");
                }
                v.push(Item::action("\u{E8A7}", "player_show", "", Action::ShowPlayer));
                v
            }
            PopoverKind::Split => self.split_items(),
            PopoverKind::Recent => {
                let item = |i: usize| {
                    let o = &self.tabs[i];
                    let glyph = if o.is_home() { "\u{E80F}" } else { "\u{E8A7}" };
                    let detail = if o.is_site() { host(&o.url) } else { "" };
                    Item::new(glyph, o.name(), detail, Target::Run(Action::Select(o.id)))
                };
                self.recent_ids().iter().filter_map(|id| self.index_of(*id)).map(item).collect()
            }
            PopoverKind::Site => self.site_items(),
            PopoverKind::Ask => self.ask_items(),
            PopoverKind::Logins => self.login_items(),
            PopoverKind::SaveLogin => self.offer_items(),
            PopoverKind::Install => self.install_items(),
            PopoverKind::Shield => self.shield_items(),
            PopoverKind::Extensions => {
                let open = |i: usize| {
                    let x = &self.data.extensions[i];
                    let item = Item::new("\u{EA86}", x.name.clone(), "", Target::Run(Action::OpenExtension(i)));
                    Item {
                        extension: Some(x.id.clone()),
                        mark: Some((Mark::Star(x.pinned), Action::PinExtension(i))),
                        ..item
                    }
                };
                let mut v: Vec<_> = self.enabled_extensions().map(open).collect();
                v.push(Item::separator());
                v.push(Item::action("\u{E713}", "extension_manage", "", Action::ManageExtensions));
                v
            }
            PopoverKind::Favorites => {
                let hidden = self.favorite_bar.iter().skip(self.shown_favorites()).map(|x| x.0).collect();
                self.favorite_items(hidden, 0)
            }
            PopoverKind::Folder(i, depth) => {
                let path = self.favorites().get(i).and_then(|f| f.folder.get(..depth)).unwrap_or(&[]).to_vec();
                let mut v = self.favorite_items(folder_entries(self.favorites(), &path), depth);
                if depth > 1 {
                    let back = Action::TogglePopover(PopoverKind::Folder(i, depth - 1));
                    v.insert(0, Item::action("\u{E72B}", "back", "", back));
                }
                v
            }
        };
    }
    fn split_items(&self) -> Vec<Item> {
        let Some(split) = self.active_split() else { return vec![] };
        let n = self.split_members(self.active).len();
        let layouts = [
            (SplitLayout::Side, SPLIT_GLYPH, "split_side"),
            (SplitLayout::Stacked, "\u{E700}", "split_stacked"),
            (SplitLayout::Grid, "\u{F0E2}", "split_grid"),
        ];
        // With two tabs, a grid is the same as side by side.
        let shown = layouts.into_iter().filter(|x| n > 2 || x.0 != SplitLayout::Grid);
        let mut v: Vec<_> = shown
            .map(|(layout, glyph, name)| {
                let glyph = if split.layout == layout { "\u{E73E}" } else { glyph };
                Item::action(glyph, name, "", Action::ArrangeSplit(layout))
            })
            .collect();
        v.push(Item::separator());
        if n < MAX_PANES {
            v.push(Item::action("\u{E710}", "split_new", &shortcuts::of("split_new"), Action::SplitNew));
        }
        v.push(Item::action("\u{E8A7}", "split_leave", "", Action::LeaveSplit(self.active)));
        v.push(Item::action("\u{E711}", "split_end", "", Action::Unsplit(self.active)));
        v
    }
    fn site_items(&self) -> Vec<Item> {
        let Some(o) = self.active_tab().filter(|o| o.is_site()) else { return vec![] };
        let c = self.connection(o);
        let mut v = vec![
            Item::info("\u{E774}", host(&o.url).into(), ""),
            Item::info(c.glyph(), c.text(), ""),
            Item::separator(),
        ];
        for (kind, choice) in self.site_permissions() {
            let (_, name, icon) = engine::PERMISSIONS[kind];
            let (state, next) = match choice {
                None => ("ask", Some(true)),
                Some(true) => ("allowed", Some(false)),
                Some(false) => ("blocked", None),
            };
            v.push(Item::action(icon, name, &t(state), Action::SetPermission(kind, next)));
        }
        if self.data.settings.force_dark {
            let name = if self.is_site_light() { "darken" } else { "keep_light" };
            v.push(Item::action("\u{E793}", name, "", Action::ToggleSiteDarkening));
        }
        if !self.private {
            v.push(Item::action("\u{E713}", "all_permissions", "", Action::OpenPermissions));
        }
        v.push(Item::separator());
        let cookies = self.site.cookies.map_or(String::new(), |n| n.to_string());
        v.push(Item::info("\u{E8A5}", t("legal_cookies"), cookies));
        v.push(if self.site.confirming {
            Item::action("\u{E7BA}", "clear_site_confirm", "", Action::ClearSite)
        } else {
            Item::action("\u{E74D}", "clear_site", "", Action::AskClearSite)
        });
        v
    }
    fn ask_items(&self) -> Vec<Item> {
        let Some(request) = self.active_tab().and_then(|o| o.requests.first()) else { return vec![] };
        let (_, name, icon) = engine::PERMISSIONS[request.kind];
        vec![
            Item::info("\u{E774}", host(&request.origin).trim_end_matches('/').into(), ""),
            Item::info(icon, t("asks_for").replace("{0}", &t(name)), ""),
            Item::separator(),
            Item::action("\u{E73E}", "allow", "", Action::AnswerPermission(true, true)),
            Item::action("\u{E916}", "allow_once", "", Action::AnswerPermission(true, false)),
            Item::action("\u{E711}", "block", "", Action::AnswerPermission(false, true)),
        ]
    }
    fn login_items(&self) -> Vec<Item> {
        let account = |i: usize| {
            let user = &self.data.logins[i].user;
            let name = if user.is_empty() { t("no_user_name") } else { user.clone() };
            Item::new("\u{E77B}", name, "", Target::Run(Action::FillLogin(i)))
        };
        let mut v: Vec<_> =
            self.active_tab().map_or(vec![], |o| self.logins_for(&o.url).into_iter().map(account).collect());
        v.push(Item::separator());
        v.push(Item::action("\u{E713}", "passwords_manage", "", Action::ManageLogins));
        v
    }
    fn offer_items(&self) -> Vec<Item> {
        let Some(o) = self.offered() else { return vec![] };
        let user = if o.login.user.is_empty() { t("no_user_name") } else { o.login.user.clone() };
        let save = if o.known { "password_update" } else { "password_save" };
        vec![
            Item::info("\u{E774}", o.login.host.clone(), ""),
            Item::info("\u{E77B}", user, ""),
            Item::separator(),
            Item::action("\u{E73E}", save, "", Action::SaveLogin),
            Item::action("\u{E711}", "not_now", "", Action::DismissLogin),
            Item::action("\u{E733}", "password_never", "", Action::NeverSaveLogins),
        ]
    }
    fn install_items(&self) -> Vec<Item> {
        match &self.install {
            Some(Install::Ready(p)) => {
                let mut v = vec![Item::info("\u{EA86}", p.name.clone(), ""), Item::separator()];
                v.extend(access_texts(&p.access).into_iter().map(|s| Item::info("\u{E7BA}", s, "")));
                v.push(Item::separator());
                v.push(Item::action("\u{E73E}", "extension_add", "", Action::AddExtension));
                v.push(Item::action("\u{E711}", "cancel", "", Action::RefuseExtension));
                v
            }
            Some(Install::Failed(text)) => vec![Item::info("\u{E7BA}", t(text), "")],
            _ => vec![],
        }
    }
    fn favorite_items(&self, entries: Vec<usize>, depth: usize) -> Vec<Item> {
        let item = |i: usize| {
            let f = &self.favorites()[i];
            let name = entry_name(f, depth).to_string();
            if f.folder.len() > depth {
                let open = Target::Run(Action::TogglePopover(PopoverKind::Folder(i, depth + 1)));
                Item::new("\u{E8B7}", name, "\u{203A}", open)
            } else {
                Item::new("\u{E734}", name, host(&f.url), Target::Navigate(f.url.clone()))
            }
        };
        let mut v: Vec<_> = entries.into_iter().map(item).collect();
        v.push(Item::separator());
        v.push(Item::action("\u{E734}", "all_favorites", "", Action::OpenFavorites));
        v
    }
    fn accept_popover(&mut self, i: usize) {
        if i >= self.popover.items.len() {
            return;
        }
        // A question can open right under a click or a key meant for the page.
        let new = self.popover.opened.is_some_and(|at| at.elapsed() < Duration::from_millis(500));
        let asks = [PopoverKind::Ask, PopoverKind::SaveLogin, PopoverKind::Install, PopoverKind::Question];
        if new && asks.iter().any(|k| self.popover.is_open(*k)) {
            return;
        }
        // These change the site panel, which stays open.
        if let Target::Run(a @ (Action::SetPermission(..) | Action::AskClearSite)) = self.popover.items[i].target {
            return self.run(a);
        }
        // Entries inside another one take its place on screen.
        match &mut self.popover.items[i].target {
            Target::Inside(inside) => {
                let mut v = std::mem::take(inside);
                let before = std::mem::take(&mut self.popover.items);
                let row = before[i].height;
                v.insert(0, Item { height: row, ..Item::new("\u{E72B}", t("back"), "", Target::Back(before, i)) });
                return self.swap_items(v);
            }
            Target::Back(before, at) => {
                let (mut v, at) = (std::mem::take(before), *at);
                let mut inside = std::mem::take(&mut self.popover.items);
                inside.remove(i);
                v[at].target = Target::Inside(inside);
                return self.swap_items(v);
            }
            _ => {}
        }
        let item = self.popover.items.swap_remove(i);
        // Entering a folder or going back keeps the popover on screen.
        if let Target::Run(Action::TogglePopover(k)) = item.target {
            self.toggle_popover(k);
            return redraw(self.popover_hwnd);
        }
        let menu = self.waiting_menu.take();
        self.close_popover();
        self.follow(item.target, menu);
    }
    fn swap_items(&mut self, v: Vec<Item>) {
        self.popover.items = v;
        self.popover.selected = None;
        self.popover_motion = Motion::default();
        if let Some(a) = self.popover_rect() {
            window::place_popover(self, a);
        }
    }
    fn follow(&mut self, target: Target, menu: Option<PageMenu>) {
        match target {
            Target::Navigate(u) => self.navigate(u),
            Target::Run(a) => self.run(a),
            Target::Copy(s) => window::copy_text(self.hwnd, &s),
            Target::Engine(command) => self.choose_line(menu, command),
            Target::Call(f) => f(self),
            Target::Inside(_) | Target::Back(..) | Target::Info | Target::Separator => {}
        }
    }
    pub(super) fn popover_key(&mut self, k: u16) {
        let usable: Vec<_> = (0..self.popover.items.len()).filter(|i| self.popover.items[*i].is_usable()).collect();
        let at = self.popover.selected.and_then(|s| usable.iter().position(|i| *i == s));
        let n = usable.len();
        match (k, at) {
            (27, _) => self.close_popover(),
            (39, Some(i)) if self.popover.items[usable[i]].mark.is_some() => self.press_mark(usable[i]),
            (13 | 32, Some(i)) => self.accept_popover(usable[i]),
            (38, i) if n > 0 => self.popover.selected = Some(usable[i.map_or(n - 1, |i| (i + n - 1) % n)]),
            (9 | 40, i) if n > 0 => self.popover.selected = Some(usable[i.map_or(0, |i| (i + 1) % n)]),
            _ => {}
        }
        if self.popover.is_any_open() {
            self.show_selected();
        }
        redraw(self.popover_hwnd);
        window::announce(self.popover_hwnd);
    }
    /// The list stays open, so that several can be changed.
    fn press_mark(&mut self, i: usize) {
        let Some((_, action)) = self.popover.items[i].mark else { return };
        self.run(action);
        self.fill_popover();
        // The line under the mouse may be another one now, or none.
        let line = self.popover.selected.and_then(|i| self.popover.items.get(i));
        self.popover.on_mark &= line.is_some_and(|x| x.mark.is_some());
        self.popover.selected = self.popover.selected.filter(|_| line.is_some_and(Item::is_usable));
        redraw(self.popover_hwnd);
    }
    pub(super) fn popover_mouse(&mut self, (x, y): (f32, f32), clicked: bool) {
        let i = self.popover.at(y);
        let on_mark = x > self.popover_width() - 44.0 && i.is_some_and(|i| self.popover.items[i].mark.is_some());
        match i {
            Some(i) if clicked && on_mark => self.press_mark(i),
            Some(i) if clicked => self.accept_popover(i),
            _ if self.popover.selected != i || self.popover.on_mark != on_mark => {
                (self.popover.selected, self.popover.on_mark) = (i, on_mark);
                redraw(self.popover_hwnd);
            }
            _ => {}
        }
    }
    pub fn paint_popover(&mut self) {
        if self.popover_canvas.is_none() {
            self.popover_icons.clear();
            self.popover_canvas = self.d.canvas(self.popover_hwnd, self.dpi, false).ok();
        }
        let (c, d, width) = (self.theme(), &self.d, self.popover_width());
        let (height, length, scroll) = (self.popover_height(), self.popover.length(), self.popover.scroll);
        let Some(tl) = &self.popover_canvas else { return };
        for id in self.popover.items.iter().filter_map(|x| x.extension.as_ref()) {
            if !self.popover_icons.contains_key(id) {
                let icon = crate::extensions::icon(id).and_then(|data| d.image(tl, &data).ok());
                self.popover_icons.insert(id.clone(), icon);
            }
        }
        tl.begin(c.raised);
        let m = &self.popover_motion;
        m.begin(!self.animated);
        let row = |y: f32, h: f32| r(6.0, y, width - 12.0, h - 2.0);
        if let Some((i, h)) = self.popover.selected.and_then(|i| Some((i, self.popover.items.get(i)?.height))) {
            let y = 6.0 + self.popover.items.iter().take(i).map(Item::height).sum::<f32>();
            let y = m.ease(Key::Row, y, y, QUICK) - scroll;
            tl.fill(row(y, h), 8.0, fade(c.surface, m.switch(Key::Hover(Zone::Menu), true, QUICK)));
            if self.contrast.is_some() {
                tl.outline(row(y, h), 8.0, 2.0, c.accent);
            }
        }
        // Entries come down from the button.
        let open = m.switch(Key::Open, true, SMOOTH);
        tl.opacity(open);
        let mut y = 6.0 - 10.0 * (1.0 - open) - scroll;
        for x in &self.popover.items {
            if matches!(x.target, Target::Separator) {
                tl.line(14.0, width - 14.0, y + 5.5, c.surface);
            } else if let Some(q) = &x.code {
                paint_code(tl, q, r((width - x.height) / 2.0 + 12.0, y + 12.0, x.height - 24.0, x.height - 24.0));
            } else {
                let a = row(y, x.height);
                let picture = x.extension.as_ref().and_then(|id| self.popover_icons.get(id)?.as_ref());
                paint_item(tl, d, &c, x, a, picture);
                if let Some((mark, _)) = x.mark {
                    let h = (a.bottom - a.top - 6.0).min(32.0);
                    let b = r(a.right - 36.0, (a.top + a.bottom - h) / 2.0, 32.0, h);
                    let selected = self.popover.selected.and_then(|i| self.popover.items.get(i));
                    let over = self.popover.on_mark && selected.is_some_and(|s| std::ptr::eq(s, x));
                    if over {
                        tl.fill(b, 6.0, c.raised);
                    }
                    let (glyph, ink) = match mark {
                        Mark::Star(true) => ("\u{E735}", c.accent),
                        Mark::Star(false) => ("\u{E734}", c.muted),
                        Mark::Remove => ("\u{E711}", c.muted),
                    };
                    tl.text(glyph, b, &d.icon, ink);
                }
            }
            y += x.height();
        }
        if length > height + 0.5 {
            let bar = (height * height / length).max(24.0);
            let y = 4.0 + (height - 8.0 - bar) * scroll / (length - height);
            tl.fill(r(width - 5.0, y, 3.0, bar), 1.5, c.muted);
        }
        if self.contrast.is_some() {
            tl.frame(c.ink);
        }
        if !tl.end() {
            self.popover_canvas = None;
        } else if m.end() {
            redraw(self.popover_hwnd);
        }
    }
}

// What screen readers see of these two windows
impl App {
    pub(super) fn popover_nodes(&self) -> Vec<Node> {
        let width = self.popover_width();
        let mut y = 6.0 - self.popover.scroll;
        let mut v = vec![];
        for (i, x) in self.popover.items.iter().enumerate() {
            if !matches!(x.target, Target::Separator) {
                let name = if x.detail.is_empty() || matches!(x.target, Target::Inside(_)) {
                    x.title.clone()
                } else {
                    format!("{}, {}", x.title, x.detail)
                };
                let name = if x.below.is_empty() { name } else { format!("{name}, {}", x.below) };
                // The right arrow presses the button.
                let press = x.mark.map(|(mark, _)| match mark {
                    Mark::Star(true) => "extension_hide",
                    Mark::Star(false) => "extension_show",
                    Mark::Remove => "remove_from_list",
                });
                let name = press.map_or(name.clone(), |p| format!("{name}, {}", t(p)));
                let role = if x.is_usable() { Role::MenuItem } else { Role::Text };
                let focused = self.popover.selected == Some(i);
                let area = r(6.0, y, width - 12.0, x.height());
                v.push(Node { zone: Zone::PopoverItem(i), group: 0, role, name, area, focused });
            }
            y += x.height();
        }
        v
    }
    pub(super) fn bar_nodes(&self) -> Vec<Node> {
        if self.bar.mode == BarMode::Find {
            let node = |(i, name): (usize, &str)| Node {
                zone: Zone::Suggestion(i),
                group: 0,
                role: Role::Button,
                name: t(name),
                area: self.find_rect(i),
                focused: false,
            };
            let mut v: Vec<_> = ["find_previous", "find_next", "close"].into_iter().enumerate().map(node).collect();
            if let Some((at, n)) = self.bar.count {
                let area = r(self.bar.width - 150.0, 0.0, 46.0, BAR_HEAD);
                let name = t("find_count").replace("{0}", &at.to_string()).replace("{1}", &n.to_string());
                v.push(Node { zone: Zone::Suggestion(3), group: 0, role: Role::Text, name, area, focused: n > 0 });
            }
            return v;
        }
        let node = |(i, x): (usize, &Item)| Node {
            zone: Zone::Suggestion(i),
            group: 0,
            role: Role::ListItem,
            name: format!("{}, {}", x.title, x.detail),
            area: r(6.0, BAR_HEAD + 6.0 + i as f32 * BAR_ROW, self.bar.width - 12.0, BAR_ROW),
            focused: self.bar.selected == i,
        };
        self.bar.items.iter().enumerate().map(node).collect()
    }
    /// A screen reader presses an entry.
    pub(super) fn press_entry(&mut self, z: Zone) {
        match z {
            Zone::PopoverItem(i) if self.popover.items.get(i).is_some_and(Item::is_usable) => self.accept_popover(i),
            Zone::Suggestion(i) if self.is_finding() => {
                if i < 3 {
                    self.press_find(i);
                }
            }
            Zone::Suggestion(i) => self.accept(i),
            _ => {}
        }
    }
}

fn redraw(h: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
    }
}
/// Always dark on white, which every phone can read.
fn paint_code(tl: &Canvas, q: &QrCode, a: R) {
    let gray = |v: f32| D2D1_COLOR_F { r: v, g: v, b: v, a: 1.0 };
    let (white, black) = (gray(1.0), gray(0.0));
    tl.unturned(a, |a| paint_squares(tl, q, a, white, black));
}
fn paint_squares(tl: &Canvas, q: &QrCode, a: R, white: D2D1_COLOR_F, black: D2D1_COLOR_F) {
    tl.fill(a, 8.0, white);
    // The white margin belongs to the code.
    let side = (a.right - a.left) / (q.side + 8) as f32;
    let (left, top) = (a.left + 4.0 * side, a.top + 4.0 * side);
    for (y, row) in q.dark.chunks(q.side).enumerate() {
        let mut x = 0;
        while x < q.side {
            let run = row[x..].iter().take_while(|d| **d).count();
            if run > 0 {
                let (w, h) = (run as f32 * side, side);
                tl.fill(r(left + x as f32 * side, top + y as f32 * side, w + 0.2, h + 0.2), 0.0, black);
            }
            x += run.max(1);
        }
    }
}
fn paint_item(tl: &Canvas, d: &Painter, c: &Theme, x: &Item, a: R, picture: Option<&ID2D1Bitmap>) {
    let (w, h) = (a.right - a.left, a.bottom - a.top);
    match picture {
        Some(b) => tl.image(b, r(a.left + 5.0, a.top + (h - 18.0) / 2.0, 18.0, 18.0), 1.0),
        None => tl.text(x.icon, r(a.left - 2.0, a.top, 32.0, h), &d.icon, c.ink),
    }
    let mark = if x.mark.is_some() { 30.0 } else { 0.0 };
    let detail = if x.detail.is_empty() { 0.0 } else { (d.measure(&x.detail, &d.small) + 2.0).min(w * 0.5) };
    // A second line shares the height with the first one.
    let (top, h) = if x.below.is_empty() { (a.top, h) } else { (a.top + 5.0, 20.0) };
    tl.text(&x.title, r(a.left + 34.0, top, (w - detail - mark - 58.0).max(1.0), h), &d.text, c.ink);
    tl.text(&x.detail, r(a.right - detail - mark - 12.0, top, detail, h), &d.small, c.muted);
    if !x.below.is_empty() {
        tl.text(&x.below, r(a.left + 34.0, top + h, w - mark - 46.0, 18.0), &d.small, c.muted);
    }
    if let Some(p) = x.progress {
        tl.fill(r(a.left + 34.0, a.bottom - 5.0, (w - 46.0) * p, 3.0), 1.5, c.accent);
    }
}
/// What has arrived, out of how much, and the time left.
fn download_size(x: &Download) -> String {
    let (s, size) = (&x.saved, |n: i64| tasks::size_text(n.max(0) as u64));
    let mut text = if s.state != DownloadState::Done && s.total > 0 {
        t("size_of").replace("{0}", &size(s.received)).replace("{1}", &size(s.total))
    } else {
        size(s.received)
    };
    if let Some(left) = x.time_left() {
        text += &format!(" \u{b7} {}", t("time_left").replace("{0}", &tasks::time_text(left)));
    }
    text
}
pub(super) fn download_detail(x: &SavedDownload) -> String {
    match x.state {
        _ if x.held => t("download_held_short"),
        DownloadState::Done => t("done"),
        DownloadState::Stopped => t("stopped"),
        DownloadState::Paused => t("paused"),
        DownloadState::Running => match x.progress() {
            Some(p) => format!("{} %", (p * 100.0) as u32),
            None => tasks::size_text(x.received.max(0) as u64),
        },
    }
}
