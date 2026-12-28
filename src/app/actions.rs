//! What buttons, shortcuts and menus do.
use super::*;

/// One line of a context menu.
pub enum MenuEntry {
    Command(Action, String),
    Menu(String, Vec<MenuEntry>),
    Line,
}
pub(super) fn entry(a: Action, text: &str) -> MenuEntry {
    MenuEntry::Command(a, t(text))
}

impl App {
    pub(super) fn run(&mut self, a: Action) {
        // A small window only has the page it was opened for.
        let for_normal =
            matches!(a, Action::NewTab | Action::ReopenClosed | Action::NewSpace | Action::OpenFavoriteInTab(_));
        if self.small && for_normal {
            return post_normal(Event::Action(a));
        }
        let active = self.active;
        // Every tab of a locked space waits for Windows Hello.
        if active == 0
            && self.is_locked()
            && matches!(a, Action::NewTab | Action::FocusAddress | Action::Home | Action::PasteAndGo)
        {
            return self.unlock();
        }
        match a {
            Action::NewTab => {
                if !self.active_tab().is_some_and(Tab::is_home) {
                    self.open_tab(HOME_URL);
                }
                self.open_search();
            }
            Action::NewWindow => post(Event::NewWindow(false)),
            Action::NewPrivateWindow => post(Event::NewWindow(true)),
            Action::Quit => post(Event::Quit),
            Action::FocusAddress if active == 0 => self.run(Action::NewTab),
            Action::FocusAddress => self.open_bar(),
            Action::FocusSearch => self.open_search(),
            Action::Home => match self.home_page() {
                Some(url) => self.navigate(url),
                None if self.active_tab().is_some_and(|o| !o.is_app_page()) => self.show_home(active),
                None => self.run(Action::NewTab),
            },
            Action::CloseTab(id) => self.close_tab(id),
            Action::CloseActive if self.glance().is_some() => self.close_glance(),
            Action::CloseActive => self.close_tab(active),
            Action::CloseSelected => self.close_tabs(self.selection.iter().copied().collect()),
            Action::CloseOthers(id) => self.close_tabs(self.others(id)),
            Action::CloseBelow(id) => self.close_tabs(self.below(id)),
            Action::CloseDuplicates => self.close_tabs(self.duplicates()),
            Action::CloseUnpinned => self.close_tabs(self.unpinned()),
            Action::MoveActive(d) => self.move_active(d),
            Action::ToggleKeep(id) => self.toggle_keep(id),
            Action::ResetTab(id) => self.reset_tab(id),
            Action::KeepAddress(id) => self.keep_address(id),
            Action::RenameTab(id) => self.open_editor(BarMode::RenameTab(id)),
            Action::RenameFolder(id) => self.open_editor(BarMode::RenameFolder(id)),
            Action::FolderWith(id) => self.folder_with(id),
            Action::NewFolder(parent) => self.new_folder(parent),
            Action::NewLiveFolder(parent) => self.open_editor(BarMode::Feed(parent)),
            Action::ToggleFolder(id) => self.toggle_folder(id),
            Action::RefreshFolder(id) => self.refresh_folder(id),
            Action::Ungroup(id) => self.ungroup(id),
            Action::CloseFolder(id) => self.close_folder(id),
            Action::MoveToFolder(id, folder) => self.move_to_folder(id, folder),
            Action::MoveFolder(id, parent) => self.move_folder(id, parent),
            Action::SplitWith(id) => self.split_with(id),
            Action::SplitSelected => self.split_selected(),
            Action::SplitNew => self.split_new(),
            Action::ArrangeSplit(layout) => self.arrange_split(layout),
            Action::LeaveSplit(id) => self.leave_split(id),
            Action::Unsplit(id) => self.unsplit(id),
            Action::CloseGlance => self.close_glance(),
            Action::OpenGlance => self.open_glance(false),
            Action::SplitGlance => self.open_glance(true),
            Action::OpenInMain => post_to(self.hwnd, Event::LeaveSmall),
            Action::FocusPart(d) => self.focus_part(d),
            Action::ReopenClosed => {
                let s = match self.closed().pop() {
                    Some(Closed::Tab(s)) => s,
                    Some(Closed::Window(w)) => return post(Event::ReopenWindow(w)),
                    Some(Closed::Space(d)) => return self.restore_space(d),
                    None => return,
                };
                let id = self.add_tab(&s.url, None);
                let e = s.space.min(self.data.spaces.len() - 1);
                let folder = self.folder(s.folder).map_or(0, |f| f.id);
                if let Some(o) = self.tab_mut(id) {
                    (o.title, o.space, o.kept, o.folder) = (s.title, e, s.kept, folder);
                    (o.original, o.custom_name, o.icon) = (s.original, s.name, s.icon);
                }
                self.select(id);
            }
            Action::Select(id) => self.select(id),
            Action::SelectNth(n) => {
                let v = self.tab_order();
                if let Some(id) = if n == 8 { v.last() } else { v.get(n) } {
                    self.select(*id);
                }
            }
            Action::Cycle(d) if self.data.settings.recent_order => self.cycle_recent(d),
            Action::Cycle(d) => {
                let v = self.tab_order();
                if v.is_empty() {
                    return;
                }
                let i = v.iter().position(|x| *x == active).unwrap_or(0) as i32;
                self.select(v[(i + d).rem_euclid(v.len() as i32) as usize]);
            }
            Action::ToggleSidebar if self.tabs_on_top() || self.small => {}
            Action::ToggleSidebar => {
                self.data.settings.collapsed = !self.data.settings.collapsed;
                self.data.dirty = true;
                self.data.changed.layout = true;
                self.scroll_by(0.0);
                self.layout();
            }
            Action::TogglePin(id) => {
                let (e, pin) = (self.current_space, !self.index_of(id).is_some_and(|i| self.tabs[i].pinned));
                for id in self.targets(id) {
                    self.place_tab(id, false, 0);
                    if let Some(o) = self.tab_mut(id) {
                        (o.pinned, o.space, o.original) = (pin, e, o.url.clone());
                    }
                }
                self.data.dirty = true;
                self.scroll_by(0.0);
            }
            Action::Unload(id) => {
                for id in self.targets(id) {
                    if self.data.is_downloading(id) {
                        continue;
                    }
                    if self.visible.contains(&id) {
                        self.deselect();
                    }
                    if let Some(o) = self.tab_mut(id) {
                        o.unload();
                    }
                }
            }
            Action::ToggleMute(id) => {
                if let Some(o) = self.tab_mut(id) {
                    if let Some(p) = &o.page {
                        o.muted = p.toggle_mute();
                    }
                }
            }
            Action::Duplicate(id) => {
                let Some(u) = self.index_of(id).map(|i| self.tabs[i].url.clone()) else { return };
                let n = self.add_tab(&u, Some(id));
                self.select(n);
            }
            Action::MoveTo(id, e) => {
                if e >= self.data.spaces.len() {
                    return;
                }
                let group = self.targets(id);
                if group.contains(&active) {
                    self.deselect();
                }
                for id in &group {
                    if !self.split_members(*id).iter().all(|x| group.contains(x)) {
                        self.leave_split(*id);
                    }
                    let kept = self.index_of(*id).is_some_and(|i| self.tabs[i].kept);
                    self.place_tab(*id, kept, 0);
                    if let Some(o) = self.tab_mut(*id) {
                        (o.space, o.pinned) = (e, false);
                    }
                }
                self.selection.clear();
                self.data.dirty = true;
            }
            Action::SwitchSpace(i) => self.switch_space(i),
            Action::CycleSpace(d) => {
                self.switch_space((self.current_space as i32 + d).rem_euclid(self.data.spaces.len() as i32) as usize)
            }
            Action::NewSpace if self.private => {}
            Action::NewSpace => self.new_space(),
            Action::DeleteSpace(i) => self.delete_space(i),
            Action::MoveSpace(i, to) => self.move_space(i, to),
            Action::SendSite(id, space) => self.send_site(id, space),
            Action::ChooseDefault => crate::desktop::choose_default_browser(),
            Action::CloseDefault => {
                self.data.settings.default_closed = true;
                self.bars_changed();
            }
            Action::Count(yes) => self.set_counted(yes),
            Action::Update => post(Event::Update),
            Action::CloseUpdate => {
                self.data.settings.update_closed = self.data.update.clone().unwrap_or_default();
                self.bars_changed();
            }
            Action::Unlock => self.unlock(),
            Action::LockNow => self.lock_now(),
            Action::ToggleCompact => {
                let compact = &mut self.data.settings.compact;
                *compact = if compact.is_empty() { "both".into() } else { String::new() };
                self.bars_changed();
            }
            Action::ToggleSidebarSide => {
                self.data.settings.sidebar_right = !self.data.settings.sidebar_right;
                self.bars_changed();
            }
            Action::TogglePanel(i) => self.toggle_panel(i),
            Action::RemovePanel(i) => {
                if let Some(url) = self.data.settings.panels.get(i).map(|p| p.url.clone()) {
                    self.remove_panel(&url);
                }
            }
            Action::KeepInPanel(id) => self.tab_to_panel(id),
            Action::CloseAside => self.close_aside(),
            Action::AsideToTab => self.aside_to_tab(),
            Action::ReloadAside => self.reload_aside(),
            Action::OpenLibrary => self.toggle_library(),
            Action::Player(key) => self.press_player(key),
            Action::ShowPlayer => self.show_player(),
            Action::OpenSettings => self.open_app_page(SETTINGS_URL),
            Action::ManageProfiles => self.open_settings("profiles"),
            Action::OpenHistory => self.open_app_page(HISTORY_URL),
            Action::OpenDownloads => self.open_app_page(DOWNLOADS_URL),
            Action::OpenFavorites => self.open_app_page(FAVORITES_URL),
            Action::Tool(x) => self.run_tool(x),
            Action::Find => self.find(),
            Action::FindStep(forward) => self.find_step(forward),
            Action::OpenReading => self.open_app_page(READING_URL),
            Action::OpenTasks => self.open_app_page(TASKS_URL),
            Action::FavoriteAllTabs => self.favorite_all_tabs(),
            Action::ToggleReading(id) => self.toggle_reading(id),
            Action::SendTab(id, device) => self.send_tab(id, device),
            Action::ShareSpace(i) => self.share_space(i),
            Action::ShareFolder(id) => self.share_folder(id),
            Action::ShareSplit(id) => self.share_split(id),
            Action::OpenFavorite(i) | Action::OpenFavoriteInTab(i)
                if self.favorites().get(i).is_some_and(|f| !f.folder.is_empty()) =>
            {
                self.toggle_popover(PopoverKind::Folder(i, 1))
            }
            Action::OpenFolder(i) => {
                if let Some(name) = self.favorites().get(i).and_then(|f| f.folder.first().cloned()) {
                    let v: Vec<_> =
                        self.favorites().iter().filter(|f| f.folder.first() == Some(&name)).cloned().collect();
                    self.open_all(&v);
                }
            }
            Action::OpenFavorite(i) => {
                if let Some(u) = self.favorites().get(i).map(|f| f.url.clone()) {
                    self.navigate(u);
                }
            }
            Action::OpenFavoriteInTab(i) => {
                if let Some(u) = self.favorites().get(i).map(|f| f.url.clone()) {
                    self.open_in_background(&u);
                }
            }
            Action::OpenTile(i) => {
                if let Some(u) = self.tiles.get(i).map(|f| f.url.clone()) {
                    self.navigate(u);
                }
            }
            Action::OpenTileInTab(i) => {
                if let Some(u) = self.tiles.get(i).map(|f| f.url.clone()) {
                    self.open_in_background(&u);
                }
            }
            Action::AddTile => self.open_editor(BarMode::AddTile),
            Action::RenameTile(i) => self.open_editor(BarMode::RenameTile(i)),
            Action::RemoveTile(i) => {
                if i < self.tiles.len() {
                    self.change_tiles(|v| drop(v.remove(i)));
                }
            }
            Action::CustomizeHome => {
                self.open_settings("home");
            }
            Action::RemoveFavorite(i) => {
                if i < self.favorites().len() {
                    self.favorites_mut().remove(i);
                    self.favorites_changed();
                }
            }
            Action::ToggleFavorite => {
                let Some((url, title)) = self.active_tab().filter(|o| o.is_site()).map(|o| (o.url.clone(), o.name()))
                else {
                    return;
                };
                match self.favorite_index(&url) {
                    Some(i) => drop(self.favorites_mut().remove(i)),
                    None => self.favorites_mut().push(Favorite { url, title, folder: vec![], tags: vec![] }),
                }
                self.favorites_changed();
            }
            Action::ToggleFavoritesBar => {
                self.data.settings.show_favorites = !self.data.settings.show_favorites;
                self.data.changed.settings = true;
                self.data.dirty = true;
                self.layout();
            }
            Action::ToggleTabsTop => {
                self.data.settings.tabs_top = !self.data.settings.tabs_top;
                self.data.changed.settings = true;
                self.data.dirty = true;
                self.scroll = 0.0;
                self.scroll_to(active);
                self.layout();
            }
            Action::OpenDownload(id) => match self.data.downloads.iter().find(|d| d.saved.id == id) {
                Some(d) if window::open_file(&d.saved.path) => {}
                _ => self.open_app_page(DOWNLOADS_URL),
            },
            Action::TogglePopover(k) => self.toggle_popover(k),
            Action::ToggleBlocker => {
                let Some(h) = self.active_tab().filter(|o| o.is_site()).map(|o| host(&o.url).to_string()) else {
                    return;
                };
                if let Some(i) = self.data.settings.allowed_sites.iter().position(|x| *x == h) {
                    self.data.settings.allowed_sites.remove(i);
                } else {
                    self.data.settings.allowed_sites.push(h);
                }
                self.close_popover();
                privacy::apply(&self.data.settings);
                self.data.changed.settings = true;
                self.data.dirty = true;
                self.load(active);
            }
            Action::PickElement => self.pick_element(),
            Action::ShowHidden => self.show_hidden(),
            Action::ToggleAwake(id) => self.toggle_awake(id),
            Action::OpenSitePanel => self.open_site_panel(),
            Action::PasteAndGo => self.paste_and_go(),
            Action::CopyCleanLink(id) => {
                if let Some(i) = self.index_of(id) {
                    window::copy_text(self.hwnd, &links::clean(&self.tabs[i].url));
                }
            }
            Action::ToggleSiteDarkening => {
                let Some(h) = self.active_tab().filter(|o| o.is_site()).map(|o| host(&o.url).to_string()) else {
                    return;
                };
                let sites = &mut self.data.settings.light_sites;
                match sites.iter().position(|x| *x == h) {
                    Some(i) => drop(sites.remove(i)),
                    None => sites.push(h),
                }
                self.apply_darkening();
                (self.data.dirty, self.data.changed.settings) = (true, true);
            }
            Action::SetTheme(theme) => self.set_from_bar(serde_json::json!({ "key": "theme", "value": theme })),
            Action::ToggleSetting(key) => self.toggle_setting(key),
            Action::ShowSetting(title) => {
                self.data.wanted_setting = title;
                self.open_app_page(SETTINGS_URL);
            }
            Action::AnswerPermission(allow, remember) => self.answer_permission(allow, remember),
            Action::SetPermission(kind, allow) => self.set_permission(kind, allow),
            Action::AskClearSite => {
                self.site.confirming = true;
                self.refresh_site_panel();
            }
            Action::AskClearLocal => {
                self.run(Action::OpenSitePanel);
                self.run(Action::AskClearSite);
            }
            Action::ClearSite => self.clear_site(),
            Action::OpenPermissions => self.open_settings("permissions"),
            Action::OpenLogins => {
                self.toggle_popover(if self.offered().is_some() { PopoverKind::SaveLogin } else { PopoverKind::Logins })
            }
            Action::FillLogin(i) => self.fill_login(i),
            Action::SaveLogin => self.save_login(),
            Action::DismissLogin => self.offer = None,
            Action::NeverSaveLogins => self.never_save_logins(),
            Action::ManageLogins => self.open_settings("passwords"),
            Action::OpenExtension(i) => self.open_extension(i),
            Action::OpenExtensionOptions(i) => self.open_options(i),
            Action::PinExtension(i) => self.pin_extension(i),
            Action::ForgetDownload(id) => self.download_message("remove", id),
            Action::RemoveSiteApp(i) => {
                self.remove_site(i);
                self.say("\u{E73E}", "site_removed", vec![]);
            }
            Action::ManageExtensions => self.open_settings("extensions"),
            Action::GetExtension => self.get_extension(),
            Action::AddExtension => self.add_extension(),
            Action::RefuseExtension => self.refuse_extension(),
            Action::FullScreen => {
                self.fullscreen = !self.fullscreen;
                window::full_screen(self.hwnd, self.fullscreen || self.page_fullscreen);
                self.layout();
            }
            Action::Back | Action::Forward | Action::Reload => {
                let Some(o) = self.tab_mut(active) else { return };
                // The warning of the HTTPS-only mode has an address, which is tried again.
                if a == Action::Reload && !o.loading && o.insecure.take().is_some() {
                    return self.load(active);
                }
                let (loading, internal) = (o.loading, o.is_app_page());
                // A small window has no tab list to come back from a page that opened over another one.
                if self.small && a == Action::Back && !self.can_go(true) && self.tabs.len() > 1 {
                    return self.close_tab(active);
                }
                let Some(p) = self.active_tab().and_then(Tab::page) else { return };
                unsafe {
                    let _ = match a {
                        Action::Back => p.web.GoBack(),
                        Action::Forward => p.web.GoForward(),
                        _ if loading => p.web.Stop(),
                        _ if internal => Ok(()),
                        _ => p.web.Reload(),
                    };
                }
            }
        }
    }

    /// The sidebar or the toolbar has moved.
    pub(super) fn set_counted(&mut self, yes: bool) {
        crate::census::set_answer(yes);
        self.data.counted = Some(yes);
        self.bars_changed();
    }
    pub(super) fn bars_changed(&mut self) {
        (self.data.dirty, self.data.changed.settings) = (true, true);
        self.close_popover();
        self.hide_part();
        self.scroll_by(0.0);
        self.layout();
        self.invalidate();
    }

    pub(super) fn tab_menu(&self, o: &Tab) -> Vec<MenuEntry> {
        let (id, group) = (o.id, self.targets(o.id));
        let mut v = vec![];
        // With several tabs selected, each command says how many it applies to.
        let many = |a, text: &str| {
            let text = if group.len() > 1 { format!("{} ({})", t(text), group.len()) } else { t(text) };
            MenuEntry::Command(a, text)
        };
        let single = group.len() == 1;
        if !o.is_app_page() && !self.private && !self.small {
            v.push(many(Action::ToggleKeep(id), if o.kept { "unpin_tab" } else { "pin_tab" }));
            v.push(many(Action::TogglePin(id), if o.pinned { "unpin" } else { "pin" }));
            if single && (o.kept || o.pinned) && o.original != o.url {
                v.push(entry(Action::ResetTab(id), "reset_tab"));
                v.push(entry(Action::KeepAddress(id), "keep_address"));
            }
            if single && o.is_site() && !self.has_panel(&o.url) {
                v.push(entry(Action::KeepInPanel(id), "keep_in_panel"));
            }
            if !o.pinned {
                let mut folders = vec![entry(Action::FolderWith(id), "new_folder")];
                let others = self.folder_choices(None).into_iter().filter(|f| f.0 != o.folder);
                folders.extend(others.map(|(f, name)| MenuEntry::Command(Action::MoveToFolder(id, f), name)));
                if o.folder != 0 {
                    folders.push(entry(Action::MoveToFolder(id, 0), "leave_folder"));
                }
                v.push(MenuEntry::Menu(t("folder"), folders));
            }
        }
        if single && !self.small {
            v.push(entry(Action::RenameTab(id), "rename_tab"));
        }
        if single && o.is_site() && !self.private {
            let name = if self.is_kept_awake(&o.url) { "let_sleep" } else { "keep_awake" };
            v.push(entry(Action::ToggleAwake(id), name));
        }
        v.push(MenuEntry::Line);
        if !single && group.len() <= split::MAX_PANES {
            v.push(many(Action::SplitSelected, "split_view"));
        }
        if single && self.can_split(id) {
            v.push(entry(Action::SplitWith(id), "split_with"));
        }
        if single && id == self.active {
            v.push(entry(Action::SplitNew, "split_new"));
        }
        if o.split != 0 {
            v.push(entry(Action::LeaveSplit(id), "split_leave"));
            v.push(entry(Action::Unsplit(id), "split_end"));
        }
        v.push(MenuEntry::Line);
        if !o.is_app_page() {
            if single {
                v.push(entry(Action::Duplicate(id), "duplicate"));
                if o.is_site() {
                    v.push(entry(Action::CopyCleanLink(id), "copy_clean_link"));
                    let name = if self.is_to_read(&o.url) { "read_later_remove" } else { "read_later" };
                    v.push(entry(Action::ToggleReading(id), name));
                }
            }
            if single {
                v.extend(self.sharing_entries(o));
            }
            if single && o.page.is_some() {
                v.push(entry(Action::ToggleMute(id), if o.muted { "unmute" } else { "mute" }));
            }
            if !single || o.page.is_some() {
                v.push(many(Action::Unload(id), "put_to_sleep"));
            }
        }
        if !o.pinned && !self.private && !self.small && self.data.spaces.len() > 1 {
            let others = self.data.spaces.iter().enumerate().filter(|(i, _)| *i != o.space);
            let others = others.map(|(i, e)| MenuEntry::Command(Action::MoveTo(id, i), e.name.clone())).collect();
            v.push(MenuEntry::Menu(t("move_to"), others));
            if single && o.is_site() {
                let name = |i: usize, e: &Space| {
                    let mark = if self.is_site_of(&o.url, i) { "\u{2713} " } else { "" };
                    MenuEntry::Command(Action::SendSite(id, i), format!("{mark}{}", e.name))
                };
                let spaces = self.data.spaces.iter().enumerate().map(|(i, e)| name(i, e)).collect();
                v.push(MenuEntry::Menu(t("always_open_in").replace("{0}", host(&o.url)), spaces));
            }
        }
        v.push(MenuEntry::Line);
        v.push(if single {
            entry(Action::CloseTab(id), "close_tab")
        } else {
            many(Action::CloseSelected, "close_tabs")
        });
        let below = if self.tabs_on_top() { "close_right" } else { "close_below" };
        let more = [
            (!self.others(id).is_empty(), Action::CloseOthers(id), "close_others"),
            (!self.below(id).is_empty(), Action::CloseBelow(id), below),
            (!self.duplicates().is_empty(), Action::CloseDuplicates, "close_duplicates"),
        ];
        let more: Vec<_> = more.into_iter().filter(|x| x.0).map(|x| entry(x.1, x.2)).collect();
        if !more.is_empty() {
            v.push(MenuEntry::Menu(t("close_more"), more));
        }
        v
    }
    fn folder_menu(&self, f: &Folder) -> Vec<MenuEntry> {
        let mut v = vec![entry(Action::RenameFolder(f.id), "rename_folder_icon")];
        if f.feed.is_empty() {
            v.push(entry(Action::NewFolder(f.id), "folder_inside"));
            v.push(entry(Action::NewLiveFolder(f.id), "new_live_folder"));
        } else {
            v.push(entry(Action::RefreshFolder(f.id), "folder_refresh"));
        }
        let choices = self.folder_choices(Some(f.id)).into_iter().filter(|x| x.0 != f.parent);
        let mut places: Vec<_> =
            choices.map(|(id, name)| MenuEntry::Command(Action::MoveFolder(f.id, id), name)).collect();
        if f.parent != 0 {
            places.push(entry(Action::MoveFolder(f.id, 0), "leave_folder"));
        }
        if !places.is_empty() {
            v.push(MenuEntry::Menu(t("move_to"), places));
        }
        v.extend(self.share_entry(Action::ShareFolder(f.id), "share_folder"));
        v.push(MenuEntry::Line);
        v.push(entry(Action::Ungroup(f.id), "folder_ungroup"));
        v.push(entry(Action::CloseFolder(f.id), "folder_close"));
        v
    }

    /// Context menu entries for a zone.
    pub fn menu(&self, z: Zone) -> Vec<MenuEntry> {
        let m = entry;
        match z {
            Zone::Tab(id) | Zone::Pinned(id) | Zone::CloseTab(id) | Zone::Sound(id) => {
                self.index_of(id).map_or(vec![], |i| self.tab_menu(&self.tabs[i]))
            }
            Zone::Folder(id) => self.folder(id).map_or(vec![], |f| self.folder_menu(f)),
            Zone::Space(i) => {
                let i = if self.collapsed() { self.current_space } else { i };
                let mut v = vec![m(Action::NewSpace, "new_space"), m(Action::OpenSettings, "settings")];
                if i == self.current_space && self.data.spaces.get(i).is_some_and(|e| e.locked) {
                    let locked = self.is_locked();
                    let a = if locked { Action::Unlock } else { Action::LockNow };
                    v.push(m(a, if locked { "space_unlock" } else { "lock" }));
                }
                // A locked space opens first.
                if i == self.current_space && !self.is_locked() {
                    v.extend(self.share_entry(Action::ShareSpace(i), "share_space"));
                }
                v.push(MenuEntry::Line);
                if i > 0 {
                    v.push(m(Action::MoveSpace(i, i - 1), "space_before"));
                }
                if i + 1 < self.data.spaces.len() {
                    v.push(m(Action::MoveSpace(i, i + 1), "space_after"));
                }
                v.push(MenuEntry::Line);
                if self.data.spaces.len() > 1 {
                    v.push(m(Action::DeleteSpace(i), "delete_space"));
                }
                v
            }
            Zone::WebPanel(i) => {
                vec![m(Action::TogglePanel(i), "open"), MenuEntry::Line, m(Action::RemovePanel(i), "remove_panel")]
            }
            Zone::Address | Zone::HomeSearch => {
                let paste = self.paste_name().map(|name| MenuEntry::Command(Action::PasteAndGo, name));
                let mut v: Vec<_> = paste.into_iter().collect();
                if let Some(o) = self.active_tab().filter(|o| o.is_site()) {
                    v.push(m(Action::CopyCleanLink(o.id), "copy_clean_link"));
                }
                v.push(MenuEntry::Line);
                v.extend(self.menu(Zone::Nothing));
                v
            }
            Zone::Shield => {
                vec![
                    m(Action::ToggleBlocker, if self.is_site_allowed() { "block_site" } else { "allow_site" }),
                    m(Action::PickElement, "hide_element"),
                    m(Action::ShowSetting("blocker"), "blocker_settings"),
                ]
            }
            Zone::Extension(i) => {
                let mut v = vec![];
                if self.data.extensions.get(i).is_some_and(|x| crate::extensions::options(&x.id).is_some()) {
                    v.push(m(Action::OpenExtensionOptions(i), "extension_options"));
                }
                v.push(m(Action::PinExtension(i), "extension_hide"));
                v.push(m(Action::ManageExtensions, "extension_manage"));
                v
            }
            Zone::HomeTile(i) => {
                let mut v = vec![m(Action::OpenTileInTab(i), "open_in_new_tab")];
                if let Some(i) = self.tiles.get(i).and_then(|f| self.favorite_index(&f.url)) {
                    v.push(m(Action::RemoveFavorite(i), "remove_favorite"));
                }
                v.push(MenuEntry::Line);
                v.push(m(Action::RenameTile(i), "rename_site"));
                v.push(m(Action::RemoveTile(i), "remove_tile"));
                v.push(MenuEntry::Line);
                v.push(m(Action::CustomizeHome, "customize_home"));
                v
            }
            Zone::Favorite(i) if self.favorites().get(i).is_some_and(|f| !f.folder.is_empty()) => {
                vec![m(Action::OpenFolder(i), "open_all"), m(Action::OpenFavorites, "all_favorites")]
            }
            Zone::Favorite(i) => {
                vec![
                    m(Action::OpenFavoriteInTab(i), "open_in_new_tab"),
                    m(Action::RemoveFavorite(i), "remove_favorite"),
                ]
            }
            _ => {
                let mut v = vec![
                    m(Action::NewTab, "new_tab"),
                    m(Action::NewWindow, "new_window"),
                    m(Action::NewPrivateWindow, "new_private_window"),
                    m(Action::ReopenClosed, self.reopen_name()),
                    MenuEntry::Line,
                ];
                if !self.private && !self.small {
                    v.push(m(Action::NewFolder(0), "new_folder"));
                    v.push(m(Action::NewLiveFolder(0), "new_live_folder"));
                }
                v.push(m(Action::FavoriteAllTabs, "favorite_all_tabs"));
                if !self.unpinned().is_empty() {
                    v.push(m(Action::CloseUnpinned, "close_unpinned"));
                }
                v.push(MenuEntry::Line);
                if !self.tabs_on_top() && !self.small {
                    v.push(m(Action::ToggleSidebar, "toggle_sidebar"));
                    let right = self.data.settings.sidebar_right;
                    v.push(m(Action::ToggleSidebarSide, if right { "sidebar_left" } else { "sidebar_right" }));
                }
                if !self.small {
                    let hidden = !self.data.settings.compact.is_empty();
                    v.push(m(Action::ToggleCompact, if hidden { "show_bars" } else { "hide_bars" }));
                }
                v.push(m(Action::ToggleTabsTop, if self.data.settings.tabs_top { "tabs_left" } else { "tabs_top" }));
                v.push(m(
                    Action::ToggleFavoritesBar,
                    if self.data.settings.show_favorites { "hide_favorites" } else { "show_favorites" },
                ));
                v.push(m(Action::OpenSettings, "settings"));
                v
            }
        }
    }
}
