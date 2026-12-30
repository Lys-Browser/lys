//! Opening, closing, switching and sleeping tabs.
use super::{ui::DropPlace, *};

impl App {
    pub(super) fn add_tab(&mut self, url: &str, after: Option<u64>) -> u64 {
        let id = self.data.next_id;
        self.data.next_id += 1;
        let o = Tab::new(SavedTab { id, url: url.into(), space: self.current_space, ..Default::default() });
        // New tabs go to the top of the list, or to its end when it is a row. Links open right after their opener.
        let i = match after.and_then(|a| self.index_of(a)) {
            Some(i) if !self.tabs[i].pinned && !self.tabs[i].kept => i + 1,
            None if self.tabs_on_top() => {
                self.tabs.iter().rposition(|o| self.is_listed(o) && !o.kept).map_or(self.tabs.len(), |i| i + 1)
            }
            _ => self.tabs.iter().position(|o| self.is_listed(o) && !o.kept).unwrap_or(self.tabs.len()),
        };
        self.tabs.insert(i, o);
        self.data.dirty = true;
        id
    }
    pub(super) fn open_tab(&mut self, url: &str) {
        let id = self.add_tab(url, None);
        self.select(id);
    }
    pub(super) fn wake(&mut self, id: u64) {
        let (Some(env), host) = (self.data.env.clone(), self.host_of(id)) else { return };
        let Some(profile) = self.index_of(id).map(|i| self.profile_of(&self.tabs[i])) else { return };
        let Some(o) = self.tab_mut(id).filter(|o| !o.is_home()) else { return };
        o.last_used = Instant::now();
        if o.page.is_some() {
            o.state = TabState::Awake;
        } else if !o.creating {
            o.creating = engine::create_controller(&env, host, id, &profile).is_ok();
            o.profile = profile;
        }
    }
    fn leave_full_screen(&mut self) {
        if self.page_fullscreen {
            self.page_fullscreen = false;
            window::full_screen(self.hwnd, self.fullscreen);
        }
    }
    pub fn select(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        if self.is_in_panel(id) {
            return self.show_panel_page(id);
        }
        // A preview only shows with the page under it.
        if let Some(parent) = self.tabs[i].glance_of {
            return if self.active == parent { self.focus_glance() } else { self.select(parent) };
        }
        if self.active != id {
            self.leave_full_screen();
            self.hide_preview();
            if self.is_finding() {
                self.close_bar();
            }
            self.float_on_leave(self.active, id);
        }
        if !self.selection.contains(&id) {
            self.selection.clear();
        }
        if !self.tabs[i].pinned {
            self.enter_space(self.tabs[i].space);
            if self.recent.len() <= self.current_space {
                self.recent.resize(self.current_space + 1, 0);
            }
            self.recent[self.current_space] = id;
        }
        if self.is_hidden(&self.tabs[i]) {
            self.deselect();
            return self.unlock();
        }
        self.active = id;
        if self.tabs[i].is_home() {
            self.update_tiles();
        }
        self.mark_used(id);
        self.follow_side();
        self.show_pages();
        self.scroll_to(id);
        self.layout();
        match self.active_tab().and_then(Tab::page) {
            Some(p) => {
                // A window in the background must not take the focus.
                if !self.bar.open && window::is_front(self.hwnd) {
                    self.glance().and_then(Tab::page).unwrap_or(p).focus();
                }
                self.send_list(id);
            }
            // Keyboard shortcuts must keep working without a page.
            None if !self.bar.open && window::is_front(self.hwnd) => self.focus_window(),
            None => {}
        }
        self.title();
        self.show_requests();
        self.data.dirty = true;
        self.invalidate();
    }
    pub(super) fn title(&self) {
        window::set_title(self.hwnd, &self.active_tab().map_or(String::new(), |o| o.name()), self.private);
    }
    /// Leaves the window without an active tab.
    pub(super) fn deselect(&mut self) {
        self.leave_full_screen();
        self.active = 0;
        self.follow_side();
        self.show_pages();
        self.layout();
        self.title();
        self.focus_window();
        self.invalidate();
    }
    pub(super) fn focus_window(&self) {
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
    }
    pub(super) fn close_tab(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        if self.is_in_panel(id) {
            return self.end_panel_page(id);
        }
        if self.glance().is_some_and(|o| o.id == id) {
            return self.close_glance();
        }
        self.keep_downloading(i);
        let Some(o) = self.take_tab(id) else { return };
        self.pdfs.remove(&id);
        self.hide_entry(o.folder, &o.original);
        if !o.url.is_empty() && !o.is_app_page() && !o.only_downloads {
            let o = o.to_saved();
            self.remember_closed(Closed::Tab(o));
        }
        if self.small && self.tabs.is_empty() {
            window::close_soon(self.hwnd);
        }
    }
    /// Removes a tab, with its page, and shows another one.
    pub fn take_tab(&mut self, id: u64) -> Option<Tab> {
        self.index_of(id)?;
        let tab_order = self.tab_order();
        let partner = self.split_members(id).into_iter().find(|x| *x != id);
        if id == self.active {
            self.deselect();
        }
        // Its preview closes with it.
        if let Some(i) = self.tabs.iter().position(|o| o.glance_of == Some(id)) {
            self.keep_downloading(i);
            self.tabs.remove(i);
        }
        self.drop_sides(|s| s.tab == Some(id));
        let i = self.index_of(id)?;
        let mut o = self.tabs.remove(i);
        o.split = 0;
        self.selection.remove(&id);
        self.usage.retain(|x| *x != id);
        self.drop_small_splits();
        self.hide_preview();
        // Closing a sign-in popup must bring back the page that opened it.
        let opener = o.opener.filter(|x| tab_order.contains(x));
        if self.active == 0 {
            let p = tab_order.iter().position(|x| *x == id).unwrap_or(0);
            let neighbour = tab_order.get(p + 1).or(if p > 0 { tab_order.get(p - 1) } else { None });
            if let Some(n) = partner.or(opener).or(neighbour.copied()) {
                self.select(n);
            }
        } else if partner.is_some() {
            self.show_pages();
            self.layout();
        }
        self.scroll_by(0.0);
        self.data.dirty = true;
        Some(o)
    }
    /// Adds tabs that come from another window, at this position along the tab list.
    pub fn receive_tabs(&mut self, tabs: Vec<Tab>, at: Option<f32>) {
        let place = at.map(|at| self.drop_place(at));
        self.drop_at = None;
        let (first, mut last) = (place.as_ref().and_then(|p| p.index).unwrap_or(self.tabs.len()), 0);
        for (i, o) in tabs.into_iter().enumerate() {
            last = self.receive_tab(o, place.as_ref(), first + i);
        }
        self.select(last);
    }
    fn receive_tab(&mut self, mut o: Tab, place: Option<&DropPlace>, i: usize) -> u64 {
        (o.space, o.pinned, o.opener) = (self.current_space, false, None);
        (o.kept, o.folder) = place.map_or((false, 0), |p| (p.kept, p.folder));
        o.original = if o.kept { o.url.clone() } else { String::new() };
        if let Some(p) = o.page() {
            p.set_parent(self.page_host);
        }
        let id = o.id;
        self.tabs.insert(i, o);
        id
    }
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }
    pub fn space(&self) -> usize {
        self.current_space
    }
    pub(super) fn home_page(&self) -> Option<String> {
        parse_address(&self.data.settings.home_page).filter(|_| !self.private)
    }
    pub(super) fn closed(&mut self) -> &mut Vec<Closed> {
        if self.private { &mut self.private_closed } else { &mut self.data.closed }
    }
    /// Name of the command that opens the last closed tab or window.
    pub(super) fn reopen_name(&self) -> &'static str {
        match if self.private { self.private_closed.last() } else { self.data.closed.last() } {
            Some(Closed::Window(_)) => "reopen_window",
            Some(Closed::Space(_)) => "reopen_space",
            _ => "reopen_closed",
        }
    }
    pub(super) fn remember_closed(&mut self, o: Closed) {
        let v = self.closed();
        v.push(o);
        if v.len() > MAX_CLOSED_TABS {
            v.remove(0);
        }
    }
    pub(super) fn load(&mut self, id: u64) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]) else { return };
        let Some(p) = &o.page else { return };
        if o.url == SETTINGS_URL {
            p.html(&self.settings_html(include_str!("../../pages/settings.html")));
            self.data.wanted_setting = "";
        } else if o.url == WELCOME_URL {
            p.html(&self.settings_html(include_str!("../../pages/welcome.html")));
        } else if o.url == NEWS_URL {
            p.html(&self.settings_html(include_str!("../../pages/news.html")));
        } else if o.url == LEGAL_URL {
            p.html(&self.legal_html());
        } else if o.url == LIBRARY_URL {
            p.html(&self.library_html());
        } else if o.url == TASKS_URL {
            p.html(&self.page_html(include_str!("../../pages/tasks.html"), &o.url));
        } else if o.url == PDF_URL {
            p.html(&self.page_html(include_str!("../../pages/pdf.html"), &o.url));
        } else if o.is_app_page() {
            p.html(&self.page_html(include_str!("../../pages/lists.html"), &o.url));
        } else if !o.url.is_empty() {
            p.navigate(&o.url);
        }
    }
    pub(super) fn navigate(&mut self, url: String) {
        let a = self.active;
        let Some(o) = self.tab_mut(a) else { return self.open_tab(&url) };
        // App pages can change preferences, so they must never be navigated to a website.
        if o.is_app_page() && !o.is_home() {
            return self.open_tab(&url);
        }
        o.url = url;
        // Without a page, the address loads as soon as the engine has created one.
        if o.page.is_none() {
            return self.select(a);
        }
        self.load(a);
        self.invalidate();
    }
    /// Shows an app page, reusing its tab or the empty tab in front.
    pub(super) fn open_app_page(&mut self, url: &'static str) {
        // A private window only has its own downloads. Everything else belongs to normal windows.
        if self.small || self.private && url != DOWNLOADS_URL {
            return post(Event::OpenPage(url));
        }
        if let Some(id) = self.tabs.iter().find(|o| o.url == url).map(|o| o.id) {
            let e = self.current_space;
            if let Some(o) = self.tab_mut(id).filter(|o| !o.kept) {
                o.space = e;
            }
            self.select(id);
            self.load(id);
        } else if self.active_tab().is_some_and(Tab::is_home) {
            self.navigate(url.into());
        } else {
            self.open_tab(url);
        }
    }
    pub fn sleep_idle_tabs(&mut self) {
        // LYS_TEST_FAST_SLEEP turns minutes into seconds for testing.
        let step = if std::env::var_os("LYS_TEST_FAST_SLEEP").is_some() { 1 } else { 60 };
        let d = |m: u64| {
            if m == 0 { Duration::MAX } else { Duration::from_secs(m * step) }
        };
        // Long enough to switch back and forth between two tabs at full speed.
        let trim = Duration::from_millis(step * 500);
        let (mut v, mut x) = (d(self.data.settings.sleep_minutes), d(self.data.settings.unload_minutes));
        // Who chose that tabs never sleep keeps that choice.
        let (memory, battery) = privacy::savers(&self.data.settings);
        if memory || battery {
            v = if v == Duration::MAX { v } else { v.min(d(1)) };
            x = if x == Duration::MAX { x } else { x.min(d(10)) };
        }
        self.follow_battery();
        let awake = self.data.settings.awake_sites.clone();
        for o in self.tabs.iter_mut().filter(|o| o.page.is_some() && !self.visible.contains(&o.id)) {
            if o.is_busy() || self.data.is_downloading(o.id) || awake.iter().any(|h| h == host(&o.url)) {
                o.last_used = Instant::now();
                continue;
            }
            let e = o.last_used.elapsed();
            if e >= x && !o.has_input {
                o.unload();
            } else if e >= v && o.state == TabState::Awake {
                if let Some(p) = &o.page {
                    let _ = p.suspend(o.id);
                }
            } else if e >= trim && o.state == TabState::Awake {
                if let Some(p) = &o.page {
                    p.low_memory(true);
                }
            }
        }
        self.close_services();
        if self.translator.as_ref().is_some_and(Translator::is_idle) {
            self.translator = None;
        }
        self.close_old_tabs(if step == 1 { 1 } else { 3600 });
        self.refresh_feeds();
        self.invalidate();
    }
    pub fn stats(&self) -> String {
        let n = |e| self.tabs.iter().filter(|o| o.state == e).count();
        format!(
            "awake={} sleep={} unloaded={} {}",
            n(TabState::Awake),
            n(TabState::Asleep),
            n(TabState::Unloaded),
            BLOCKER.with(|b| b.borrow().stats())
        )
    }
}
