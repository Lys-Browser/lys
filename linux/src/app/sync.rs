//! Lists what Lys stores for the synchronization, and applies what the other computers have changed.
use super::*;
use crate::{
    account::{self, Account, Answer, Choices},
    sync::{self, Items, Outcome, Shadow},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Settings that only make sense on this computer, or that could surprise on another one.
const LOCAL_SETTINGS: [&str; 22] = [
    "backups",
    "battery_saver",
    "clear_on_close",
    "collapsed",
    "default_closed",
    "dns",
    "dns_url",
    "download_folder",
    "memory_saver",
    "news",
    "panel_width",
    "passwords_moved",
    "proxy",
    "proxy_mode",
    "proxy_script",
    "sidebar_width",
    "site_apps",
    "small_window",
    "text_size",
    "transparent",
    "update_closed",
    "updates",
];
/// Ordinary tabs of this computer that the others can see.
const MAX_OPEN: usize = 200;
/// Turns of the timer between two exchanges, and at most after failures.
const PAUSE: u32 = 2;
const LONGEST_PAUSE: u32 = 40;

#[derive(Default)]
pub struct SyncState {
    pub account: Option<Account>,
    pub shadow: Shadow,
    /// What was last saved, as items.
    pub items: Items,
    pub running: bool,
    /// Why the last exchange failed, or empty.
    pub(super) error: String,
    failures: u32,
    wait: u32,
    /// Messages that were shown, to tell the server.
    read: Vec<i64>,
}
impl SyncState {
    /// `lost` are the kinds of items whose file could not be read.
    pub(super) fn load(lost: &[&str]) -> Self {
        let Some(account) = Account::load() else { return Self::default() };
        let mut shadow: Shadow = store::load(sync::FILE).unwrap_or_default();
        shadow.forget(lost);
        engine::SHARE_SERVER.replace(account.server.clone());
        SyncState { account: Some(account), shadow, ..Default::default() }
    }
    pub(super) fn begin(&mut self, account: Account) {
        account.save();
        *self = SyncState { account: Some(account), ..Default::default() };
        self.save();
    }
    /// Forgets the account on this computer. What Lys stores stays, here and on the server.
    pub(super) fn end(&mut self, why: &str) {
        for f in [account::FILE, sync::FILE] {
            let _ = std::fs::remove_file(store::profile_dir().join(f));
        }
        *self = SyncState { error: why.into(), ..Default::default() };
        engine::SHARE_SERVER.take();
    }
    fn save(&self) {
        if let Ok(o) = serde_json::to_vec(&self.shadow) {
            store::write(sync::FILE, &o);
        }
    }
    /// Whether it is time for an exchange. Called regularly.
    pub fn is_due(&mut self) -> bool {
        self.wait = self.wait.saturating_sub(1);
        self.account.is_some() && !self.running && self.wait == 0
    }
}

/// Everything that a thread needs for one exchange.
pub struct Job {
    account: Account,
    choices: Choices,
    items: Items,
    shadow: Shadow,
    read: Vec<i64>,
    plain: bool,
}
impl Job {
    pub fn device(&self) -> i64 {
        self.account.device
    }
    pub fn run(self) -> Answer<Outcome> {
        let r = sync::Request {
            key: &self.account.key,
            choices: self.choices,
            local: self.items,
            read: self.read,
            plain: self.plain,
            now: store::now(),
        };
        sync::run(r, self.shadow, |q| self.account.ask("POST", "/v1/sync", q))
    }
}

fn name_of(uid: u64) -> String {
    if uid == 0 { String::new() } else { format!("{uid:016x}") }
}
fn uid_of(name: &str) -> u64 {
    u64::from_str_radix(name, 16).unwrap_or(0)
}
pub(super) fn text(v: &Value, longest: usize) -> String {
    let clean = v.as_str().unwrap_or_default().chars().filter(|c| !c.is_control());
    clean.take(longest).collect()
}
/// Nothing but ordinary pages comes from another computer.
pub(super) fn web_address(v: &Value) -> Option<&str> {
    v.as_str().filter(|u| u.len() < 8192 && store::is_web(u))
}
pub(super) fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

type Changed = BTreeMap<String, Option<Value>>;
/// Items of one kind among the changes, without the start of their names.
fn of_kind<'a>(c: &'a Changed, kind: &'a str) -> impl Iterator<Item = (&'a str, Option<&'a Value>)> {
    c.iter().filter_map(move |(k, v)| Some((k.strip_prefix(kind)?, v.as_ref())))
}
fn order_of<'a>(c: &'a Changed, what: &str) -> Option<HashMap<String, usize>> {
    c.get(&format!("order/{what}"))?.as_ref().map(ranks)
}
fn ranks(v: &Value) -> HashMap<String, usize> {
    sync::list(v).into_iter().enumerate().map(|(i, x)| (x, i)).collect()
}
/// Puts the elements that have a rank in this order, in the places that they already share.
fn arrange<T>(v: &mut Vec<T>, rank: impl Fn(&T) -> Option<usize>) {
    let mut all: Vec<Option<T>> = std::mem::take(v).into_iter().map(Some).collect();
    let is_ranked = |x: &Option<T>| x.as_ref().is_some_and(|x| rank(x).is_some());
    let places: Vec<usize> = (0..all.len()).filter(|i| is_ranked(&all[*i])).collect();
    let mut ranked: Vec<T> = places.iter().filter_map(|i| all[*i].take()).collect();
    ranked.sort_by_key(&rank);
    for (i, x) in places.into_iter().zip(ranked) {
        all[i] = Some(x);
    }
    v.extend(all.into_iter().flatten());
}

/// Folders and tabs that some window already has.
pub struct Known {
    folders: HashSet<u64>,
    tabs: HashSet<u64>,
}
impl Known {
    pub fn new(windows: &[SavedWindow]) -> Self {
        Known {
            folders: windows.iter().flat_map(|w| &w.folders).map(|f| f.uid).collect(),
            tabs: windows.iter().flat_map(|w| &w.tabs).map(|o| o.uid).collect(),
        }
    }
}

pub(super) fn change_space(e: &mut Space, v: &Value) {
    let number = |name: &str, max: f64| v[name].as_f64().unwrap_or(0.0).clamp(0.0, max) as f32;
    e.name = text(&v["name"], 40);
    e.icon = v["icon"].as_u64().unwrap_or(0) as usize % 10;
    (e.hue, e.intensity, e.grain) = (number("hue", 360.0), number("intensity", 180.0), number("grain", 100.0));
    let colors = v["colors"].as_array().into_iter().flatten().filter_map(Value::as_f64);
    e.colors = colors.take(2).map(|h| h.clamp(0.0, 360.0) as f32).collect();
    let is = |name: &str| v[name] == true;
    (e.separate, e.own_favorites, e.locked) = (is("separate"), is("own_favorites"), is("locked"));
    e.sites = sync::list(&v["sites"]);
    e.search_engine = text(&v["search_engine"], 40);
}

impl Data {
    /// What this computer shares. A history that is erased each time Lys closes stays here.
    fn choices(&self) -> Choices {
        let mut c = self.sync.account.as_ref().map(|a| a.choices).unwrap_or_default();
        c.history &= !self.settings.clear_on_close.iter().any(|k| k == "history");
        c
    }
    /// What Lys stores, one item at a time.
    pub fn list_items(&self, windows: &[SavedWindow]) -> Items {
        let mut v = Items::new();
        let Some(a) = &self.sync.account else { return v };
        if let Ok(Value::Object(settings)) = serde_json::to_value(&self.settings) {
            for (name, mut x) in settings {
                if LOCAL_SETTINGS.contains(&name.as_str()) || name == "home_background" && x == "picture" {
                    continue;
                }
                if name == "reader" {
                    // Each computer has its own voices.
                    x["voice"] = "".into();
                }
                v.insert(format!("setting/{name}"), x);
            }
        }

        let lists = std::iter::once((0, &self.favorites)).chain(self.spaces.iter().map(|e| (e.uid, &e.favorites)));
        for (uid, list) in lists.filter(|x| !x.1.is_empty()) {
            let owner = if uid == 0 { "0".into() } else { name_of(uid) };
            for f in list {
                let x = json!({ "title": f.title, "folder": f.folder, "tags": f.tags });
                v.entry(format!("favorite/{owner}/{}", f.url)).or_insert(x);
            }
            v.insert(format!("order/favorite/{owner}"), list.iter().map(|f| f.url.as_str()).collect());
        }
        for x in &self.reading {
            v.insert(format!("reading/{}", x.url), json!({ "title": x.title, "time": x.time, "read": x.read }));
        }
        for x in &self.history {
            v.insert(format!("visit/{}", x.url), json!({ "title": x.title, "count": x.count, "time": x.time }));
        }

        let space = |i: usize| self.spaces.get(i).map_or(String::new(), |e| name_of(e.uid));
        for e in &self.spaces {
            let x = json!({
                "name": e.name, "icon": e.icon, "hue": e.hue, "intensity": e.intensity, "colors": e.colors,
                "grain": e.grain, "separate": e.separate, "sites": e.sites, "search_engine": e.search_engine,
                "own_favorites": e.own_favorites, "locked": e.locked,
            });
            v.insert(format!("space/{}", name_of(e.uid)), x);
        }
        v.insert("order/space".into(), self.spaces.iter().map(|e| name_of(e.uid)).collect());

        let (mut folder_order, mut tab_order, mut open) = (vec![], vec![], vec![]);
        for w in windows {
            let uid = |id: u64| w.folders.iter().find(|f| f.id == id).map_or(String::new(), |f| name_of(f.uid));
            for f in w.folders.iter().filter(|f| f.uid != 0) {
                let x = json!({
                    "name": f.name, "icon": f.icon, "parent": uid(f.parent), "space": space(f.space),
                    "feed": f.feed, "hidden": f.hidden,
                });
                v.insert(format!("folder/{}", name_of(f.uid)), x);
                folder_order.push(name_of(f.uid));
            }
            let is_live = |id: u64| w.folders.iter().any(|f| f.id == id && !f.feed.is_empty());
            for o in w.tabs.iter().filter(|o| !is_live(o.folder)) {
                let url = if o.original.is_empty() { &o.url } else { &o.original };
                if !o.pinned && !o.kept && o.folder == 0 {
                    let hidden = self.spaces.get(o.space).is_some_and(|e| e.locked);
                    if store::is_web(&o.url) && !hidden && open.len() < MAX_OPEN {
                        open.push(json!({ "url": o.url, "title": o.title }));
                    }
                } else if store::is_web(url) && o.uid != 0 {
                    let x = json!({
                        "url": url, "title": o.title, "name": o.name, "icon": o.icon, "pinned": o.pinned,
                        // An essential shows in every space.
                        "kept": o.kept, "space": if o.pinned { String::new() } else { space(o.space) },
                        "folder": uid(o.folder),
                    });
                    v.insert(format!("tab/{}", name_of(o.uid)), x);
                    tab_order.push(name_of(o.uid));
                }
            }
        }
        v.insert("order/folder".into(), folder_order.into());
        v.insert("order/tab".into(), tab_order.into());

        v.extend(self.sync.shadow.others.clone());
        if !a.choices.open {
            open.clear();
        }
        v.insert(format!("open/{}", a.device), json!({ "name": computer_name(), "tabs": open }));
        v
    }
    /// What the next exchange needs, unless there is no account or one is running.
    pub fn next_sync(&mut self) -> Option<Job> {
        let choices = self.choices();
        let first = default_space(0);
        let plain = matches!(&self.spaces[..], [e] if e.name == first.name && e.hue == first.hue);
        let s = &mut self.sync;
        let account = s.account.clone().filter(|_| !s.running && !s.items.is_empty())?;
        s.running = true;
        Some(Job { account, choices, items: s.items.clone(), shadow: s.shadow.clone(), read: s.read.clone(), plain })
    }
    /// The last exchange before Lys exits, if something was not sent.
    pub fn last_sync(&mut self) -> Option<Job> {
        self.sync.running = false;
        self.next_sync().filter(|j| j.shadow.is_late(&j.items, &j.choices))
    }
    /// Whether this answer is for the account that is still here, and worked.
    pub fn sync_ended(&mut self, device: i64, r: Answer<Outcome>) -> Option<Outcome> {
        let s = &mut self.sync;
        if s.account.as_ref().is_none_or(|a| a.device != device) {
            return None;
        }
        s.running = false;
        match r {
            Ok(o) => {
                (s.error, s.failures, s.wait) = (String::new(), 0, PAUSE);
                // The server has already deleted the ones of the last time.
                s.read = o.messages.iter().map(|m| m.0).collect();
                return Some(o);
            }
            Err(why) if why == "signed_out" => s.end("signed_out"),
            Err(why) => {
                s.failures += 1;
                s.wait = (PAUSE << s.failures.min(5)).min(LONGEST_PAUSE);
                s.error = why;
            }
        }
        None
    }
    /// The changes are applied and saved, so the next exchange can start from here.
    pub fn sync_applied(&mut self, mut shadow: Shadow, applied: &[&String]) {
        shadow.others = std::mem::take(&mut self.sync.shadow.others);
        self.sync.shadow = shadow;
        self.sync.shadow.settle(applied, &self.sync.items);
        self.sync.save();
    }
    pub fn rename_spaces(&mut self, renamed: &[(String, String)]) {
        for e in &mut self.spaces {
            if let Some((_, to)) = renamed.iter().find(|x| uid_of(&x.0) == e.uid) {
                e.uid = uid_of(to);
            }
        }
    }
    fn space_with(&self, uid: &str) -> Option<usize> {
        let uid = uid_of(uid);
        self.spaces.iter().position(|e| uid != 0 && e.uid == uid)
    }
    /// Number, name and open tabs of the other computers.
    pub(super) fn other_devices(&self) -> Vec<(i64, String, &Value)> {
        let own = self.sync.account.as_ref().map_or(0, |a| a.device);
        let all = self.sync.shadow.others.iter();
        let all = all.filter_map(|(k, v)| Some((k.strip_prefix("open/")?.parse().ok()?, v)));
        all.filter(|x| x.0 != own).map(|(id, v)| (id, text(&v["name"], 60), &v["tabs"])).collect()
    }
}

impl App {
    pub fn rename_items(&mut self, renamed: &[(String, String)]) {
        let all: HashMap<u64, u64> = renamed.iter().map(|x| (uid_of(&x.0), uid_of(&x.1))).collect();
        let uids = self.tabs.iter_mut().map(|o| &mut o.uid).chain(self.folders.iter_mut().map(|f| &mut f.uid));
        for uid in uids {
            *uid = all.get(uid).copied().unwrap_or(*uid);
        }
    }
    /// First part: what all windows share, except which spaces there are.
    pub fn apply_shared(&mut self, c: &Changed) {
        self.apply_settings(c);
        let mut restyled = false;
        for (uid, v) in of_kind(c, "space/") {
            if let (Some(i), Some(v)) = (self.data.space_with(uid), v) {
                change_space(&mut self.data.spaces[i], v);
                restyled = true;
            }
        }
        if restyled {
            spaces::apply_sites(&self.data.spaces);
            (self.data.changed.theme, self.data.changed.layout) = (true, true);
            self.refresh_theme();
        }

        let (mut read, mut open) = (false, false);
        for (url, v) in of_kind(c, "reading/") {
            read = true;
            self.data.reading.retain(|x| x.url != url);
            if let Some(v) = v.filter(|_| store::is_web(url)) {
                let (title, time) = (text(&v["title"], 500), v["time"].as_u64().unwrap_or(0));
                self.data.reading.push(Reading { url: url.into(), title, time, read: v["read"] == true });
            }
        }
        if read {
            self.data.reading.sort_by_key(|x| std::cmp::Reverse(x.time));
            self.reading_changed();
        }
        for (key, v) in c.iter().filter(|x| x.0.starts_with("open/")) {
            open = true;
            let others = &mut self.data.sync.shadow.others;
            match v {
                Some(v) => drop(others.insert(key.clone(), v.clone())),
                None => drop(others.remove(key)),
            }
        }
        self.apply_visits(c);
        if open {
            self.data.changed.history = true;
            self.refresh_lists(HISTORY_URL);
        }
        self.data.dirty = true;
        self.layout();
        self.invalidate();
    }
    fn apply_settings(&mut self, c: &Changed) {
        let Ok(mut all) = serde_json::to_value(&self.data.settings) else { return };
        let mut changed = false;
        for (name, v) in of_kind(c, "setting/") {
            let known = !LOCAL_SETTINGS.contains(&name) && all.get(name).is_some();
            let Some(mut v) = v.cloned().filter(|_| known) else { continue };
            // The picture is a file of this computer.
            if name == "home_background" && (all[name] == "picture" || v == "picture") {
                continue;
            }
            if name == "reader" && v.is_object() {
                v["voice"] = all[name]["voice"].clone();
            }
            let old = std::mem::replace(&mut all[name], v);
            // Another version of Lys can write it in another way.
            if serde_json::from_value::<Settings>(all.clone()).is_err() {
                all[name] = old;
            } else {
                changed = true;
            }
        }
        let Some(mut new) = serde_json::from_value::<Settings>(all).ok().filter(|_| changed) else { return };
        new.check();
        self.replace_settings(new);
        let open: Vec<_> = self.tabs.iter().filter(|o| o.url == SETTINGS_URL).map(|o| o.id).collect();
        for id in open {
            self.load(id);
        }
    }
    /// After the spaces, since some of them have their own list.
    pub fn apply_favorites(&mut self, c: &Changed) {
        let mut changed = false;
        for (name, v) in of_kind(c, "favorite/") {
            let Some((owner, url)) = name.split_once('/') else { continue };
            let Some(list) = self.favorites_of(owner) else { continue };
            changed = true;
            let Some(v) = v else {
                list.retain(|f| f.url != url);
                continue;
            };
            let (title, folder) = (text(&v["title"], 500), sync::list(&v["folder"]));
            let new = Favorite { url: url.into(), title, folder, tags: sync::list(&v["tags"]) };
            match list.iter_mut().find(|f| f.url == url) {
                Some(f) => *f = new,
                None => list.push(new),
            }
        }
        for (owner, v) in of_kind(c, "order/favorite/") {
            if let (Some(list), Some(v)) = (self.favorites_of(owner), v) {
                let ranks = ranks(v);
                arrange(list, |f| ranks.get(&f.url).copied());
                changed = true;
            }
        }
        if changed {
            self.favorites_changed();
        }
    }
    fn favorites_of(&mut self, owner: &str) -> Option<&mut Vec<Favorite>> {
        if owner == "0" {
            return Some(&mut self.data.favorites);
        }
        let i = self.data.space_with(owner)?;
        Some(&mut self.data.spaces[i].favorites)
    }
    fn apply_visits(&mut self, c: &Changed) {
        let changes: HashMap<&str, Option<&Value>> = of_kind(c, "visit/").collect();
        if changes.is_empty() {
            return;
        }
        let history = &mut self.data.history;
        history.retain(|x| !changes.contains_key(x.url.as_str()));
        for (url, v) in changes {
            if let Some(v) = v {
                let count = v["count"].as_u64().unwrap_or(1).min(u32::MAX as u64) as u32;
                let (title, time) = (text(&v["title"], 500), v["time"].as_u64().unwrap_or(0));
                history.push(Visit { url: url.into(), title, count, time });
            }
        }
        history.sort_by_key(|x| x.time);
        history.drain(..history.len().saturating_sub(MAX_HISTORY));
        self.data.changed.history = true;
        self.refresh_lists(HISTORY_URL);
        self.update_tiles();
    }
    /// Adds, removes or moves one space. The other windows have to follow before the next one.
    pub fn apply_next_space(&mut self, c: &Changed) -> bool {
        for (uid, v) in of_kind(c, "space/") {
            let Some(v) = v.filter(|_| uid_of(uid) != 0 && self.data.space_with(uid).is_none()) else { continue };
            let id = spaces::new_space_id(&self.data.spaces);
            let mut e = Space { id, uid: uid_of(uid), ..Default::default() };
            change_space(&mut e, v);
            self.data.spaces.push(e);
            self.spaces_changed(SpaceChange::Added(self.data.spaces.len() - 1));
            return true;
        }
        for (uid, _) in of_kind(c, "space/").filter(|x| x.1.is_none()) {
            if let Some(i) = self.data.space_with(uid).filter(|_| self.data.spaces.len() > 1) {
                self.remove_space(i);
                return true;
            }
        }
        let Some(ranks) = order_of(c, "space") else { return false };
        let now: Vec<u64> = self.data.spaces.iter().map(|e| e.uid).collect();
        let mut wanted = now.clone();
        arrange(&mut wanted, |uid| ranks.get(&name_of(*uid)).copied());
        let Some(to) = (0..now.len()).find(|i| now[*i] != wanted[*i]) else { return false };
        let from = now.iter().position(|uid| *uid == wanted[to]).unwrap_or(to);
        self.move_space(from, to);
        from != to
    }
    /// Last part: folders and pinned tabs of this window. New ones go to the window in front.
    pub fn apply_groups(&mut self, c: &Changed, front: bool, known: &mut Known) {
        let changed: Vec<_> = of_kind(c, "folder/").map(|x| (uid_of(x.0), x.1)).filter(|x| x.0 != 0).collect();
        for (uid, v) in &changed {
            if v.is_some() && front && known.folders.insert(*uid) {
                let id = self.data.next_id;
                self.data.next_id += 1;
                self.folders.push(Folder { id, uid: *uid, space: self.current_space, ..Default::default() });
            } else if let Some(i) = self.folders.iter().position(|f| f.uid == *uid).filter(|_| v.is_none()) {
                let id = self.folders.remove(i).id;
                self.folders.iter_mut().filter(|f| f.parent == id).for_each(|f| f.parent = 0);
                self.tabs.iter_mut().filter(|o| o.folder == id).for_each(|o| o.folder = 0);
            }
        }
        // All of them exist now, so each one can go inside another.
        let mut feeds = false;
        for (uid, v) in &changed {
            let Some(i) = self.folders.iter().position(|f| f.uid == *uid) else { continue };
            let Some(v) = v else { continue };
            let (id, parent) = (self.folders[i].id, self.folder_of(&v["parent"]));
            let parent = if self.family(id).contains(&parent) { 0 } else { parent };
            let space = v["space"].as_str().and_then(|s| self.data.space_with(s));
            let f = &mut self.folders[i];
            (f.name, f.icon, f.parent) = (text(&v["name"], 80), text(&v["icon"], 8), parent);
            f.space = space.unwrap_or(f.space);
            f.feed = web_address(&v["feed"]).unwrap_or_default().into();
            f.hidden = sync::list(&v["hidden"]);
            feeds |= !f.feed.is_empty();
        }
        for (uid, v) in of_kind(c, "tab/") {
            self.apply_tab(uid_of(uid), v, front, known);
        }
        if let Some(ranks) = order_of(c, "folder") {
            arrange(&mut self.folders, |f| ranks.get(&name_of(f.uid)).copied());
        }
        if let Some(ranks) = order_of(c, "tab") {
            arrange(&mut self.tabs, |o| ranks.get(&name_of(o.uid)).copied());
        }
        if feeds {
            self.refresh_feeds();
        }
        self.drop_small_splits();
        self.scroll_by(0.0);
        self.layout();
        self.invalidate();
    }
    /// Folder of this window with this number, or zero.
    fn folder_of(&self, uid: &Value) -> u64 {
        let uid = uid.as_str().map_or(0, uid_of);
        self.folders.iter().find(|f| uid != 0 && f.uid == uid).map_or(0, |f| f.id)
    }
    fn apply_tab(&mut self, uid: u64, v: Option<&Value>, front: bool, known: &mut Known) {
        let here = self.tabs.iter().position(|o| o.uid == uid);
        let Some(v) = v else {
            let Some(i) = here else { return };
            let o = &mut self.tabs[i];
            if o.page.is_some() || o.creating {
                // It is in use, so it goes on as an ordinary tab.
                (o.pinned, o.kept, o.folder, o.uid) = (false, false, 0, store::new_uid());
                o.original.clear();
            } else if let Some(o) = self.take_tab(self.tabs[i].id) {
                self.remember_closed(Closed::Tab(o.to_saved()));
            }
            return;
        };
        let Some(url) = web_address(&v["url"]) else { return };
        let folder = self.folder_of(&v["folder"]);
        let i = match here {
            Some(i) => i,
            None => {
                // With the others of its folder, which can be in a window behind.
                let elsewhere = folder == 0 && known.folders.contains(&v["folder"].as_str().map_or(0, uid_of));
                let mine = folder != 0 || front && !elsewhere;
                if uid == 0 || !mine || !known.tabs.insert(uid) {
                    return;
                }
                let id = self.data.next_id;
                self.data.next_id += 1;
                self.tabs.push(Tab::new(SavedTab { id, uid, space: self.current_space, ..Default::default() }));
                self.tabs.len() - 1
            }
        };
        let space = v["space"].as_str().and_then(|s| self.data.space_with(s));
        let o = &mut self.tabs[i];
        (o.custom_name, o.icon, o.folder) = (text(&v["name"], 80), text(&v["icon"], 8), folder);
        (o.pinned, o.kept) = (v["pinned"] == true, v["kept"] == true);
        o.space = space.unwrap_or(o.space);
        o.original = if o.pinned || o.kept { url.into() } else { String::new() };
        if o.page.is_none() && !o.creating {
            (o.url, o.title) = (url.into(), text(&v["title"], 500));
        }
    }
    /// Opens a tab that another computer has sent, behind the others. Returns its number and its title.
    pub fn receive_sent(&mut self, v: &Value) -> Option<(u64, String)> {
        let url = web_address(&v["url"])?;
        let id = self.add_tab(url, None);
        let title = text(&v["title"], 200);
        let title = if title.is_empty() { host(url).to_string() } else { title };
        if let Some(o) = self.tab_mut(id) {
            o.title = title.clone();
        }
        self.layout();
        self.invalidate();
        Some((id, title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data() -> (Data, SavedWindow) {
        let space = |name: &str, uid| Space { name: name.into(), uid, ..Default::default() };
        let favorite = |url: &str| Favorite { url: url.into(), title: "t".into(), folder: vec![], tags: vec![] };
        let mut a = Account::default();
        a.device = 3;
        let d = Data {
            settings: Settings {
                download_folder: "C:\\x".into(),
                home_background: "picture".into(),
                ..Default::default()
            },
            spaces: vec![space("A", 10), Space { locked: true, ..space("B", 11) }],
            favorites: vec![favorite("https://a.com/"), favorite("https://b.com/")],
            sync: SyncState { account: Some(a), ..Default::default() },
            ..Default::default()
        };
        let tab = |uid, url: &str| SavedTab { id: uid, uid, url: url.into(), ..Default::default() };
        let w = SavedWindow {
            folders: vec![
                Folder { id: 1, uid: 20, name: "F".into(), ..Default::default() },
                Folder { id: 2, uid: 21, parent: 1, feed: "https://f.com/".into(), ..Default::default() },
            ],
            tabs: vec![
                SavedTab {
                    kept: true,
                    folder: 1,
                    original: "https://first.com/".into(),
                    ..tab(30, "https://now.com/")
                },
                SavedTab { kept: true, folder: 2, ..tab(31, "https://entry.com/") },
                SavedTab { pinned: true, ..tab(32, "https://pin.com/") },
                SavedTab { kept: true, ..tab(33, "nav:settings") },
                tab(34, "https://open.com/"),
                SavedTab { space: 1, ..tab(35, "https://secret.com/") },
            ],
            ..Default::default()
        };
        (d, w)
    }
    #[test]
    fn lists_what_is_shared() {
        let (d, w) = data();
        let v = d.list_items(std::slice::from_ref(&w));
        let name = |kind: &str, uid| format!("{kind}/{}", name_of(uid));
        assert!(v.contains_key("setting/theme") && !v.contains_key("setting/download_folder"));
        assert!(!v.contains_key("setting/home_background"));
        assert_eq!(v["order/favorite/0"], json!(["https://a.com/", "https://b.com/"]));
        assert_eq!(v[&name("tab", 30)]["url"], "https://first.com/");
        assert_eq!((&v[&name("tab", 30)]["folder"], &v[&name("tab", 32)]["space"]), (&json!(name_of(20)), &json!("")));
        assert_eq!(v[&name("folder", 21)]["parent"], name_of(20));
        // Neither the entries of a feed nor the pages of Lys.
        assert_eq!(v["order/tab"], json!([name_of(30), name_of(32)]));
        // Nothing shows what a locked space has open.
        assert_eq!(v["open/3"]["tabs"], json!([{ "url": "https://open.com/", "title": "" }]));
        assert!(Data::default().list_items(&[w]).is_empty());
    }
    #[test]
    fn never_lists_passwords() {
        let (mut d, w) = data();
        let login = json!({ "host": "bank.com", "user": "somebody", "secret": "c0ffee" });
        d.logins = vec![serde_json::from_value(login).unwrap()];
        let all = format!("{:?}", d.list_items(&[w]));
        assert!(["bank.com", "somebody", "c0ffee"].iter().all(|x| !all.contains(x)));
    }
    #[test]
    fn local_settings_exist() {
        let all = serde_json::to_value(Settings::default()).unwrap();
        assert!(LOCAL_SETTINGS.iter().all(|k| all.get(k).is_some()));
    }
    #[test]
    fn arranges_lists() {
        let mut v = vec!["x", "b", "a", "y", "c"];
        arrange(&mut v, |x| ["a", "b", "c"].iter().position(|y| y == x));
        assert_eq!(v, ["x", "a", "b", "y", "c"]);
    }
    #[test]
    fn reads_spaces_safely() {
        let mut e = Space::default();
        change_space(
            &mut e,
            &json!({ "name": "a\u{7}b", "icon": 99, "hue": 1e9, "colors": [1, 2, 3], "locked": true }),
        );
        assert_eq!((e.name.as_str(), e.icon, e.hue, e.colors.len(), e.locked), ("ab", 9, 360.0, 2, true));
        assert_eq!(web_address(&json!("javascript:alert(1)")), None);
        assert_eq!(web_address(&json!("https://a.com/")), Some("https://a.com/"));
    }
}
