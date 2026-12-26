//! Pinned tabs, folders, selected tabs and the names that the user gives.
use super::*;
use crate::feeds::Entry;

/// Seconds between two readings of a live folder.
const FEED_DELAY: u64 = 15 * 60;

/// One line of the tab list.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Row {
    /// Position in `App::tabs`.
    Tab(usize),
    /// Position in `App::folders`.
    Folder(usize),
    /// Between the pinned tabs and the others.
    Line,
}

impl App {
    /// The tab list with the depth of each line, in the order of the screen.
    pub(super) fn rows(&self) -> Vec<(Row, usize)> {
        let mut v = vec![];
        self.folder_rows(0, 0, &mut v);
        if !v.is_empty() && !self.tabs_on_top() {
            v.push((Row::Line, 0));
        }
        let others = self.tabs.iter().enumerate().filter(|(_, o)| self.is_listed(o) && !o.kept);
        v.extend(others.map(|(i, _)| (Row::Tab(i), 0)));
        v
    }
    fn folder_rows(&self, parent: u64, depth: usize, v: &mut Vec<(Row, usize)>) {
        if self.is_locked() {
            return;
        }
        let open = self.folder(parent).is_none_or(|f| !f.closed);
        for (i, f) in self.folders.iter().enumerate() {
            if f.parent == parent && f.space == self.current_space && open {
                v.push((Row::Folder(i), depth));
                self.folder_rows(f.id, depth + 1, v);
            }
        }
        for (i, o) in self.tabs.iter().enumerate() {
            // A closed folder still shows the tab in use.
            if self.is_listed(o) && o.kept && o.folder == parent && (open || o.id == self.active) {
                v.push((Row::Tab(i), depth));
            }
        }
    }
    /// Whether the list of the current space has this tab.
    pub(super) fn is_listed(&self, o: &Tab) -> bool {
        !o.pinned && o.space == self.current_space && o.glance_of.is_none() && !self.is_hidden(o)
    }
    pub(super) fn listed_tabs(&self) -> Vec<u64> {
        let id = |row| if let Row::Tab(i) = row { Some(self.tabs[i].id) } else { None };
        self.rows().into_iter().filter_map(|(row, _)| id(row)).collect()
    }
    pub(super) fn folder(&self, id: u64) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }
    pub(super) fn folder_mut(&mut self, id: u64) -> Option<&mut Folder> {
        self.folders.iter_mut().find(|f| f.id == id)
    }
    /// The folder and all those inside it.
    pub(super) fn family(&self, id: u64) -> Vec<u64> {
        let mut v = vec![id];
        let mut i = 0;
        while i < v.len() {
            let parent = v[i];
            v.extend(self.folders.iter().filter(|f| f.parent == parent).map(|f| f.id));
            i += 1;
        }
        v
    }
    fn arranged(&mut self) {
        self.data.dirty = true;
        self.scroll_by(0.0);
        self.invalidate();
    }

    // Pinned tabs
    /// Puts a tab among the pinned ones, in a folder or not, or among the others.
    pub(super) fn place_tab(&mut self, id: u64, kept: bool, folder: u64) {
        let Some(o) = self.tab_mut(id) else { return };
        if (o.kept, o.folder) == (kept, folder) {
            return;
        }
        let (before, url) = (std::mem::replace(&mut o.folder, folder), o.original.clone());
        if kept && !o.kept {
            o.original = o.url.clone();
        }
        o.kept = kept;
        if kept {
            o.pinned = false;
        }
        if before != folder {
            self.hide_entry(before, &url);
        }
        self.data.dirty = true;
    }
    pub(super) fn toggle_keep(&mut self, id: u64) {
        let keep = !self.index_of(id).is_some_and(|i| self.tabs[i].kept);
        for id in self.targets(id) {
            let folder = self.index_of(id).filter(|_| keep).map_or(0, |i| self.tabs[i].folder);
            self.place_tab(id, keep, folder);
        }
        self.arranged();
    }
    pub(super) fn reset_tab(&mut self, id: u64) {
        let Some(o) = self.tab_mut(id).filter(|o| !o.original.is_empty()) else { return };
        o.url = o.original.clone();
        self.load(id);
        self.data.dirty = true;
    }
    pub(super) fn keep_address(&mut self, id: u64) {
        if let Some(o) = self.tab_mut(id) {
            o.original = o.url.clone();
        }
        self.data.dirty = true;
    }

    // Selection
    /// A press on a tab. With Ctrl it joins the selection, with Shift everything up to it does.
    pub fn press_tab(&mut self, id: u64, ctrl: bool, shift: bool) {
        if ctrl || shift {
            return self.choose_tab(id, shift);
        }
        // Pressing a selected tab can be the start of a drag of all of them.
        if !self.selection.contains(&id) {
            self.selection.clear();
        }
        self.anchor = id;
        self.select(id);
    }
    pub(super) fn choose_tab(&mut self, id: u64, range: bool) {
        // A range starts from the active tab.
        if range && self.selection.is_empty() && self.has_tab(self.active) {
            self.anchor = self.active;
        }
        let order = self.tab_order();
        let place = |id| order.iter().position(|x| *x == id);
        match (place(self.anchor), place(id)) {
            (Some(a), Some(b)) if range => self.selection = order[a.min(b)..=a.max(b)].iter().copied().collect(),
            _ => {
                if !self.selection.remove(&id) {
                    self.selection.insert(id);
                }
                self.anchor = id;
            }
        }
        // Escape comes here, and a click in the page is noticed.
        self.focus_window();
        self.invalidate();
    }
    pub fn clear_selection(&mut self) {
        if !self.selection.is_empty() {
            self.selection.clear();
            self.invalidate();
        }
    }
    /// What a command on this tab applies to: all the selected tabs if it is one of them.
    pub fn targets(&self, id: u64) -> Vec<u64> {
        if self.selection.len() < 2 || !self.selection.contains(&id) {
            return vec![id];
        }
        let order = self.tab_order();
        let hidden: Vec<_> = self.tabs.iter().map(|o| o.id).filter(|x| !order.contains(x)).collect();
        order.into_iter().chain(hidden).filter(|x| self.selection.contains(x)).collect()
    }
    /// Brings the other selected tabs next to the one that was dragged.
    pub fn gather(&mut self, id: u64) {
        let group = self.targets(id);
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]).filter(|_| group.len() > 1) else { return };
        let (kept, folder) = (o.kept, o.folder);
        let (mut before, mut after, mut passed) = (vec![], vec![], false);
        for x in group {
            if x == id {
                passed = true;
            } else if let Some(i) = self.index_of(x).filter(|i| !self.tabs[*i].pinned) {
                self.place_tab(x, kept, folder);
                let o = self.tabs.remove(i);
                if passed { after.push(o) } else { before.push(o) }
            }
        }
        let at = self.index_of(id).unwrap_or(0);
        self.tabs.splice(at + 1..at + 1, after);
        self.tabs.splice(at..at, before);
        self.arranged();
    }

    // Closing several tabs
    pub(super) fn close_tabs(&mut self, ids: Vec<u64>) {
        // The active tab goes last, so that the pages in between are not loaded for nothing.
        let (active, others): (Vec<_>, Vec<_>) = ids.into_iter().partition(|id| *id == self.active);
        for id in others.into_iter().chain(active) {
            self.close_tab(id);
        }
        self.arranged();
    }
    /// Tabs of the current space that are neither pinned nor essential.
    pub(super) fn unpinned(&self) -> Vec<u64> {
        self.tabs.iter().filter(|o| self.is_listed(o) && !o.kept).map(|o| o.id).collect()
    }
    pub(super) fn others(&self, id: u64) -> Vec<u64> {
        let stay = self.targets(id);
        self.unpinned().into_iter().filter(|x| !stay.contains(x)).collect()
    }
    pub(super) fn below(&self, id: u64) -> Vec<u64> {
        let unpinned = self.unpinned();
        self.listed_tabs().into_iter().skip_while(|x| *x != id).skip(1).filter(|x| unpinned.contains(x)).collect()
    }
    /// Tabs with the same address as another one. The active, pinned or last used one stays.
    pub(super) fn duplicates(&self) -> Vec<u64> {
        let mut v: Vec<_> = self.tabs.iter().filter(|o| o.is_site() && (o.pinned || self.is_listed(o))).collect();
        let fixed = |o: &Tab| o.pinned || o.kept || o.id == self.active;
        v.sort_by_key(|o| (!fixed(o), self.usage.iter().position(|x| *x == o.id).unwrap_or(usize::MAX)));
        let mut known = HashSet::new();
        v.into_iter().filter(|o| !known.insert(o.url.as_str()) && !fixed(o)).map(|o| o.id).collect()
    }
    /// Closes the tabs that were not used for the time chosen in the settings. `hour` is in seconds.
    pub(super) fn close_old_tabs(&mut self, hour: u64) {
        let limit = self.data.settings.close_after * hour;
        if limit == 0 || self.small {
            return;
        }
        let now = store::now();
        for o in &mut self.tabs {
            if self.visible.contains(&o.id) || o.is_busy() || self.data.is_downloading(o.id) {
                o.used = now;
            }
        }
        let old = |o: &&Tab| !o.pinned && !o.kept && !o.has_input && o.glance_of.is_none() && o.used + limit <= now;
        let old: Vec<_> = self.tabs.iter().filter(old).map(|o| o.id).collect();
        if !old.is_empty() {
            self.close_tabs(old);
        }
    }

    // Folders
    pub(super) fn add_folder(&mut self, parent: u64, name: String) -> u64 {
        let id = self.data.next_id;
        self.data.next_id += 1;
        let uid = store::new_uid();
        self.folders.push(Folder { id, uid, name, parent, space: self.current_space, ..Default::default() });
        if let Some(f) = self.folder_mut(parent) {
            f.closed = false;
        }
        id
    }
    pub(super) fn folder_with(&mut self, id: u64) {
        let group = self.targets(id);
        let parent = self.index_of(id).map_or(0, |i| self.tabs[i].folder);
        let parent = self.folder(parent).filter(|f| f.feed.is_empty()).map_or(0, |f| f.id);
        let folder = self.add_folder(parent, t("new_folder"));
        for id in group {
            self.place_tab(id, true, folder);
        }
        self.selection.clear();
        self.arranged();
        self.open_editor(BarMode::RenameFolder(folder));
    }
    pub(super) fn new_folder(&mut self, parent: u64) {
        let id = self.add_folder(parent, t("new_folder"));
        self.arranged();
        self.open_editor(BarMode::RenameFolder(id));
    }
    pub(super) fn toggle_folder(&mut self, id: u64) {
        if let Some(f) = self.folder_mut(id) {
            f.closed = !f.closed;
        }
        self.arranged();
    }
    pub(super) fn ungroup(&mut self, id: u64) {
        let Some(parent) = self.folder(id).map(|f| f.parent) else { return };
        for o in self.tabs.iter_mut().filter(|o| o.folder == id) {
            o.folder = parent;
        }
        for f in self.folders.iter_mut().filter(|f| f.parent == id) {
            f.parent = parent;
        }
        self.folders.retain(|f| f.id != id);
        self.arranged();
    }
    pub(super) fn close_folder(&mut self, id: u64) {
        let family = self.family(id);
        self.folders.retain(|f| !family.contains(&f.id));
        let tabs = self.tabs.iter().filter(|o| family.contains(&o.folder)).map(|o| o.id).collect();
        self.close_tabs(tabs);
    }
    pub(super) fn move_to_folder(&mut self, id: u64, folder: u64) {
        for id in self.targets(id) {
            self.place_tab(id, true, folder);
        }
        self.selection.clear();
        self.arranged();
    }
    pub(super) fn move_folder(&mut self, id: u64, parent: u64) {
        if self.family(id).contains(&parent) {
            return;
        }
        if let Some(f) = self.folder_mut(id) {
            f.parent = parent;
        }
        self.arranged();
    }
    /// Folders of this space that can receive a tab, or the folder `except`, each with its path.
    pub(super) fn folder_choices(&self, except: Option<u64>) -> Vec<(u64, String)> {
        let family = except.map_or(vec![], |id| self.family(id));
        let own = |f: &&Folder| f.space == self.current_space && f.feed.is_empty() && !family.contains(&f.id);
        let path = |f: &Folder| {
            let (mut name, mut up) = (f.name.clone(), f.parent);
            while let Some(f) = self.folder(up) {
                (name, up) = (format!("{} \u{203A} {name}", f.name), f.parent);
            }
            (f.id, name)
        };
        self.folders.iter().filter(own).map(path).collect()
    }

    // Live folders
    pub(super) fn add_live_folder(&mut self, parent: u64, address: &str) {
        let Some(url) = parse_address(address) else { return };
        let id = self.add_folder(parent, host(&url).into());
        if let Some(f) = self.folder_mut(id) {
            f.feed = url;
        }
        self.arranged();
        self.refresh_feeds();
    }
    /// Reads the feeds that were not read for a while.
    pub fn refresh_feeds(&mut self) {
        let now = store::now();
        for f in self.folders.iter_mut().filter(|f| !f.feed.is_empty() && f.checked + FEED_DELAY <= now) {
            f.checked = now;
            window::read_feed(f.id, f.feed.clone());
        }
    }
    pub(super) fn refresh_folder(&mut self, id: u64) {
        if let Some(f) = self.folder_mut(id) {
            f.checked = 0;
        }
        self.refresh_feeds();
    }
    pub(super) fn feed_read(&mut self, id: u64, feed: Option<Feed>) {
        let Some(i) = self.folders.iter().position(|f| f.id == id) else { return };
        let f = &mut self.folders[i];
        f.failed = feed.is_none();
        let Some(feed) = feed else { return };
        if f.name == host(&f.feed) && !feed.title.is_empty() {
            f.name = feed.title.chars().take(60).collect();
        }
        let in_feed = |u: &str| feed.entries.iter().any(|e| e.url == u);
        // Entries that left the feed no longer need to be remembered.
        f.hidden.retain(|u| in_feed(u));
        let (space, hidden) = (f.space, f.hidden.clone());
        self.tabs.retain(|o| o.folder != id || o.page.is_some() || o.id == self.active || in_feed(&o.original));
        let known: HashSet<_> = self.tabs.iter().filter(|o| o.folder == id).map(|o| o.original.clone()).collect();
        let first = self.tabs.iter().position(|o| o.folder == id).unwrap_or(self.tabs.len());
        let mut tabs = vec![];
        for Entry { url, title } in feed.entries {
            if !known.contains(&url) && !hidden.contains(&url) {
                let tab =
                    SavedTab { id: self.data.next_id, url, title, kept: true, folder: id, space, ..Default::default() };
                self.data.next_id += 1;
                tabs.push(Tab::new(tab));
            }
        }
        self.tabs.splice(first..first, tabs);
        self.arranged();
    }
    /// An entry that leaves a live folder must not come back with the next reading.
    pub(super) fn hide_entry(&mut self, folder: u64, url: &str) {
        if let Some(f) = self.folder_mut(folder).filter(|f| !f.feed.is_empty() && !url.is_empty()) {
            f.hidden.push(url.into());
        }
    }

    // Names and icons
    pub(super) fn rename(&mut self, mode: BarMode, name: &str) {
        let name: String = name.trim().chars().take(80).collect();
        match mode {
            BarMode::RenameTab(id) => {
                if let Some(o) = self.tab_mut(id) {
                    // Without a name of its own, the tab follows the title of the page again.
                    o.custom_name.clear();
                    if o.name() != name {
                        o.custom_name = name;
                    }
                }
                self.title();
            }
            BarMode::RenameFolder(id) if !name.is_empty() => {
                if let Some(f) = self.folder_mut(id) {
                    f.name = name;
                }
            }
            _ => {}
        }
        self.arranged();
    }
    pub(super) fn set_icon(&mut self, mode: BarMode, icon: &str) {
        let place = match mode {
            BarMode::RenameTab(id) => self.tab_mut(id).map(|o| &mut o.icon),
            BarMode::RenameFolder(id) => self.folder_mut(id).map(|f| &mut f.icon),
            _ => None,
        };
        if let Some(x) = place {
            *x = icon.into();
        }
        self.arranged();
    }
    pub(super) fn name_and_icon(&self, mode: BarMode) -> (String, String) {
        let found = match mode {
            BarMode::RenameTab(id) => self.index_of(id).map(|i| (self.tabs[i].name(), self.tabs[i].icon.clone())),
            BarMode::RenameFolder(id) => self.folder(id).map(|f| (f.name.clone(), f.icon.clone())),
            BarMode::RenameTile(i) => self.tiles.get(i).map(|f| (ui::favorite_name(f).into(), String::new())),
            _ => None,
        };
        found.unwrap_or_default()
    }

    // Order of use
    pub(super) fn restore_usage(&mut self) {
        let mut v: Vec<_> = self.tabs.iter().map(|o| (o.id != self.active, std::cmp::Reverse(o.used), o.id)).collect();
        v.sort();
        self.usage = v.into_iter().map(|x| x.2).collect();
    }
    pub(super) fn mark_used(&mut self, id: u64) {
        self.usage.retain(|x| *x != id);
        self.usage.insert(0, id);
        if let Some(o) = self.tab_mut(id) {
            o.used = store::now();
        }
    }
    /// Moves the active tab up or down in its part of the list.
    pub(super) fn move_active(&mut self, d: i32) {
        let Some(i) = self.index_of(self.active) else { return };
        let o = &self.tabs[i];
        let same = |x: &Tab| {
            let place = (x.pinned, x.kept, x.folder) == (o.pinned, o.kept, o.folder);
            place && x.glance_of.is_none() && (o.pinned || x.space == o.space)
        };
        let group: Vec<_> = self.tabs.iter().enumerate().filter(|(_, x)| same(x)).map(|x| x.0).collect();
        let at = group.iter().position(|x| *x == i).unwrap_or(0) as i32 + d;
        if let Some(j) = usize::try_from(at).ok().and_then(|at| group.get(at)) {
            let o = self.tabs.remove(i);
            self.tabs.insert(*j, o);
            self.scroll_to(self.active);
            self.arranged();
        }
    }
}
