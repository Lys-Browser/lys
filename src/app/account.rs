//! The account in the settings, tabs sent to another computer, and spaces, folders and split views shared with a
//! link.
use super::{
    actions::entry,
    sync::{change_space, computer_name, text, web_address},
    *,
};
use crate::account::{self, Account, Answer, Choices};
use serde_json::{Value, json};

/// Tabs or folders taken from a shared link.
const MAX_SHARED: usize = 500;

/// What the server gave.
pub enum Reply {
    Done,
    /// With the recovery key of a new account.
    Signed(Box<Account>, Option<String>),
    List(Value),
    Link(String),
    /// A page to open.
    Page(String),
    Shared(Value),
}

/// Text for what went wrong away from the settings.
fn account_error(why: &str) -> &'static str {
    match why {
        "offline" => "account_offline",
        "signed_out" => "account_signed_out",
        "missing" => "account_missing",
        "full" => "account_full",
        "too_many" => "account_too_many",
        _ => "account_failed",
    }
}

// Settings
impl App {
    pub fn send_account(&self) {
        for o in self.tabs.iter().filter(|o| o.url == SETTINGS_URL) {
            self.send(o.id, "account", self.account_state());
        }
    }
    /// Accounts are not open while Lys has no server. A computer that already has an account keeps it.
    pub(super) fn accounts_closed(&self) -> bool {
        account::SERVER.is_empty() && self.data.sync.account.is_none()
    }
    pub(super) fn account_state(&self) -> Value {
        let s = &self.data.sync;
        let mut v = json!({ "error": s.error, "minimum": account::MIN_PASSWORD, "server": account::SERVER });
        v["closed"] = self.accounts_closed().into();
        if let Some(a) = &s.account {
            (v["name"], v["server"]) = (a.name.as_str().into(), a.server.as_str().into());
            (v["choices"], v["time"]) = (json!(a.choices), s.shadow.time.into());
            v["held"] = self.data.settings.clear_on_close.iter().any(|k| k == "history").into();
        }
        v
    }
    /// Asks the server on another thread. `Event::AccountAnswer` follows.
    fn ask_server(&self, id: u64, what: &'static str, f: impl FnOnce(&Account) -> Answer<Reply> + Send + 'static) {
        if let Some(a) = self.data.sync.account.clone() {
            window::ask_account(id, what, move || f(&a));
        }
    }
    pub(super) fn account_message(&mut self, id: u64, v: &Value) {
        let get = |name: &str| v[name].as_str().unwrap_or_default().to_string();
        match v["do"].as_str().unwrap_or_default() {
            what @ ("create" | "sign_in" | "recover") if self.data.sync.account.is_none() => self.enter(id, what, v),
            "sync" => post(Event::SyncNow),
            "choices" => {
                let s = &mut self.data.sync;
                if let (Some(a), Ok(new)) = (&mut s.account, serde_json::from_value::<Choices>(v["choices"].clone())) {
                    a.choices = new;
                    a.save();
                    // What was left out until now has to be read from the start.
                    s.shadow.read_again();
                    self.data.dirty = true;
                }
            }
            "devices" => self.ask_server(id, "devices", |a| a.ask("GET", "/v1/devices", Value::Null).map(Reply::List)),
            "remove_device" => {
                let Some(device) = v["device"].as_i64() else { return };
                self.data.sync.shadow.others.remove(&format!("open/{device}"));
                self.data.dirty = true;
                self.ask_server(id, "devices", move |a| {
                    a.ask("DELETE", &format!("/v1/devices/{device}"), Value::Null)?;
                    a.ask("GET", "/v1/devices", Value::Null).map(Reply::List)
                });
            }
            "shares" => self.ask_server(id, "shares", |a| account::shares(a).map(Reply::List)),
            "remove_share" => {
                let share = get("id");
                self.ask_server(id, "shares", move |a| {
                    a.ask("DELETE", &format!("/v1/shares/{share}"), Value::Null)?;
                    account::shares(a).map(Reply::List)
                });
            }
            "admin" => self.ask_server(id, "admin", |a| {
                let ticket = a.ask("POST", "/v1/admin/ticket", Value::Null)?;
                Ok(Reply::Page(format!("{}/admin#{}", a.server, ticket["key"].as_str().unwrap_or_default())))
            }),
            "password" => {
                let (old, new) = (get("old"), get("new"));
                if new.chars().count() < account::MIN_PASSWORD {
                    return self.send(id, "account_answer", json!({ "do": "password", "error": "short" }));
                }
                self.ask_server(id, "password", move |a| account::change_password(a, &old, &new).map(|_| Reply::Done));
            }
            "delete" => {
                let password = get("password");
                self.ask_server(id, "delete", move |a| account::delete(a, &password).map(|_| Reply::Done));
            }
            "sign_out" => {
                let s = &mut self.data.sync;
                if let Some(a) = s.account.clone() {
                    let open = s.shadow.removal(&a.key, &format!("open/{}", a.device));
                    s.end("");
                    // If this fails, the server ends the session by itself after a year.
                    std::thread::spawn(move || {
                        if let Some(q) = open {
                            let _ = a.ask("POST", "/v1/sync", q);
                        }
                        let _ = a.ask("DELETE", "/v1/session", Value::Null);
                    });
                }
                self.account_changed();
            }
            _ => self.send(id, "account", self.account_state()),
        }
    }
    fn enter(&self, id: u64, what: &str, v: &Value) {
        let get = |name: &str| v[name].as_str().unwrap_or_default().to_string();
        let (name, password, recovery) = (get("name").trim().to_lowercase(), get("password"), get("recovery"));
        let refused = |why: &str| self.send(id, "account_answer", json!({ "do": what, "error": why }));
        // The page only asks for an address while Lys has none.
        let typed = get("server");
        let server = if typed.is_empty() { account::SERVER } else { &typed };
        let Some(server) = account::clean_server(server) else { return refused("address") };
        if what != "sign_in" && password.chars().count() < account::MIN_PASSWORD {
            return refused("short");
        }
        let signed = |(a, key): (Account, Option<String>)| Reply::Signed(Box::new(a), key);
        match what {
            "create" => window::ask_account(id, "create", move || {
                account::create(&server, &name, &password).map(|(a, key)| signed((a, Some(key))))
            }),
            "sign_in" => window::ask_account(id, "sign_in", move || {
                account::sign_in(&server, &name, &password).map(|a| signed((a, None)))
            }),
            _ => window::ask_account(id, "recover", move || {
                account::recover(&server, &name, &recovery, &password).map(|a| signed((a, None)))
            }),
        }
    }
    /// The other windows also show the account, in their settings and their library.
    fn account_changed(&mut self) {
        (self.data.dirty, self.data.changed.settings, self.data.changed.history) = (true, true, true);
        engine::SHARE_SERVER.replace(self.data.sync.account.as_ref().map_or(String::new(), |a| a.server.clone()));
        self.refresh_lists(HISTORY_URL);
        self.send_account();
    }
    pub fn account_answered(&mut self, id: u64, what: &'static str, r: Answer<Reply>) {
        match r {
            Ok(Reply::Signed(a, recovery)) => {
                self.data.sync.begin(*a);
                self.account_changed();
                self.send(id, "account_answer", json!({ "do": what, "recovery": recovery }));
                post(Event::SyncNow);
            }
            Ok(Reply::List(mut v)) => {
                if what == "devices" {
                    let names: HashMap<i64, String> =
                        self.data.other_devices().into_iter().map(|x| (x.0, x.1)).collect();
                    for x in v.as_array_mut().into_iter().flatten() {
                        let name = x["id"].as_i64().and_then(|id| names.get(&id).cloned());
                        x["name"] = if x["current"] == true { Some(computer_name()) } else { name }.into();
                    }
                }
                self.send(id, &format!("account_{what}"), v);
            }
            Ok(Reply::Link(url)) => {
                if !window::is_test("copied", &url) {
                    window::copy_text(self.hwnd, &url);
                }
                self.say("\u{E72D}", "share_copied", vec![]);
            }
            Ok(Reply::Page(url)) => self.open_tab(&url),
            Ok(Reply::Shared(v)) => self.add_shared(&v),
            Ok(Reply::Done) if what == "send_tab" => self.say("\u{E724}", "tab_sent", vec![]),
            Ok(Reply::Done) => {
                if what == "delete" {
                    self.data.sync.end("");
                    self.account_changed();
                }
                self.send(id, "account_answer", json!({ "do": what }));
            }
            Err(why) if id == 0 => self.say("\u{E7BA}", account_error(&why), vec![]),
            Err(why) => self.send(id, "account_answer", json!({ "do": what, "error": why })),
        }
    }
    /// Open tabs of the other computers, for the library.
    pub(super) fn devices_list(&self) -> Value {
        let icons = pages::SavedIcons::read();
        let tab = |x: &Value| {
            let url = web_address(&x["url"])?;
            Some(json!({ "url": url, "title": text(&x["title"], 500), "icon": icons.name(url) }))
        };
        let tabs = |v: &Value| v.as_array().into_iter().flatten().filter_map(tab).collect::<Value>();
        self.data.other_devices().into_iter().map(|x| json!({ "name": x.1, "tabs": tabs(x.2) })).collect()
    }
}

// Tabs sent to a computer, and shared links
impl App {
    fn can_share(&self) -> bool {
        self.data.sync.account.is_some() && !self.private
    }
    /// Entries for the menu of a tab.
    pub(super) fn sharing_entries(&self, o: &Tab) -> Vec<MenuEntry> {
        let mut v = vec![];
        if !self.can_share() {
            return v;
        }
        let devices = self.data.other_devices();
        if o.is_site() && !devices.is_empty() {
            let line = |x: (i64, String, _)| MenuEntry::Command(Action::SendTab(o.id, x.0), x.1);
            v.push(MenuEntry::Menu(t("send_tab"), devices.into_iter().map(line).collect()));
        }
        if o.split != 0 {
            v.push(entry(Action::ShareSplit(o.id), "share_split"));
        }
        v
    }
    pub(super) fn share_entry(&self, a: Action, text: &str) -> Option<MenuEntry> {
        self.can_share().then(|| entry(a, text))
    }
    pub(super) fn send_tab(&self, id: u64, device: i64) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]).filter(|o| o.is_site()) else { return };
        let v = json!({ "url": o.url, "title": o.title });
        self.ask_server(0, "send_tab", move |a| account::send_message(a, device, &v).map(|_| Reply::Done));
    }
    fn share(&mut self, mut content: Value, tabs: Vec<Value>, folders: Vec<Value>) {
        if tabs.is_empty() {
            return self.say("\u{E7BA}", "share_empty", vec![]);
        }
        (content["tabs"], content["folders"]) = (tabs.into(), folders.into());
        self.ask_server(0, "share", move |a| account::share(a, &content).map(Reply::Link));
    }
    fn shared_tabs(&self, which: impl Fn(&Tab) -> bool) -> Vec<Value> {
        let line = |o: &Tab| {
            let url = links::clean(if o.original.is_empty() { &o.url } else { &o.original });
            let (title, name, icon, folder) = (&o.title, &o.custom_name, &o.icon, o.folder);
            json!({ "url": url, "title": title, "name": name, "icon": icon, "folder": folder })
        };
        self.tabs.iter().filter(|o| o.is_site() && o.glance_of.is_none() && which(o)).map(line).collect()
    }
    fn shared_folders(&self, which: impl Fn(&Folder) -> bool) -> Vec<Value> {
        let line = |f: &Folder| json!({ "id": f.id, "name": f.name, "icon": f.icon, "parent": f.parent });
        self.folders.iter().filter(|f| which(f)).map(line).collect()
    }
    pub(super) fn share_space(&mut self, i: usize) {
        let Some(e) = self.data.spaces.get(i) else { return };
        let look = json!({
            "kind": "space", "name": e.name, "icon": e.icon, "hue": e.hue, "intensity": e.intensity,
            "colors": e.colors, "grain": e.grain,
        });
        let tabs = self.shared_tabs(|o| !o.pinned && o.space == i);
        self.share(look, tabs, self.shared_folders(|f| f.space == i));
    }
    pub(super) fn share_folder(&mut self, id: u64) {
        let Some(name) = self.folder(id).map(|f| f.name.clone()) else { return };
        let family = self.family(id);
        let tabs = self.shared_tabs(|o| family.contains(&o.folder));
        self.share(json!({ "kind": "folder", "name": name }), tabs, self.shared_folders(|f| family.contains(&f.id)));
    }
    pub(super) fn share_split(&mut self, id: u64) {
        let members = self.split_members(id);
        let names: Vec<_> = self.tabs.iter().filter(|o| members.contains(&o.id)).map(Tab::name).collect();
        let tabs = self.shared_tabs(|o| members.contains(&o.id));
        self.share(json!({ "kind": "split", "name": names.join(" + ") }), tabs, vec![]);
    }
    /// The user wants to add what a shared link has.
    pub(super) fn open_shared(&self, url: &str) {
        if let Some((server, id, key)) = account::parse_share(url) {
            window::ask_account(0, "shared", move || account::read_share(&server, &id, &key).map(Reply::Shared));
        }
    }
    fn add_shared(&mut self, v: &Value) {
        let list = |name: &str| v[name].as_array().map_or(&[][..], |x| &x[..x.len().min(MAX_SHARED)]);
        let tabs: Vec<_> = list("tabs").iter().filter_map(|x| Some((web_address(&x["url"])?, x))).collect();
        if self.private || self.small || tabs.is_empty() {
            return self.say("\u{E7BA}", "account_failed", vec![]);
        }
        let is_split = v["kind"] == "split";
        if v["kind"] == "space" && self.data.spaces.len() < MAX_SPACES {
            self.new_space();
            let e = &mut self.data.spaces[self.current_space];
            change_space(e, v);
            // Only its look comes from the link.
            (e.separate, e.locked, e.own_favorites) = (false, false, false);
            e.sites.clear();
            e.search_engine.clear();
            self.data.changed.theme = true;
            self.refresh_theme();
        }
        let mut places: HashMap<u64, u64> = HashMap::new();
        for f in list("folders") {
            let id = self.add_folder(0, text(&f["name"], 80));
            if let Some(x) = self.folder_mut(id) {
                x.icon = text(&f["icon"], 8);
            }
            places.insert(f["id"].as_u64().unwrap_or(0), id);
        }
        let place = |x: &Value| x.as_u64().and_then(|id| places.get(&id)).copied().unwrap_or(0);
        for f in list("folders") {
            self.move_folder(place(&f["id"]), place(&f["parent"]));
        }
        let mut ids = vec![];
        for (url, x) in tabs {
            let id = self.data.next_id;
            self.data.next_id += 1;
            ids.push(id);
            self.tabs.push(Tab::new(SavedTab {
                id,
                url: url.into(),
                title: text(&x["title"], 500),
                name: text(&x["name"], 80),
                icon: text(&x["icon"], 8),
                kept: !is_split,
                folder: place(&x["folder"]),
                space: self.current_space,
                ..Default::default()
            }));
        }
        self.data.dirty = true;
        if is_split {
            ids.truncate(split::MAX_PANES);
            self.split(&ids);
            self.select(ids[0]);
        }
        self.scroll_by(0.0);
        self.layout();
        self.invalidate();
        self.say("\u{E72D}", "share_added", vec![]);
    }
}
