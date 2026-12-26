//! What Lys serves to its own pages: the pages themselves, the icons of the sites and the files of the translator.
use super::*;
use crate::icons::ICONS;
use std::os::raw::c_int;

pub const SCHEME: &str = "lys";
pub const HOSTS: [&str; 2] = ["icons.lys", "translate.lys"];

/// Nobody can guess the addresses of the pages of Lys.
fn root() -> &'static str {
    static ROOT: OnceLock<String> = OnceLock::new();
    ROOT.get_or_init(|| {
        let mut b = [0; 16];
        getrandom::fill(&mut b).expect("no random numbers");
        format!("{SCHEME}://{}/", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
    })
}
/// Each page has its own address, so that Chromium never takes it for the one before.
pub fn address(tab: u64, page: u32) -> String {
    format!("{}{tab}/{page}", root())
}
pub fn is_ours(url: &str) -> bool {
    url.strip_prefix(SCHEME).is_some_and(|r| r.starts_with(':'))
}
/// Whether this is a page that the tab has shown.
pub fn is_address_of(url: &str, tab: u64, last: u32) -> bool {
    let number = url.strip_prefix(root()).and_then(|r| r.strip_prefix(&format!("{tab}/"))?.parse::<u32>().ok());
    number.is_some_and(|n| n > 0 && n <= last)
}

/// Draws the icons of a page, which come from a font of Windows.
const DRESS: &str = r#"<script>{const icons=/*ICONS*/,filled=/*FILLED*/;
const dress=i=>{const t=i.textContent,d=icons[t];if(!d||i.firstElementChild)return;
const full=filled.includes(t),paint=full?'stroke="none"':'stroke="currentColor"';
i.innerHTML='<svg viewBox="0 0 24 24" width="1.2em" height="1.2em" '+paint+' stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" style="display:block;margin:auto;width:1.2em;height:1.2em;fill:'+(full?'currentColor':'none')+'"><path d="'+d+'"/></svg>'};
new MutationObserver(v=>{for(const m of v){
if(m.type==='characterData'){const i=m.target.parentElement;if(i?.matches('i'))dress(i);continue}
if(m.target.matches?.('i'))dress(m.target);
for(const n of m.addedNodes)if(n.nodeType===1){if(n.matches('i'))dress(n);n.querySelectorAll('i').forEach(dress)}
}}).observe(document,{childList:true,subtree:true,characterData:true})}</script>"#;
/// The mark of a box that is checked, in the style of the pages.
const MARK: [&str; 2] = [
    r#"content:"\E73E";font:12px var(--glyphs);color:var(--base)"#,
    r#"content:"";width:14px;height:14px;background:var(--base);mask:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='%23000' stroke-width='2.4' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='M5 12.5l4.5 4.5L19 7.5'/%3E%3C/svg%3E")"#,
];
/// A switch is such a box too, with a dot in place of the mark.
const DOT: [&str; 2] = [r#"{content:"";scale:1;"#, r#"{content:"";mask:none;scale:1;"#];
/// The letters of the interface, in the pages too.
const FONTS: &str = r#"Inter,"Adwaita Sans",Cantarell,Ubuntu,"Noto Sans""#;
const SYSTEM_FONTS: [&str; 2] = [r#""Segoe UI Variable Text","Segoe UI""#, r#""Segoe UI Variable Display","Segoe UI""#];
/// Icons of the reading mode, which runs in websites. Some of them refuse HTML that comes from a script.
const ICON: &str = r#"(c=>{const make=(n,a)=>{const e=document.createElementNS('http://www.w3.org/2000/svg',n);for(const k in a)e.setAttribute(k,a[k]);return e},
i=document.createElement('i'),full=/*FILLED*/.includes(c),s=make('svg',{viewBox:'0 0 24 24',width:19,height:19,fill:full?'currentColor':'none',stroke:full?'none':'currentColor','stroke-width':1.5,'stroke-linecap':'round','stroke-linejoin':'round'});
s.style.cssText='display:block;margin:auto';s.append(make('path',{d:/*ICONS*/[c]||''}));i.setAttribute('aria-hidden','true');i.append(s);return i})(glyph)"#;
/// Linux often has no voice at all. Reading aloud then stops at once, and has to say why.
const NO_VOICE: [[&str; 2]; 2] = [
    ["{at=-1;draw()}};", "{at=-1;start.mute=!voices().length;pieces[i].node?.classList.remove('now');draw()}};"],
    [
        r"view.push(line(),round('\uE711',T.close,()=>close()));",
        r"view.push(line(),round('\uE711',T.close,()=>close()));if(start.mute&&!spoken())view.push(el('span',{class:'note'},T.no_voice.replace('speech-dispatcher','speech\u2060-\u2060dispatcher')));",
    ],
];
const LETTER: &str = "el('i',{class:'g','aria-hidden':'true'},glyph)";

fn with_icons(text: &str) -> String {
    let icons: HashMap<_, _> = ICONS.iter().copied().collect();
    let filled: Vec<_> = ICONS.iter().map(|i| i.0).filter(|c| crate::icons::is_filled(c)).collect();
    text.replace("/*ICONS*/", &json!(icons).to_string()).replace("/*FILLED*/", &json!(filled).to_string())
}
/// SmartScreen belongs to Windows.
const SMARTSCREEN: &str = "setting('smartscreen',row(T.smartscreen,T.smartscreen_hint,toggle('smartscreen')))";
/// What the settings page calls the engine.
const ENGINE: [&str; 2] = ["'WebView2 '+D.engine", "'Chromium '+D.engine"];
/// The settings also say when a new version is being installed, and when it only waits for Lys to start again.
const UPDATE: [[&str; 2]; 3] = [
    [
        "ready:T.update_waiting.replace('{0}',version)}",
        "ready:T.update_waiting.replace('{0}',version),installing:T.update_installing.replace('{0}',version),installed:T.update_installed.replace('{0}',version)}",
    ],
    [
        "state==='ready'?button(T.update_restart,",
        "state==='ready'||state==='installed'?button(state==='ready'?T.update_install:T.update_restart,",
    ],
    ["{disabled:state==='checking'}", "{disabled:state==='checking'||state==='installing'}"],
];
fn with_fonts(text: &str) -> String {
    SYSTEM_FONTS.iter().fold(text.into(), |t: String, f| t.replace(f, FONTS))
}
/// A script of `pages/` that draws something in a website.
pub fn dress_script(js: &str) -> String {
    let js = NO_VOICE.iter().fold(with_fonts(js), |t, [from, to]| t.replace(from, to));
    if js.contains(LETTER) { js.replace(LETTER, &with_icons(ICON)) } else { js }
}
pub fn dress(html: &str) -> String {
    static SCRIPT: OnceLock<String> = OnceLock::new();
    let script = SCRIPT.get_or_init(|| with_icons(DRESS));
    // Before the first script, wherever the page has it.
    let html = with_fonts(html).replace(MARK[0], MARK[1]).replace(DOT[0], DOT[1]).replace(SMARTSCREEN, "");
    let html = html.replace(ENGINE[0], ENGINE[1]);
    let html = UPDATE.iter().fold(html, |t, [from, to]| t.replace(from, to));
    match html.find("<script") {
        Some(i) => format!("{}{script}{}", &html[..i], &html[i..]),
        None => html,
    }
}

wrap_scheme_handler_factory! {
    pub(super) struct Pages;

    impl SchemeHandlerFactory {
        fn create(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            if frame.is_some_and(|f| f.is_main() == 0) {
                return None;
            }
            let (url, tab) = (taken(request?.url()), tab_of(browser?)?);
            let s = tab.lock();
            is_address_of(&url, tab.id, s.page.max(1)).then(|| answer(s.html.as_bytes().into(), "text/html"))
        }
    }
}
wrap_scheme_handler_factory! {
    pub(super) struct Files;

    impl SchemeHandlerFactory {
        fn create(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let url = taken(request?.url());
            // Sites cannot learn from these files which other sites the user knows.
            let kind = browser.and_then(|b| tab_of(b)).map(|t| t.lock().kind.clone());
            let file = match kind {
                Some(Kind::Internal | Kind::Worker(_)) => file_of(&url),
                _ => None,
            };
            let data = file.and_then(|f| std::fs::read(f).ok());
            Some(data.map_or_else(|| Answer::new(vec![].into(), String::new(), 404, Default::default()), |d| {
                answer(d, if url.contains("icons.lys") { "image/png" } else { "application/octet-stream" })
            }))
        }
    }
}
fn file_of(url: &str) -> Option<PathBuf> {
    let (host, path) = url.strip_prefix("https://")?.split(['?', '#']).next()?.split_once('/')?;
    let folder = match host {
        "icons.lys" => store::profile_dir().join("icons"),
        _ => crate::translate::root(),
    };
    let safe = path.split('/').all(|p| !p.is_empty() && !p.starts_with('.') && !p.contains(['\\', '%']));
    safe.then(|| folder.join(path))
}

/// A file that Lys gives in place of the network.
pub(super) fn answer(data: Vec<u8>, kind: &str) -> ResourceHandler {
    Answer::new(data.into(), kind.into(), 200, Default::default())
}
wrap_resource_handler! {
    struct Answer {
        data: Arc<[u8]>,
        kind: String,
        status: i32,
        read: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut c_int>,
            _callback: Option<&mut Callback>,
        ) -> c_int {
            if let Some(h) = handle_request {
                *h = 1;
            }
            1
        }
        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            if let Some(r) = response {
                r.set_status(self.status);
                // The type can come with its encoding.
                let (kind, set) = self.kind.split_once(';').unwrap_or((&self.kind, "charset=utf-8"));
                r.set_mime_type(Some(&text(kind.trim())));
                if kind.starts_with("text/") {
                    r.set_charset(Some(&text(set.trim().trim_start_matches("charset="))));
                }
                r.set_header_by_name(Some(&text("Access-Control-Allow-Origin")), Some(&text("*")), 1);
                r.set_header_by_name(Some(&text("Cache-Control")), Some(&text("no-cache")), 1);
            }
            if let Some(n) = response_length {
                *n = self.data.len() as i64;
            }
        }
        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: c_int,
            bytes_read: Option<&mut c_int>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> c_int {
            let from = self.read.load(Ordering::SeqCst);
            let n = (self.data.len() - from).min(bytes_to_read.max(0) as usize);
            unsafe { std::ptr::copy_nonoverlapping(self.data[from..].as_ptr(), data_out, n) };
            self.read.store(from + n, Ordering::SeqCst);
            if let Some(b) = bytes_read {
                *b = n as _;
            }
            (n > 0) as _
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_pages_have_an_address() {
        let a = address(7, 2);
        assert!(is_ours(&a) && is_address_of(&a, 7, 2) && is_address_of(&a, 7, 3));
        assert!(!is_address_of(&a, 8, 2) && !is_address_of(&a, 7, 1) && !is_address_of("lys://x/7/1", 7, 2));
        assert!(!is_ours("https://lys.example/") && !is_ours("lysergic://x"));
    }
    #[test]
    fn files_stay_in_their_folder() {
        assert!(file_of("https://icons.lys/0a.png?x").is_some_and(|f| f.ends_with("icons/0a.png")));
        for bad in ["https://icons.lys/../key", "https://icons.lys/%2e%2e/key", "https://icons.lys//key"] {
            assert!(file_of(bad).is_none(), "{bad}");
        }
    }
    /// Fails when the style of the pages changes without its replacement here.
    #[test]
    fn finds_what_comes_from_a_font() {
        let css = include_str!("../../../pages/pages.css");
        assert!(css.contains(MARK[0]) && css.contains(DOT[0]) && css.contains(SYSTEM_FONTS[0]));
        assert_eq!(css.matches("var(--glyphs)").count(), 2);
        assert!(include_str!("../../../pages/settings.html").contains(SMARTSCREEN));
        assert!(include_str!("../../../pages/settings.html").contains(ENGINE[0]));
        assert!(UPDATE.iter().all(|r| include_str!("../../../pages/settings.html").matches(r[0]).count() == 1));
        assert!(NO_VOICE.iter().all(|r| include_str!("../../../pages/reader.js").matches(r[0]).count() == 1));
    }
}
