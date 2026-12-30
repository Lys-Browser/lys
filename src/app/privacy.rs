//! The blocker and the choices that protect the user: the panel of the shield, hidden elements, and their settings.
use super::{
    popups::{Item, Target},
    *,
};
use crate::{engine_files, usage};

/// Gives the engine and the blocker the settings that act at once.
pub(super) fn apply(s: &Settings) {
    BLOCKER.with_borrow_mut(|b| b.follow(s));
    engine::PRIVACY.with_borrow_mut(|p| p.follow(s.gpc, s.clean_links, s.fingerprint));
    engine::forget_scripts();
    engine::HTTPS_ONLY.with_borrow_mut(|h| h.enabled = s.https_only);
    engine::ASK_DOWNLOAD.set(s.ask_download);
}
/// Whether the memory saver, then the battery saver, are at work.
pub(super) fn savers(s: &Settings) -> (bool, bool) {
    let memory = match s.memory_saver.as_str() {
        "always" => true,
        "auto" => usage::memory_load() > 80,
        _ => false,
    };
    let battery = match s.battery_saver.as_str() {
        "always" => true,
        "unplugged" => usage::battery().is_some(),
        "low" => usage::battery().is_some_and(|b| b <= 20),
        _ => false,
    };
    (memory, battery)
}

impl App {
    /// The blocker stopped something in this tab.
    pub(super) fn blocked(&mut self, id: u64) {
        let Some(o) = self.tab_mut(id) else { return };
        let count = o.page.as_ref().map_or(0, |p| p.blocked());
        if o.blocked != count {
            o.blocked = count;
            if id == self.active {
                self.refresh_shield();
                self.invalidate();
            }
        }
    }
    /// Refuses the tab of an advertisement, and tells the user, who can still open it.
    pub(super) fn stops_popup(&mut self, opener: u64, g: &ICoreWebView2NewWindowRequestedEventArgs) -> bool {
        let (url, from) = engine::popup_addresses(g);
        let Some(o) = self.index_of(opener).map(|i| &self.tabs[i]) else { return false };
        if !o.page.as_ref().is_some_and(|p| p.stops_popup(opener, &url, &from)) {
            return false;
        }
        if opener == self.active {
            let (site, address, same) = (host(&o.url).to_string(), host(&url).to_string(), url.clone());
            let open = move |a: &mut App| a.open_tab(&url);
            let always = move |a: &mut App| {
                a.data.settings.popup_sites.push(site);
                a.data.changed.settings = true;
                a.data.dirty = true;
                apply(&a.data.settings);
                a.open_tab(&same);
            };
            let more = vec![
                Item::info("\u{E774}", address, ""),
                Item::separator(),
                Item::new("\u{E8A7}", t("open"), "", Target::Call(Box::new(open))),
                Item::new("\u{E73E}", t("popup_always"), "", Target::Call(Box::new(always))),
            ];
            self.say("\u{EA18}", "popup_blocked", more);
        }
        true
    }
    pub(super) fn shield_items(&self) -> Vec<Item> {
        let Some(o) = self.active_tab().filter(|o| o.is_site()) else { return vec![] };
        let (on, allowed) = (self.data.settings.blocker, self.is_site_allowed());
        let mut v = vec![if !on || allowed {
            Item::info("\u{EA18}", t(if on { "blocker_paused" } else { "blocker_off" }), "")
        } else {
            Item::info("\u{EA18}", t("blocked_here"), o.blocked.to_string())
        }];
        v.push(Item::separator());
        if on {
            let (icon, name) = if allowed { ("\u{E73E}", "block_site") } else { ("\u{E769}", "allow_site") };
            v.push(Item::action(icon, name, "", Action::ToggleBlocker));
            if !allowed {
                v.push(Item::action("\u{ED1A}", "hide_element", "", Action::PickElement));
            }
            if let Some(n) = self.data.settings.hidden.get(host(&o.url)).map(Vec::len) {
                v.push(Item::action("\u{E7B3}", "show_hidden", &n.to_string(), Action::ShowHidden));
            }
        }
        if !self.private {
            v.push(Item::action("\u{E713}", "blocker_settings", "", Action::ShowSetting("blocker")));
        }
        v
    }

    // Hidden elements
    pub(super) fn pick_element(&mut self) {
        self.close_popover();
        let id = self.active;
        let words = serde_json::json!({
            "text": t("pick_text"), "hide": t("pick_hide"), "larger": t("pick_larger"),
            "smaller": t("pick_smaller"), "cancel": t("cancel"),
        });
        let Some(o) = self.tab_mut(id).filter(|o| o.is_site()) else { return };
        let Some(p) = &o.page else { return };
        p.run_script(&format!("({})({words})", crate::webtools::script(include_str!("../../pages/pick.js"))));
        p.focus();
        o.picking = true;
    }
    pub(super) fn element_picked(&mut self, id: u64, selector: Option<String>) {
        let private = self.private;
        // A page could send this by itself.
        let Some(o) = self.tab_mut(id).filter(|o| o.picking) else { return };
        o.picking = false;
        let Some(s) = selector.filter(|s| !s.is_empty() && !s.contains(['{', '}', '<', '\n'])) else { return };
        let site = host(&o.url).to_string();
        if let Some(p) = &o.page {
            let css = serde_json::json!(format!("{s}{{display:none!important}}"));
            p.run_script(&format!(
                "(()=>{{const s=new CSSStyleSheet;s.replaceSync({css});\
                 document.adoptedStyleSheets=[...document.adoptedStyleSheets,s]}})()"
            ));
        }
        // Nothing from a private window stays.
        if private {
            return;
        }
        let list = self.data.settings.hidden.entry(site).or_default();
        if !list.contains(&s) {
            list.push(s);
        }
        self.hidden_changed();
        self.say("\u{ED1A}", "element_hidden", vec![Item::action("\u{E7A7}", "show_hidden", "", Action::ShowHidden)]);
    }
    fn hidden_changed(&mut self) {
        apply(&self.data.settings);
        (self.data.dirty, self.data.changed.settings) = (true, true);
    }
    pub(super) fn show_hidden(&mut self) {
        self.close_popover();
        let Some(site) = self.active_tab().map(|o| host(&o.url).to_string()) else { return };
        if self.data.settings.hidden.remove(&site).is_some() {
            self.hidden_changed();
            self.load(self.active);
        }
    }

    // Sleep
    pub(super) fn is_kept_awake(&self, url: &str) -> bool {
        self.data.settings.awake_sites.iter().any(|h| h == host(url))
    }
    pub(super) fn toggle_awake(&mut self, id: u64) {
        let Some(site) = self.index_of(id).map(|i| host(&self.tabs[i].url).to_string()) else { return };
        let sites = &mut self.data.settings.awake_sites;
        match sites.iter().position(|x| *x == site) {
            Some(i) => drop(sites.remove(i)),
            None => sites.push(site),
        }
        (self.data.dirty, self.data.changed.settings) = (true, true);
    }

    // Settings
    pub(super) fn lists_changed(&self) {
        window::prepare_filters(&self.data.settings);
    }
    pub(super) fn apply_other_cookies(&self) {
        let strict = self.data.settings.other_cookies != "allow";
        self.tabs.iter().filter_map(Tab::page).for_each(|p| p.stop_trackers(strict));
    }
    /// Messages of the settings page about privacy and savings. Returns whether it was one of them.
    pub(super) fn privacy_setting(&mut self, id: u64, key: &str, v: &serde_json::Value) -> bool {
        let (text, on) = (v.as_str().unwrap_or("").trim().to_string(), v.as_bool().unwrap_or(false));
        let s = &mut self.data.settings;
        match key {
            "block_cookie_notices" => {
                s.block_cookie_notices = on;
                self.lists_changed();
            }
            "block_popups" => {
                s.block_popups = on;
                apply(s);
            }
            "forget_popup_site" => {
                s.popup_sites.retain(|h| *h != text);
                apply(s);
            }
            "block_annoyances" => {
                s.block_annoyances = on;
                self.lists_changed();
            }
            "block_languages" => {
                s.block_languages = serde_json::from_value(v.clone()).unwrap_or_default();
                self.lists_changed();
            }
            "remove_block_list" => {
                s.block_lists.retain(|u| *u != text);
                self.lists_changed();
            }
            "add_block_list" => {
                let valid = text.starts_with("https://") && text.len() > 12 && !text.contains([' ', '"']);
                if valid && !s.block_lists.contains(&text) {
                    s.block_lists.push(text);
                }
                let lists = serde_json::json!({ "lists": s.block_lists, "refused": !valid });
                self.send(id, "block_lists", lists);
                self.lists_changed();
            }
            "own_rules" => {
                s.own_rules = v.as_str().unwrap_or("").chars().take(500_000).collect();
                apply(s);
            }
            "unhide" => {
                s.hidden.remove(&text);
                apply(s);
            }
            "clean_links" | "gpc" | "fingerprint" => {
                *match key {
                    "clean_links" => &mut s.clean_links,
                    "gpc" => &mut s.gpc,
                    _ => &mut s.fingerprint,
                } = on;
                apply(s);
            }
            "other_cookies" | "dns" | "dns_url" | "proxy_mode" | "proxy" | "proxy_script" => {
                *match key {
                    "other_cookies" => &mut s.other_cookies,
                    "dns" => &mut s.dns,
                    "dns_url" => &mut s.dns_url,
                    "proxy_mode" => &mut s.proxy_mode,
                    "proxy" => &mut s.proxy,
                    _ => &mut s.proxy_script,
                } = text;
                self.apply_other_cookies();
                self.send(id, "restart", engine_files::needs_restart(&self.data.settings).into());
            }
            "clear_on_close" => {
                s.clear_on_close = serde_json::from_value(v.clone()).unwrap_or_default();
                engine_files::mark(&s.clear_on_close);
            }
            "add_awake" => {
                let site =
                    parse_address(&text).map(|u| host(&u.to_lowercase()).to_string()).filter(|h| h.contains('.'));
                if let Some(h) = site.filter(|h| !s.awake_sites.contains(h)) {
                    s.awake_sites.push(h);
                }
                self.send(id, "awake_sites", serde_json::json!(self.data.settings.awake_sites));
            }
            "remove_awake" => s.awake_sites.retain(|h| *h != text),
            "memory_saver" => s.memory_saver = text,
            "battery_saver" => {
                s.battery_saver = text;
                self.follow_battery();
            }
            "restart" => post(Event::Restart),
            _ => return false,
        }
        true
    }
    /// Animations stop while the battery is being saved.
    pub(super) fn follow_battery(&mut self) {
        self.animated = motion::allowed() && !savers(&self.data.settings).1;
    }
}
