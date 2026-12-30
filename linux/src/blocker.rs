//! Request filtering, built on Brave's adblock-rust.
use crate::{
    engine::Shared,
    http,
    store::{self, Settings},
};
use adblock::{
    Engine, FilterSet,
    lists::ParseOptions,
    request::Request,
    resources::{MimeType, PermissionMask, Resource, ResourceType},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};

#[derive(Default)]
pub struct Blocker {
    engine: Option<Engine>,
    /// The rules that the user wrote, which win over the lists.
    own: Option<Engine>,
    /// What the user hid, by host.
    hidden: BTreeMap<String, Vec<String>>,
    /// The rules of the lists about pop-ups, which the engine only knows without that word.
    popups: Option<Engine>,
    own_popups: Option<Engine>,
    pub enabled: bool,
    pub allowed_sites: Vec<String>,
    pub checked: u64,
    pub blocked: u64,
    total: Duration,
    worst: Duration,
    /// What each site needs, until something changes.
    looks: HashMap<String, Arc<Look>>,
    last_look: u32,
    stops_popups: bool,
    popup_sites: Vec<String>,
}
pub static BLOCKER: LazyLock<Shared<Blocker>> = LazyLock::new(Shared::default);

/// What Lys adds to the pages of a site.
#[derive(Default)]
pub struct Look {
    /// Runs before the scripts of the site.
    pub script: String,
    /// Not the same for any other.
    pub number: u32,
    exceptions: HashSet<String>,
}

pub enum Verdict {
    Allowed,
    Blocked,
    /// Blocked too, but the page gets an empty file that it can use: its type, then its content.
    Replaced(String, Vec<u8>),
}

/// Cookie choices of Google. They are not saved when the lists block one of their requests,
/// and the user can then never reach the site.
const NEVER_BLOCKED: &[&str] = &["consent.google.com", "consent.youtube.com"];

/// Sites that others open in a window of their own to sign in, pay or share.
const HELPFUL_POPUPS: &[&str] = &[
    "accounts.google.com",
    "pay.google.com",
    "appleid.apple.com",
    "login.microsoftonline.com",
    "login.live.com",
    "github.com",
    "gitlab.com",
    "discord.com",
    "facebook.com",
    "twitter.com",
    "x.com",
    "linkedin.com",
    "reddit.com",
    "pinterest.com",
    "t.me",
    "wa.me",
    "api.whatsapp.com",
    "steamcommunity.com",
    "id.twitch.tv",
    "paypal.com",
    "checkout.stripe.com",
];

impl Blocker {
    pub fn follow(&mut self, s: &Settings) {
        self.enabled = s.blocker;
        self.allowed_sites = s.allowed_sites.clone();
        self.hidden = s.hidden.clone();
        self.stops_popups = s.block_popups;
        self.popup_sites = s.popup_sites.clone();
        self.own_popups = popup_engine(&[(s.own_rules.clone(), true)]);
        self.own = (!s.own_rules.trim().is_empty()).then(|| {
            let mut set = FilterSet::new(false);
            set.add_filter_list(s.own_rules.clone(), trusted());
            let mut e = Engine::new_with_filter_set(set);
            e.use_resources(resources());
            e
        });
        self.looks.clear();
    }
    fn applies_to(&self, page: &str) -> bool {
        let h = store::host(page);
        let allowed = NEVER_BLOCKED.contains(&h) || self.allowed_sites.iter().any(|x| x == h);
        self.enabled && !allowed
    }
    pub fn check(&mut self, url: &str, page: &str, kind: &str) -> Verdict {
        if !self.applies_to(page) || !url.starts_with("http") && !url.starts_with("ws") {
            return Verdict::Allowed;
        }
        let d = Instant::now();
        let Ok(q) = Request::new(url, page, kind, "GET") else { return Verdict::Allowed };
        let ask = |e: &Option<Engine>| e.as_ref().map(|e| e.check_network_request(&q));
        let (own, r) = (ask(&self.own), ask(&self.engine));
        let found = match (own, r) {
            (Some(o), _) if o.filter.is_some() && (o.exception.is_none() || o.important) => Some(o),
            (Some(o), _) if o.exception.is_some() => None,
            (_, r) => r.filter(|r| r.filter.is_some() && (r.exception.is_none() || r.important)),
        };
        let d = d.elapsed();
        self.checked += 1;
        self.total += d;
        self.worst = self.worst.max(d);
        let Some(r) = found else { return Verdict::Allowed };
        self.blocked += 1;
        r.redirect.as_deref().and_then(read_data).map_or(Verdict::Blocked, |(kind, v)| Verdict::Replaced(kind, v))
    }
    /// Whether a tab that a page wants to open is an advertisement. `from` is the frame that asks, and `link` the
    /// address under the last press of the user, empty when it was not a link.
    pub fn stops_popup(&self, url: &str, page: &str, from: &str, link: &str) -> bool {
        let applies = self.stops_popups && self.applies_to(page) && store::is_web(url);
        if !applies || self.popup_sites.iter().any(|h| h == store::host(page)) {
            return false;
        }
        let Ok(q) = Request::new(url, page, "other", "GET") else { return false };
        for e in [&self.own_popups, &self.popups].into_iter().flatten() {
            // The exceptions count even when no rule would stop it.
            let r = e.check_network_request_subset(&q, false, true);
            if r.filter.is_some() && (r.exception.is_none() || r.important) {
                return true;
            }
            if r.exception.is_some() {
                return false;
            }
        }
        let same_site = |other: &str| Request::new(url, other, "other", "GET").is_ok_and(|q| !q.is_third_party);
        let host = store::host(url);
        let helpful = |h: &str| host.strip_suffix(h).is_some_and(|x| x.is_empty() || x.ends_with('.'));
        !same_site(page)
            && !(store::is_web(from) && same_site(from))
            && !(store::is_web(link) && same_site(link))
            && !HELPFUL_POPUPS.iter().any(|h| helpful(h))
    }
    /// What the pages of this host need, when there is something.
    pub fn look(&mut self, url: &str) -> Option<Arc<Look>> {
        if !url.starts_with("http") || !self.applies_to(url) {
            return None;
        }
        let host = full_host(url);
        if let Some(l) = self.looks.get(host) {
            return Some(l.clone());
        }
        let own = self.own.as_ref().map(|e| e.url_cosmetic_resources(url)).unwrap_or_default();
        let r = self.engine.as_ref().map(|e| e.url_cosmetic_resources(url)).unwrap_or_default();
        let mut css = String::new();
        let mut hide = |s: &str| css.push_str(&format!("{s}{{display:none!important}}\n"));
        let mut lists: Vec<_> = r.hide_selectors.iter().filter(|s| !own.exceptions.contains(*s)).collect();
        lists.sort();
        lists.into_iter().chain(&own.hide_selectors).for_each(|s| hide(s));
        self.hidden.get(store::host(url)).into_iter().flatten().for_each(|s| hide(s));
        let rules: Vec<serde_json::Value> = r
            .procedural_actions
            .iter()
            .chain(&own.procedural_actions)
            .filter_map(|s| serde_json::from_str(s).ok())
            .collect();
        let generic = self.engine.is_some() && !r.generichide && !own.generichide;
        let guard = serde_json::json!({ "css": css, "rules": rules, "generic": generic });
        // A frame without an address belongs to the page that made it.
        let script = format!(
            "(()=>{{let w=self,l=location;try{{while(l.protocol==='about:'&&w!==w.parent){{w=w.parent;l=w.location}}if(l.hostname!=={})return}}catch{{return}}\n\
             {{{}\n{}}}\n({})({guard})}})()",
            serde_json::json!(host),
            own.injected_script,
            r.injected_script,
            crate::webtools::script(include_str!("../../pages/guard.js")),
        );
        self.last_look += 1;
        let look = Arc::new(Look {
            script,
            number: self.last_look,
            exceptions: r.exceptions.into_iter().chain(own.exceptions).collect(),
        });
        if self.looks.len() > 200 {
            self.looks.clear();
        }
        self.looks.insert(host.into(), look.clone());
        Some(look)
    }
    /// Style for the classes and ids that a page has, such as `.ad` and `#banner`.
    pub fn hide_names(&mut self, url: &str, names: &[String]) -> Option<String> {
        let look = self.look(url)?;
        let of = |sign: char| names.iter().filter_map(move |n| n.strip_prefix(sign));
        let v = self.engine.as_ref()?.hidden_class_id_selectors(of('.'), of('#'), &look.exceptions);
        let css: String = v.iter().map(|s| format!("{s}{{display:none!important}}\n")).collect();
        (!css.is_empty()).then_some(css)
    }
    pub fn load_popups(&mut self, data: &[u8]) {
        let mut m = Engine::default();
        self.popups = m.deserialize(data).is_ok().then_some(m);
    }
    pub fn load(&mut self, data: &[u8]) -> bool {
        let mut m = Engine::default();
        let ok = m.deserialize(data).is_ok();
        if ok {
            m.use_resources(resources());
            self.engine = Some(m);
            self.looks.clear();
        }
        ok
    }
    pub fn stats(&self) -> String {
        format!(
            "requests={} blocked={} avg_us={:.1} worst_us={}",
            self.checked,
            self.blocked,
            self.total.as_secs_f64() * 1e6 / self.checked.max(1) as f64,
            self.worst.as_micros()
        )
    }
}

/// With its `www.`, unlike `store::host`.
fn full_host(url: &str) -> &str {
    let r = url.split_once("://").map_or("", |x| x.1);
    let h = r.split(['/', '?', '#']).next().unwrap_or("");
    let h = h.rsplit('@').next().unwrap_or(h);
    h.split(':').next().unwrap_or(h)
}
/// Type and content of a `data:` address in base64.
fn read_data(url: &str) -> Option<(String, Vec<u8>)> {
    let (kind, content) = url.strip_prefix("data:")?.split_once(";base64,")?;
    Some((kind.into(), BASE64_STANDARD.decode(content).ok()?))
}

/// Name that the rules give to a kind of request.
pub fn resource_type(c: cef::ResourceType) -> &'static str {
    use cef::ResourceType;
    match c {
        ResourceType::MAIN_FRAME | ResourceType::SUB_FRAME => "subdocument",
        ResourceType::STYLESHEET => "stylesheet",
        ResourceType::IMAGE | ResourceType::FAVICON => "image",
        ResourceType::MEDIA => "media",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::SCRIPT | ResourceType::WORKER | ResourceType::SHARED_WORKER | ResourceType::SERVICE_WORKER => {
            "script"
        }
        ResourceType::XHR => "xmlhttprequest",
        ResourceType::PING => "ping",
        _ => "other",
    }
}

/// Rules from the user and from lists that are known to be safe can use every script.
fn trusted() -> ParseOptions {
    ParseOptions { permissions: PermissionMask::from_bits(1), ..Default::default() }
}
/// The scripts and the empty files that rules ask for by name.
fn resources() -> Vec<Resource> {
    let text = include_str!("../../pages/scriptlets.js");
    let parts = || text.split("\n/// ").skip(1).filter_map(|p| p.split_once('\n'));
    let shared: Vec<String> =
        parts().filter_map(|p| p.0.trim().strip_suffix(".fn").map(|n| format!("{n}.fn"))).collect();
    let mut v = vec![];
    for (names, code) in parts() {
        let mut names: Vec<String> = names.split_whitespace().map(String::from).collect();
        let safe = names.last().is_none_or(|n| n != "trusted");
        names.truncate(names.len() - !safe as usize);
        let shared_part = names[0].ends_with(".fn");
        if !shared_part {
            names.iter_mut().for_each(|n| n.push_str(".js"));
        }
        // A script starts at its function, which the filter engine then calls.
        let code = if shared_part { code } else { &code[code.find("function ").unwrap_or(0)..] };
        v.push(Resource {
            name: names.remove(0),
            aliases: names,
            kind: ResourceType::Mime(if shared_part {
                MimeType::FnJavascript
            } else {
                MimeType::ApplicationJavascript
            }),
            content: BASE64_STANDARD.encode(code),
            dependencies: if shared_part { vec![] } else { shared.clone() },
            permission: if safe { PermissionMask::default() } else { PermissionMask::from_bits(1) },
        });
    }
    let empty: [(&str, &[&str], MimeType, &str); 8] = [
        ("noop.js", &["noopjs", "blank-js"], MimeType::ApplicationJavascript, "(function(){})();"),
        ("noop.txt", &["nooptext", "blank-text"], MimeType::TextPlain, "\n"),
        ("noop.html", &["noopframe", "blank-html"], MimeType::TextHtml, "<!DOCTYPE html><title></title>"),
        ("noop.css", &["noopcss", "blank-css"], MimeType::TextCss, "\n"),
        ("noop.json", &["noopjson"], MimeType::ApplicationJson, "{}"),
        ("empty", &[], MimeType::TextPlain, ""),
        (
            "noop-vmap1.xml",
            &["noopvmap-1.0"],
            MimeType::TextXml,
            r#"<vmap:VMAP xmlns:vmap="http://www.iab.net/videosuite/vmap" version="1.0"></vmap:VMAP>"#,
        ),
        ("noop-vast3.xml", &["noopvast-3.0"], MimeType::TextXml, r#"<VAST version="3.0"></VAST>"#),
    ];
    v.extend(empty.map(|(name, aliases, kind, content)| Resource {
        name: name.into(),
        aliases: aliases.iter().map(|a| a.to_string()).collect(),
        kind: ResourceType::Mime(kind),
        content: BASE64_STANDARD.encode(content),
        dependencies: vec![],
        permission: PermissionMask::default(),
    }));
    v.push(Resource {
        name: "1x1.gif".into(),
        aliases: vec!["1x1-transparent.gif".into()],
        kind: ResourceType::Mime(MimeType::ImageGif),
        content: "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7".into(),
        dependencies: vec![],
        permission: PermissionMask::default(),
    });
    v
}

/// A list of rules on the web, and the name of its copy.
struct Source {
    file: String,
    url: String,
    trusted: bool,
    /// Without it, the previous rules stay in use.
    needed: bool,
}
const UBLOCK: &str = "https://ublockorigin.github.io/uAssets/filters";
const ADBLOCK_PLUS: &str = "https://easylist-downloads.adblockplus.org";
/// Lists for the sites in one language.
const LANGUAGES: [(&str, &str); 14] = [
    ("ar", "https://easylist-downloads.adblockplus.org/liste_ar.txt"),
    ("de", "https://easylist.to/easylistgermany/easylistgermany.txt"),
    ("es", "easylistspanish.txt"),
    ("fr", "liste_fr.txt"),
    ("it", "easylistitaly.txt"),
    ("ja", "https://filters.adtidy.org/extension/ublock/filters/7.txt"),
    ("ko", "https://cdn.jsdelivr.net/npm/@list-kr/filterslists@latest/dist/filterslist-uBlockOrigin-classic.txt"),
    ("nl", "easylistdutch.txt"),
    ("pl", "https://raw.githubusercontent.com/MajkiIT/polish-ads-filter/master/polish-adblock-filters/adblock.txt"),
    ("pt", "easylistportuguese.txt"),
    ("ru", "ruadlist.txt"),
    ("tr", "https://filters.adtidy.org/extension/ublock/filters/13.txt"),
    ("uk", "ruadlist.txt"),
    ("zh", "easylistchina.txt"),
];
pub fn languages() -> Vec<&'static str> {
    LANGUAGES.iter().map(|l| l.0).collect()
}
/// The list of the language of Lys, until the user chooses.
pub fn usual_languages(language: &str) -> Vec<String> {
    let l = crate::i18n::engine_tag(language);
    let l = l.split('-').next().unwrap_or_default();
    languages().into_iter().filter(|x| *x == l).map(String::from).collect()
}

fn sources(s: &Settings) -> Vec<Source> {
    let mut v: Vec<Source> = vec![];
    let mut add = |file: &str, url: String, trusted, needed| {
        if !v.iter().any(|x| x.url == url) {
            v.push(Source { file: format!("{file}.txt"), url, trusted, needed });
        }
    };
    add("easylist", "https://easylist.to/easylist/easylist.txt".into(), false, true);
    add("easyprivacy", "https://easylist.to/easylist/easyprivacy.txt".into(), false, true);
    for (file, name) in [
        ("ublock", "filters.min"),
        ("ublock-fixes", "quick-fixes"),
        ("ublock-unbreak", "unbreak"),
        ("ublock-privacy", "privacy.min"),
    ] {
        add(file, format!("{UBLOCK}/{name}.txt"), true, false);
    }
    if s.block_annoyances {
        add("annoyances", "https://secure.fanboy.co.nz/fanboy-annoyance_ubo.txt".into(), false, false);
        add("ublock-annoyances", format!("{UBLOCK}/annoyances-others.txt"), true, false);
    } else if s.block_cookie_notices {
        // The other list has it too.
        add("cookies", "https://secure.fanboy.co.nz/fanboy-cookiemonster_ubo.txt".into(), false, false);
    }
    if s.block_cookie_notices {
        add("ublock-cookies", format!("{UBLOCK}/annoyances-cookies.txt"), true, false);
    }
    let chosen = s.block_languages.clone().unwrap_or_else(|| usual_languages(&s.language));
    for (l, url) in LANGUAGES.iter().filter(|l| chosen.iter().any(|c| c == l.0)) {
        let url = if url.starts_with("https") { url.to_string() } else { format!("{ADBLOCK_PLUS}/{url}") };
        add(&format!("language-{l}"), url, false, false);
    }
    for url in s.block_lists.iter().filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
        let mut h = DefaultHasher::new();
        url.hash(&mut h);
        add(&format!("own-{:016x}", h.finish()), url.clone(), false, false);
    }
    v
}

/// Keeps what is for this engine in the parts that a list reserves to some browsers.
fn for_this_engine(list: &str) -> String {
    let holds = |text: &str| {
        text.split("||").any(|any| {
            any.split("&&").all(|x| {
                let x = x.trim().trim_matches(['(', ')']);
                let (not, name) = x.strip_prefix('!').map_or((false, x), |n| (true, n));
                matches!(name.trim(), "env_chromium" | "ext_ublock" | "true") != not
            })
        })
    };
    let mut open: Vec<bool> = vec![];
    let mut out = String::with_capacity(list.len());
    for line in list.lines() {
        if let Some(text) = line.strip_prefix("!#if ") {
            open.push(holds(text));
        } else if line.starts_with("!#else") {
            if let Some(x) = open.last_mut() {
                *x = !*x;
            }
        } else if line.starts_with("!#endif") {
            open.pop();
        } else if open.iter().all(|x| *x) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}
/// A rule about pop-ups, written for an engine that is only asked about them.
fn popup_rule(line: &str) -> Option<String> {
    const KINDS: [&str; 27] = [
        "popup",
        "popunder",
        "document",
        "doc",
        "subdocument",
        "frame",
        "script",
        "image",
        "stylesheet",
        "css",
        "object",
        "xmlhttprequest",
        "xhr",
        "websocket",
        "ping",
        "beacon",
        "media",
        "font",
        "other",
        "webrtc",
        "inline-script",
        "inline-font",
        "generichide",
        "ghide",
        "elemhide",
        "ehide",
        "all",
    ];
    if line.starts_with(['!', '[']) || line.contains("##") || line.contains("#@") || line.contains("#?#") {
        return None;
    }
    let (address, options) = line.rsplit_once('$')?;
    options.split(',').any(|o| o.trim() == "popup").then_some(())?;
    let left: Vec<_> =
        options.split(',').map(str::trim).filter(|o| !KINDS.contains(&o.trim_start_matches('~'))).collect();
    let bare = address.trim_start_matches("@@");
    let any = bare.is_empty() || bare == "*";
    match (any, left.is_empty()) {
        // It would stop everything.
        (true, true) => None,
        (true, false) => Some(format!("{}*${}", &address[..address.len() - bare.len()], left.join(","))),
        (false, true) => Some(address.into()),
        (false, false) => Some(format!("{address}${}", left.join(","))),
    }
}
/// Lists of rules, with whether they are trusted.
fn popup_engine(lists: &[(String, bool)]) -> Option<Engine> {
    let mut set = FilterSet::new(false);
    let mut found = false;
    for (list, is_trusted) in lists {
        let rules: Vec<String> = list.lines().filter_map(popup_rule).collect();
        found |= !rules.is_empty();
        set.add_filter_list(rules.join("\n"), if *is_trusted { trusted() } else { Default::default() });
    }
    found.then(|| Engine::new_with_filter_set(set))
}
/// Whether an answer is a list of rules, and not the page of an error.
fn is_list(text: &str, needed: bool) -> bool {
    let start = text.trim_start_matches('\u{feff}').trim_start();
    !start.starts_with('<')
        && text.lines().count() > 1
        && (!needed || start.starts_with("[Adblock") && text.len() > 100_000)
}

/// Only one thread prepares rules at a time. The settings may have changed again when its turn comes.
static PREPARING: Mutex<()> = Mutex::new(());
static WANTED: Mutex<String> = Mutex::new(String::new());

/// The rules of the lists, ready for the engine.
pub struct Rules {
    pub all: Vec<u8>,
    pub popups: Vec<u8>,
}

/// Runs on its own thread. Hands over the cached rules first, then refreshes them if they are older than 4 days
/// or if the lists are not the same.
pub fn prepare(s: &Settings, ready: impl Fn(Rules) + Send + 'static) {
    let sources = sources(s);
    let key = sources.iter().map(|x| format!("{} {}\n", x.file, x.url)).collect::<String>() + env!("CARGO_PKG_VERSION");
    if let Ok(mut w) = WANTED.lock() {
        w.clone_from(&key);
    }
    std::thread::spawn(move || {
        let is_wanted = || WANTED.lock().is_ok_and(|w| *w == key);
        let Ok(_turn) = PREPARING.lock() else { return };
        if !is_wanted() {
            return;
        }
        let d = store::profile_dir().join("filters");
        let _ = fs::create_dir_all(&d);
        let (cache, name) = (d.join("rules.bin"), d.join("rules.txt"));
        let popups = d.join("rules.popups.bin");
        let age = |f: &std::path::Path| {
            fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok())
        };
        let recent = |f: &std::path::Path| age(f).is_some_and(|a| a < Duration::from_secs(4 * 86400));
        if let Ok(all) = fs::read(&cache) {
            // Earlier versions did not keep the rules about pop-ups.
            let same = popups.is_file() && fs::read_to_string(&name).is_ok_and(|n| n == key);
            let fresh = recent(&cache);
            ready(Rules { all, popups: fs::read(&popups).unwrap_or_default() });
            if same && fresh {
                return;
            }
        }
        std::thread::scope(|t| {
            for x in sources.iter().filter(|x| !recent(&d.join(&x.file))) {
                let d = &d;
                t.spawn(move || {
                    let (f, tmp) = (d.join(&x.file), d.join(format!("{}.tmp", x.file)));
                    let received = http::save(&x.url, &tmp);
                    // Keep the previous list if the download failed or was truncated.
                    if received && fs::read_to_string(&tmp).is_ok_and(|s| is_list(&s, x.needed)) {
                        let _ = fs::rename(&tmp, &f);
                    } else {
                        let _ = fs::remove_file(&tmp);
                    }
                });
            }
        });
        let mut rules = FilterSet::new(false);
        let mut lists = vec![];
        for x in &sources {
            match fs::read_to_string(d.join(&x.file)) {
                Ok(s) => {
                    let s = for_this_engine(&s);
                    rules.add_filter_list(s.clone(), if x.trusted { trusted() } else { Default::default() });
                    lists.push((s, x.trusted));
                }
                Err(_) if x.needed => return,
                Err(_) => {}
            }
        }
        let all = Engine::new_with_filter_set(rules).serialize();
        let popups = popup_engine(&lists).unwrap_or_default().serialize();
        store::write("filters/rules.bin", &all);
        store::write("filters/rules.popups.bin", &popups);
        store::write("filters/rules.txt", key.as_bytes());
        tidy(&sources);
        if is_wanted() {
            ready(Rules { all, popups });
        }
    });
}
/// Deletes the copies of lists that are no longer used, and the files of earlier versions.
fn tidy(sources: &[Source]) {
    let d = store::profile_dir();
    for f in ["filters.bin", "easylist.txt", "easyprivacy.txt"] {
        let _ = fs::remove_file(d.join(f));
    }
    for f in fs::read_dir(d.join("filters")).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if !name.starts_with("rules.") && !sources.iter().any(|x| x.file == name) {
            let _ = fs::remove_file(f.path());
        }
    }
}

/// Whether a page asks another site for this. What cannot be told apart counts as another site.
pub fn is_from_elsewhere(url: &str, page: &str) -> bool {
    Request::new(url, page, "other", "GET").map_or(true, |q| q.is_third_party)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn blocker(rules: &str) -> Blocker {
        let mut b = Blocker::default();
        b.follow(&Settings { own_rules: rules.into(), ..Default::default() });
        b
    }
    #[test]
    fn tells_other_sites_apart() {
        assert!(!is_from_elsewhere("https://img.example.co.uk/a.png", "https://www.example.co.uk/"));
        assert!(is_from_elsewhere("https://other.co.uk/a.png", "https://www.example.co.uk/"));
        assert!(is_from_elsewhere("https://other.com/", "about:blank"));
    }
    #[test]
    fn keeps_the_parts_for_this_engine() {
        let list = "a\n!#if env_firefox\nb\n!#else\nc\n!#endif\n!#if !env_mobile && env_chromium\nd\n!#endif\n!#if cap_html_filtering\ne\n!#endif\nf";
        assert_eq!(for_this_engine(list), "a\nc\nd\nf\n");
    }
    #[test]
    fn follows_personal_rules() {
        let mut b = blocker(
            "||ads.example^\n@@||ads.example/kept.js\na.fr##.promo\na.fr##+js(trusted-set, x, 1)\n||pixel.example^$image,redirect=1x1.gif",
        );
        let mut check = |u: &str, k| match b.check(u, "https://a.fr/", k) {
            Verdict::Allowed => "allowed",
            Verdict::Blocked => "blocked",
            Verdict::Replaced(kind, _) if kind == "image/gif" => "replaced",
            Verdict::Replaced(..) => "?",
        };
        assert_eq!(check("https://ads.example/a.js", "script"), "blocked");
        assert_eq!(check("https://ads.example/kept.js", "script"), "allowed");
        assert_eq!(check("https://pixel.example/a", "image"), "replaced");
        let look = b.look("https://a.fr/").unwrap();
        assert!(
            look.script.contains(".promo{display:none") && look.script.contains("trustedSetConstant(\"x\", \"1\")")
        );
        assert!(!b.look("https://b.fr/").unwrap().script.contains("promo"));
    }
    #[test]
    fn reads_the_rules_about_popups() {
        let rule = |s: &str| popup_rule(s).unwrap_or_default();
        assert_eq!(rule("||ads.example^$popup"), "||ads.example^");
        assert_eq!(rule("$popup,third-party,domain=a.fr"), "*$third-party,domain=a.fr");
        assert_eq!(rule("@@||good.example^$popup,document"), "@@||good.example^");
        assert_eq!(rule("@@$popup,domain=a.fr"), "@@*$domain=a.fr");
        for other in
            ["*$popup", "||ads.example^", "||ads.example^$script", "||a.fr^$~popup", "a.fr##.popup", "! $popup"]
        {
            assert_eq!(rule(other), "", "{other}");
        }
    }
    #[test]
    fn stops_the_popups_of_scripts() {
        let b = blocker("||known-ad.example^$popup\n@@||partner.example^$popup");
        let stops = |url: &str, link: &str| b.stops_popup(url, "https://www.a.fr/page", "https://www.a.fr/page", link);
        // A press on a button or on the page itself.
        assert!(stops("https://ad.example/", ""));
        assert!(!stops("https://shop.a.fr/", ""));
        assert!(!stops("about:blank", ""));
        assert!(!stops("https://partner.example/", ""));
        assert!(!stops("https://accounts.google.com/o/oauth2", "") && !stops("https://www.paypal.com/pay", ""));
        assert!(stops("https://notpaypal.com/", "") && stops("https://paypal.com.example/", ""));
        // A press on a link opens that link, and nothing else.
        assert!(!stops("https://b.example/x", "https://b.example/x"));
        assert!(!stops("https://b.example/x?from=a", "https://www.b.example/x"));
        assert!(stops("https://ad.example/", "https://b.example/x"));
        assert!(stops("https://known-ad.example/", "https://known-ad.example/"));
        // A player in the page can open its own site.
        assert!(!b.stops_popup("https://video.example/1", "https://a.fr/", "https://player.video.example/", ""));
    }
    #[test]
    fn lets_popups_through_where_the_user_wants() {
        let stops = |change: fn(&mut Settings)| {
            let mut s = Settings::default();
            change(&mut s);
            let mut b = Blocker::default();
            b.follow(&s);
            b.stops_popup("https://ad.example/", "https://a.fr/", "https://a.fr/", "")
        };
        assert!(stops(|_| {}));
        assert!(!stops(|s| s.block_popups = false));
        assert!(!stops(|s| s.blocker = false));
        assert!(!stops(|s| s.allowed_sites.push("a.fr".into())));
        assert!(!stops(|s| s.popup_sites.push("a.fr".into())));
    }
    #[test]
    fn names_every_script_once() {
        let v = resources();
        let names: Vec<&String> = v.iter().flat_map(|r| std::iter::once(&r.name).chain(&r.aliases)).collect();
        assert_eq!(names.len(), names.iter().collect::<HashSet<_>>().len());
        assert!(names.len() > 100, "{}", names.len());
        assert!(v.iter().any(|r| r.name == "trusted-set-constant.js" && r.aliases == ["trusted-set.js"]));
    }
}
