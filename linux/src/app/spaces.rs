//! Spaces: their accounts, sites, favorites and lock, and the tabs that follow them.
use super::*;

/// Time without a movement after which a new swipe can start.
const SWIPE_PAUSE: Duration = Duration::from_millis(250);

/// A space that was deleted with its tabs, kept to be opened again.
#[derive(Clone)]
pub struct DeletedSpace {
    pub space: Space,
    pub at: usize,
    pub tabs: Vec<SavedTab>,
    pub folders: Vec<Folder>,
    pub splits: Vec<Split>,
}

/// What happened to the list of spaces, so that every window renumbers its tabs.
#[derive(Clone, Copy)]
pub enum SpaceChange {
    Added(usize),
    Removed(usize),
    Moved(usize, usize),
}
impl SpaceChange {
    /// New place of a space. One that is gone gives its place to the previous one.
    pub fn place(self, n: usize) -> usize {
        match self {
            SpaceChange::Added(i) => n + (n >= i) as usize,
            SpaceChange::Removed(i) => n - (n > i || n == i && n > 0) as usize,
            SpaceChange::Moved(from, to) if n == from => to,
            SpaceChange::Moved(from, to) if n > from && n <= to => n - 1,
            SpaceChange::Moved(from, to) if n < from && n >= to => n + 1,
            SpaceChange::Moved(..) => n,
        }
    }
}

/// Why the password of the user was asked for.
#[derive(Clone, Copy)]
pub(super) enum Ask {
    Enter,
    /// Switches the lock of a space on or off.
    Lock(bool),
}
pub(super) struct Asking {
    pub id: u64,
    space: u64,
    why: Ask,
}

type Task = Box<dyn FnOnce(&Page)>;
/// A page without a tab, which only gives access to a profile of the engine.
pub(super) struct Service {
    pub id: u64,
    profile: Profile,
    page: Option<Page>,
    tasks: Vec<Task>,
    used: Instant,
}

#[derive(Default)]
pub(super) struct Swipe {
    distance: f32,
    done: bool,
    last: Option<Instant>,
}

/// Tells the engine which sites belong to a space.
pub(super) fn apply_sites(spaces: &[Space]) {
    let all = spaces.iter().flat_map(|e| e.sites.iter().map(|s| (s.clone(), e.id)));
    engine::ROUTES.set(all.collect());
}
/// Never the same twice, even after a space is gone, because it names a profile of the engine.
pub(super) fn new_space_id(spaces: &[Space]) -> u64 {
    let last = spaces.iter().map(|e| e.id).max().unwrap_or(0);
    store::now().max(last + 1)
}
fn profile_name(space: &Space) -> String {
    format!("space-{}", space.id)
}
/// Deletes the cookies and files of the separate accounts whose space is gone.
pub(super) fn forget_old_profiles(spaces: &[Space]) {
    let used: Vec<_> = spaces.iter().map(profile_name).collect();
    std::thread::spawn(move || {
        let all = std::fs::read_dir(store::profile_dir().join("engine"));
        for f in all.into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let is_ours = name.strip_prefix("space-").is_some_and(|n| n.parse::<u64>().is_ok());
            if is_ours && !used.contains(&name) {
                let _ = std::fs::remove_dir_all(f.path());
            }
        }
    });
}

impl App {
    fn space_index(&self, id: u64) -> Option<usize> {
        self.data.spaces.iter().position(|e| e.id == id)
    }
    pub(super) fn has_spaces(&self) -> bool {
        !self.private && !self.small
    }

    // Accounts
    pub(super) fn space_profile(&self, i: usize) -> Profile {
        match self.data.spaces.get(i) {
            _ if self.private => Profile::Private,
            Some(e) if e.separate => Profile::Named(profile_name(e)),
            _ => Profile::Shared,
        }
    }
    pub(super) fn profile_of(&self, o: &Tab) -> Profile {
        if o.is_app_page() && !self.private { Profile::Shared } else { self.space_profile(o.space) }
    }
    /// Space for a tab that a page opens: the current one, unless the page has other accounts.
    pub(super) fn space_beside(&self, opener: u64) -> usize {
        let opener = self.index_of(opener).map(|i| &self.tabs[i]).filter(|o| !o.is_app_page());
        let other = opener.filter(|o| self.space_profile(o.space) != self.space_profile(self.current_space));
        other.map_or(self.current_space, |o| o.space)
    }
    /// Keeps the pages in step with the space of their tab.
    pub(super) fn place_pages(&mut self) {
        let mut reloaded = false;
        for i in 0..self.tabs.len() {
            let o = &self.tabs[i];
            if o.page.is_none() {
                continue;
            }
            if o.profile != self.profile_of(o) {
                // A page cannot change accounts, so it loads again.
                reloaded |= self.visible.contains(&o.id);
                self.keep_downloading(i);
                self.tabs[i].unload();
                continue;
            }
            let (o, e) = (&self.tabs[i], self.data.spaces.get(self.tabs[i].space));
            let free = self.has_spaces() && !o.pinned && !o.kept && o.glance_of.is_none();
            let space = e.filter(|_| free).map_or(0, |e| e.id);
            // The shared profile knows the general folder.
            let general = if matches!(o.profile, Profile::Named(_)) { &self.data.settings.download_folder } else { "" };
            let own = e.map(|e| e.download_folder.as_str()).filter(|f| !f.is_empty() && !self.private);
            if let Some(p) = &o.page {
                p.place(space, own.unwrap_or(general));
            }
        }
        if reloaded {
            self.show_pages();
            self.layout();
        }
    }
    /// Runs `task` with a page of this profile, made for the occasion when no tab has one.
    pub(super) fn with_profile(&mut self, profile: Profile, task: impl FnOnce(&Page) + 'static) {
        if let Some(p) = self.tabs.iter().filter(|o| o.profile == profile).find_map(Tab::page) {
            return task(p);
        }
        if let Some(s) = self.data.services.iter_mut().find(|s| s.profile == profile) {
            s.used = Instant::now();
            match &s.page {
                Some(p) => task(p),
                None => s.tasks.push(Box::new(task)),
            }
            return;
        }
        let Some(env) = self.data.env.clone() else { return };
        let id = self.data.next_id;
        self.data.next_id += 1;
        if engine::create_controller(&env, self.page_host, id, &profile).is_ok() {
            let tasks: Vec<Task> = vec![Box::new(task)];
            self.data.services.push(Service { id, profile, page: None, tasks, used: Instant::now() });
        }
    }
    pub(super) fn service_ready(&mut self, id: u64, c: Option<View>) {
        let page = c.zip(self.data.env.clone()).map(|(c, env)| Page::new(c, &env, id, true));
        let Some(i) = self.data.services.iter().position(|s| s.id == id) else { return };
        let Some(page) = page else { return drop(self.data.services.remove(i)) };
        let s = &mut self.data.services[i];
        for task in s.tasks.drain(..) {
            task(&page);
        }
        (s.page, s.used) = (Some(page), Instant::now());
    }
    /// Closes the service pages that have been idle for a while.
    pub(super) fn close_services(&mut self) {
        self.data.services.retain(|s| s.used.elapsed() < Duration::from_secs(30));
    }
    /// Profiles of the spaces with their own accounts, even deleted ones that can still come back.
    pub(super) fn named_profiles(&self) -> Vec<Profile> {
        let deleted = self.data.closed.iter().filter_map(|c| match c {
            Closed::Space(d) => Some(&d.space),
            _ => None,
        });
        let all = self.data.spaces.iter().chain(deleted).filter(|e| e.separate);
        all.map(|e| Profile::Named(profile_name(e))).collect()
    }
    /// The engine keeps extensions per profile, so those of the spaces follow the shared one.
    /// `gone` holds those that were just removed.
    pub(super) fn match_extensions(&mut self, gone: &[String]) {
        for o in &self.tabs {
            let (Profile::Named(name), Some(p)) = (&o.profile, &o.page) else { continue };
            if self.data.matched.insert(name.clone()) {
                p.match_extensions(self.data.extensions.clone(), gone.to_vec());
            }
        }
    }

    // Settings of a space
    pub(super) fn search_engine(&self) -> SearchEngine {
        let s = &self.data.settings;
        let find = |name: &str| s.engines.iter().find(|x| x.name == name);
        let own = self.data.spaces.get(self.current_space).filter(|_| !self.private);
        let chosen = own.and_then(|e| find(&e.search_engine)).or_else(|| find(&s.search_engine));
        chosen.or(s.engines.first()).cloned().unwrap_or_else(|| Settings::default().engines.remove(0))
    }
    fn own_favorites(&self) -> Option<usize> {
        let i = self.current_space;
        (!self.private && self.data.spaces.get(i).is_some_and(|e| e.own_favorites)).then_some(i)
    }
    /// Favorites of the current space, or those that the other spaces share.
    pub(super) fn favorites(&self) -> &Vec<Favorite> {
        static NONE: Vec<Favorite> = Vec::new();
        match self.own_favorites() {
            Some(_) if self.is_locked() => &NONE,
            Some(i) => &self.data.spaces[i].favorites,
            None => &self.data.favorites,
        }
    }
    pub(super) fn favorites_mut(&mut self) -> &mut Vec<Favorite> {
        match self.own_favorites() {
            Some(i) => &mut self.data.spaces[i].favorites,
            None => &mut self.data.favorites,
        }
    }
    pub(super) fn show_favorites(&mut self) {
        self.measure_favorites();
        self.update_tiles();
        self.refresh_lists(FAVORITES_URL);
    }
    /// Messages of the settings page about the current space. Returns whether it was one of them.
    pub(super) fn space_setting(&mut self, id: u64, key: &str, v: &serde_json::Value) -> bool {
        let (text, on) = (v.as_str().unwrap_or("").to_string(), v.as_bool().unwrap_or(false));
        let i = self.current_space;
        match key {
            "separate" => self.data.spaces[i].separate = on,
            "space_search" => self.data.spaces[i].search_engine = text,
            "own_favorites" => {
                self.data.spaces[i].own_favorites = on;
                self.data.changed.favorites = true;
                self.show_favorites();
                self.layout();
            }
            "locked" => {
                // Nothing changes until the password of the user has recognized the user.
                self.ask(Ask::Lock(on));
                return true;
            }
            "add_site" => {
                if let Some(u) = parse_address(&text) {
                    self.give_site(host(&u).into(), i, true);
                }
                self.send(id, "sites", serde_json::json!(self.data.spaces[i].sites));
            }
            "remove_site" => self.give_site(text, i, false),
            "pick_space_folder" => {
                self.picking_for_space = true;
                window::pick_folder(self.hwnd);
                return true;
            }
            "reset_space_folder" => {
                self.data.spaces[i].download_folder.clear();
                self.send(id, "space_folder", "".into());
            }
            _ => return false,
        }
        self.data.dirty = true;
        // A settings page in another window follows.
        self.data.changed.settings = true;
        true
    }
    pub(super) fn space_folder_picked(&mut self, path: &str) {
        let i = self.current_space;
        self.data.spaces[i].download_folder = path.into();
        self.data.dirty = true;
        for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
            self.send(o.id, "space_folder", path.into());
        }
    }

    // Sites of a space
    /// Opens a site in this space from now on, or no longer.
    fn give_site(&mut self, site: String, space: usize, give: bool) {
        for e in &mut self.data.spaces {
            e.sites.retain(|s| *s != site);
        }
        if give && !site.is_empty() {
            self.data.spaces[space].sites.push(site);
        }
        apply_sites(&self.data.spaces);
    }
    pub(super) fn is_site_of(&self, url: &str, space: usize) -> bool {
        self.data.spaces.get(space).is_some_and(|e| e.sites.iter().any(|s| s == host(url)))
    }
    /// From the menu of a tab, which then goes to its new space.
    pub(super) fn send_site(&mut self, id: u64, space: usize) {
        let Some(url) = self.index_of(id).map(|i| self.tabs[i].url.clone()) else { return };
        let give = !self.is_site_of(&url, space);
        self.give_site(host(&url).into(), space, give);
        (self.data.dirty, self.data.changed.settings) = (true, true);
        if give && self.index_of(id).is_some_and(|i| self.tabs[i].space != space) {
            self.run(Action::MoveTo(id, space));
        }
    }
    /// A tab was about to open an address that belongs to another space.
    pub(super) fn routed(&mut self, id: u64, space: u64, url: String) {
        let (Some(i), Some(space)) = (self.index_of(id), self.space_index(space)) else { return };
        let shown = self.active == id;
        let o = &mut self.tabs[i];
        o.loading = false;
        if let Some(before) = o.page.as_ref().and_then(Page::address) {
            o.url = before;
            let new = self.add_tab(&url, Some(id));
            if let Some(o) = self.tab_mut(new) {
                o.space = space;
            }
            if shown {
                self.select(new);
            }
            return;
        }
        // Nothing was open in this tab, so the tab itself goes there.
        (o.url, o.space) = (url, space);
        if self.tabs[i].profile == self.space_profile(space) {
            self.place_pages();
            self.load(id);
        } else {
            self.tabs[i].unload();
        }
        if shown {
            self.active = 0;
            self.select(id);
        }
        self.data.dirty = true;
    }

    // Lock
    /// Whether the current space still hides its tabs.
    pub(super) fn is_locked(&self) -> bool {
        let e = self.data.spaces.get(self.current_space);
        self.has_spaces() && e.is_some_and(|e| e.locked && self.unlocked != Some(e.id))
    }
    pub(super) fn is_hidden(&self, o: &Tab) -> bool {
        let open = |e: &Space| o.space == self.current_space && self.unlocked == Some(e.id);
        let locked = self.data.spaces.get(o.space).is_some_and(|e| e.locked && !open(e));
        locked && self.has_spaces() && !o.pinned && !o.is_app_page()
    }
    fn ask(&mut self, why: Ask) {
        if self.asking.is_some() {
            return;
        }
        let e = &self.data.spaces[self.current_space];
        let (id, space, text) = (self.data.next_id, e.id, t("space_verify").replace("{0}", &e.name));
        self.data.next_id += 1;
        self.asking = Some(Asking { id, space, why });
        window::verify_user(self.hwnd, id, text);
    }
    pub(super) fn unlock(&mut self) {
        if self.is_locked() {
            self.ask(Ask::Enter);
        }
    }
    pub(super) fn lock_now(&mut self) {
        self.unlocked = None;
        self.show_space();
        self.show_favorites();
        self.layout();
    }
    /// Answer of the password of the user, `None` when this computer does not have it.
    pub(super) fn space_verified(&mut self, answer: Option<bool>) {
        let Some(asked) = self.asking.take() else { return };
        let Some(i) = self.space_index(asked.space) else { return };
        match asked.why {
            // Without the password of the user, nothing could ever open the space again.
            Ask::Enter if answer != Some(false) && i == self.current_space => {
                self.unlocked = Some(asked.space);
                self.show_space();
                self.show_favorites();
                self.layout();
            }
            Ask::Enter => {}
            Ask::Lock(on) => {
                let accepted = if on { answer == Some(true) } else { answer != Some(false) };
                if accepted {
                    self.data.spaces[i].locked = on;
                    if i == self.current_space {
                        self.unlocked = Some(asked.space);
                    }
                    (self.data.dirty, self.data.changed.settings) = (true, true);
                }
                let j = serde_json::json!({ "on": self.data.spaces[i].locked, "hello": answer.is_some() });
                for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
                    self.send(o.id, "locked", j.clone());
                }
            }
        }
    }

    // Moving between spaces
    /// Changes the current space, without choosing a tab.
    pub(super) fn enter_space(&mut self, i: usize) {
        if i == self.current_space || i >= self.data.spaces.len() {
            return;
        }
        let own = self.own_favorites().is_some();
        self.came_from = if i > self.current_space { 1.0 } else { -1.0 };
        (self.current_space, self.unlocked, self.scroll) = (i, None, 0.0);
        if own || self.own_favorites().is_some() {
            self.show_favorites();
        }
        self.refresh_theme();
    }
    pub(super) fn switch_space(&mut self, i: usize) {
        if i >= self.data.spaces.len() || i == self.current_space || self.private {
            return;
        }
        self.enter_space(i);
        self.show_space();
        self.data.dirty = true;
        self.unlock();
    }
    /// Shows the last tab used in the current space.
    fn show_space(&mut self) {
        let last = self.recent.get(self.current_space).copied().unwrap_or(0);
        let listed: Vec<u64> = self.tabs.iter().filter(|o| self.is_listed(o)).map(|o| o.id).collect();
        match listed.iter().find(|id| **id == last).or(listed.first()) {
            Some(id) => self.select(*id),
            None => self.deselect(),
        }
    }
    /// Horizontal wheel over the tab list, in units of 120 per notch.
    pub fn swipe(&mut self, distance: f32) {
        let s = &mut self.swipe;
        if s.last.is_none_or(|at| at.elapsed() > SWIPE_PAUSE) {
            *s = Swipe::default();
        }
        s.last = Some(Instant::now());
        s.distance += distance;
        // One movement of the fingers goes to the next space only.
        if !s.done && s.distance.abs() >= 100.0 {
            s.done = true;
            let d = s.distance.signum() as i32;
            self.run(Action::CycleSpace(d));
        }
    }

    // List of spaces
    pub(super) fn new_space(&mut self) {
        let n = self.data.spaces.len();
        if n >= MAX_SPACES {
            return;
        }
        let id = new_space_id(&self.data.spaces);
        self.data.spaces.push(Space { id, uid: store::new_uid(), ..default_space(n) });
        self.data.changed.layout = true;
        self.switch_space(n);
    }
    pub(super) fn move_space(&mut self, from: usize, to: usize) {
        let n = self.data.spaces.len();
        if from == to || from >= n || to >= n {
            return;
        }
        let e = self.data.spaces.remove(from);
        self.data.spaces.insert(to, e);
        self.spaces_changed(SpaceChange::Moved(from, to));
    }
    pub(super) fn delete_space(&mut self, i: usize) {
        if self.data.spaces.len() < 2 || i >= self.data.spaces.len() {
            return;
        }
        self.remove_space(i);
        self.open_popover(PopoverKind::Deleted);
    }
    /// Keeps what it had in `Data::closed`.
    pub(super) fn remove_space(&mut self, i: usize) {
        let space = self.data.spaces.remove(i);
        let deleted = DeletedSpace { space, at: i, tabs: vec![], folders: vec![], splits: vec![] };
        self.remember_closed(Closed::Space(deleted));
        self.spaces_changed(SpaceChange::Removed(i));
    }
    /// Opens a deleted space again where it was, with the tabs it had in every window.
    pub(super) fn restore_space(&mut self, d: DeletedSpace) {
        if self.data.spaces.len() >= MAX_SPACES {
            return self.remember_closed(Closed::Space(d));
        }
        let at = d.at.min(self.data.spaces.len());
        self.data.spaces.insert(at, d.space);
        self.spaces_changed(SpaceChange::Added(at));
        self.tabs.extend(d.tabs.into_iter().map(|o| Tab::new(SavedTab { space: at, ..o })));
        self.folders.extend(d.folders.into_iter().map(|f| Folder { space: at, ..f }));
        self.splits.extend(d.splits);
        self.switch_space(at);
    }
    pub(super) fn spaces_changed(&mut self, c: SpaceChange) {
        self.data.renumber(c);
        self.renumber(c);
        apply_sites(&self.data.spaces);
        self.data.changed.spaces = Some(c);
        self.data.dirty = true;
    }
    /// Follows a change of the list of spaces, which `Data` already has.
    pub(super) fn renumber(&mut self, c: SpaceChange) {
        let lost = if let SpaceChange::Removed(i) = c { self.leave_space(i) } else { false };
        let folders = self.folders.iter_mut().map(|f| &mut f.space);
        for n in self.tabs.iter_mut().map(|o| &mut o.space).chain(folders) {
            *n = c.place(*n);
        }
        let mut recent = vec![0; self.data.spaces.len()];
        for (i, id) in self.recent.iter().enumerate() {
            let gone = matches!(c, SpaceChange::Removed(gone) if gone == i);
            if let Some(r) = recent.get_mut(c.place(i)).filter(|_| !gone) {
                *r = *id;
            }
        }
        self.recent = recent;
        self.current_space = c.place(self.current_space);
        if lost {
            self.unlocked = None;
            self.show_space();
            self.show_favorites();
            self.refresh_theme();
            self.unlock();
        }
        self.layout();
        self.invalidate();
    }
    /// Gives the tabs of this space to its entry in `Data::closed`. Returns whether it was the current one.
    fn leave_space(&mut self, i: usize) -> bool {
        let gone: HashSet<u64> = self.tabs.iter().filter(|o| !o.pinned && o.space == i).map(|o| o.id).collect();
        let is_gone = |o: &Tab| gone.contains(&o.id) || o.glance_of.is_some_and(|p| gone.contains(&p));
        for n in 0..self.tabs.len() {
            if is_gone(&self.tabs[n]) {
                self.keep_downloading(n);
            }
        }
        let current = self.current_space == i;
        if gone.contains(&self.active) {
            self.deselect();
        }
        let (lost, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.tabs).into_iter().partition(is_gone);
        let (folders, others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.folders).into_iter().partition(|f| f.space == i);
        (self.tabs, self.folders) = (rest, others);
        let lost: Vec<_> = lost.iter().filter(|o| o.glance_of.is_none() && !o.is_home()).map(Tab::to_saved).collect();
        let splits = self.splits.iter().filter(|s| lost.iter().any(|o| o.split == s.id)).cloned();
        if let Some(Closed::Space(d)) = self.data.closed.last_mut() {
            d.splits.extend(splits);
            d.tabs.extend(lost);
            d.folders.extend(folders);
        }
        self.selection.clear();
        self.usage.retain(|id| !gone.contains(id));
        self.drop_small_splits();
        self.hide_preview();
        current
    }

    // Dragging a space button
    pub fn drag_space(&mut self, x: f32, y: f32) {
        let Some((from, start, moved)) = self.space_drag else { return };
        if !moved && (x - start).abs() < 6.0 {
            return;
        }
        let to = if let Zone::Space(to) = self.hit_test(x, y) { to } else { from };
        self.move_space(from, to);
        self.space_drag = Some((to, start, true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renumbers_spaces() {
        let all = |c: SpaceChange| (0..4).map(|n| c.place(n)).collect::<Vec<_>>();
        assert_eq!(all(SpaceChange::Added(1)), [0, 2, 3, 4]);
        assert_eq!(all(SpaceChange::Removed(0)), [0, 0, 1, 2]);
        assert_eq!(all(SpaceChange::Removed(2)), [0, 1, 1, 2]);
        assert_eq!(all(SpaceChange::Moved(0, 2)), [2, 0, 1, 3]);
        assert_eq!(all(SpaceChange::Moved(3, 1)), [0, 2, 3, 1]);
    }
}
