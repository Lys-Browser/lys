//! Tools for the page on screen, its right-click menu and the search in its text.
use super::{
    popups::{BarMode, Item, PopoverKind, Target},
    *,
};
use crate::webtools::script;
use crate::{
    sharing,
    store::ReaderLook,
    translate::{self, Translator},
    webtools::{MenuLine, PageMenu, Shot},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Reader,
    Speak,
    Translate,
    Float,
    ShootVisible,
    ShootFull,
    ShootArea,
    Save,
    Pdf,
    Print,
    QrCode,
    Share,
    InstallSite,
    RemoveSite,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Opens the PDF file of the tab to write on it.
    Annotate,
    DevTools,
    /// Loads the page again without what the engine kept of it.
    ReloadFresh,
    /// Shows the page as narrow as a phone, or at its full width again.
    PhoneWidth,
}
impl Tool {
    pub(super) fn name(self) -> &'static str {
        self.text().0
    }
    /// Name of its text, and icon.
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Tool::Reader => ("reader", "\u{E736}"),
            Tool::Speak => ("read_aloud", "\u{E767}"),
            Tool::Translate => ("translate_page", "\u{F2B7}"),
            Tool::Float => ("float_video", FLOAT_GLYPH),
            Tool::ShootVisible => ("shoot_visible", "\u{E7F4}"),
            Tool::ShootFull => ("shoot_full", "\u{E7C3}"),
            Tool::ShootArea => ("shoot_area", "\u{F407}"),
            Tool::Save => ("save_page", "\u{E74E}"),
            Tool::Pdf => ("save_pdf", "\u{EA90}"),
            Tool::Print => ("print", "\u{E749}"),
            Tool::QrCode => ("qr_code", "\u{ED14}"),
            Tool::Share => ("share", "\u{E72D}"),
            Tool::InstallSite => ("install_site", "\u{ECAA}"),
            Tool::RemoveSite => ("remove_site", "\u{E74D}"),
            Tool::ZoomIn => ("zoom_in", "\u{E8A3}"),
            Tool::ZoomOut => ("zoom_out", "\u{E71F}"),
            Tool::ZoomReset => ("zoom_reset", "\u{E777}"),
            Tool::Annotate => ("annotate", "\u{E70F}"),
            Tool::DevTools => ("devtools", INSPECT_GLYPH),
            Tool::ReloadFresh => ("reload_fresh", "\u{E72C}"),
            Tool::PhoneWidth => ("phone_width", "\u{E8EA}"),
        }
    }
}
pub(super) const FLOAT_GLYPH: &str = "\u{E8A7}";
const INSPECT_GLYPH: &str = "\u{EC7A}";
/// The same steps as other browsers.
const ZOOMS: [f64; 17] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];
/// Shows the main video of the page in a small window over the others, or puts it back.
const FLOAT: &str = r#"(async on=>{
const shown=document.pictureInPictureElement;
if(shown){if(on!==true)await document.exitPictureInPicture();return 'ok'}
if(on===false)return 'ok';
const size=v=>v.videoWidth&&v.readyState?(v.paused?1:1e9)+v.clientWidth*v.clientHeight:0;
const v=[...document.querySelectorAll('video')].sort((a,b)=>size(b)-size(a))[0];
if(!v||!size(v)||on===true&&v.paused)return 'none';
v.disablePictureInPicture=false;
try{await v.requestPictureInPicture();return 'ok'}catch{return 'none'}
})"#;

fn tool(x: Tool) -> Item {
    let (name, glyph) = x.text();
    let keys = match x {
        Tool::ZoomIn => "Ctrl++".into(),
        Tool::ZoomOut => "Ctrl+-".into(),
        Tool::ZoomReset => "Ctrl+0".into(),
        Tool::Print => "Ctrl+P".into(),
        Tool::Save => "Ctrl+S".into(),
        Tool::DevTools => "F12".into(),
        _ => shortcuts::of(name),
    };
    Item::action(glyph, name, &keys, Action::Tool(x)).low()
}
/// Icon of an entry that the engine wrote.
fn line_glyph(name: &str) -> &'static str {
    match name {
        "back" => "\u{E72B}",
        "forward" => "\u{E72A}",
        "reload" => "\u{E72C}",
        "undo" => "\u{E7A7}",
        "redo" => "\u{E7A6}",
        "cut" => "\u{E8C6}",
        "copy" | "copyImage" => "\u{E8C8}",
        "paste" | "pasteAndMatchStyle" => "\u{E77F}",
        "selectAll" => "\u{E8B3}",
        "emoji" => "\u{E76E}",
        "copyLinkLocation" | "copyImageLocation" | "copyLink" | "copyLinkToHighlight" => "\u{E71B}",
        "saveLinkAs" | "saveImageAs" | "saveMediaAs" => "\u{E74E}",
        "openLinkInNewWindow" | "openLinkInNewTab" | "openImageInNewTab" => "\u{E8A7}",
        "inspectElement" => INSPECT_GLYPH,
        _ => "",
    }
}
/// Entries that Lys replaces with its own, or that only make sense in Edge.
fn is_replaced(name: &str) -> bool {
    matches!(name, "share" | "webCapture" | "webSelect" | "print" | "saveAs" | "pictureInPicture" | "createQrCode")
}
fn lines(v: Vec<MenuLine>) -> Vec<Item> {
    let mut out: Vec<Item> = vec![];
    for x in v {
        if x.separator {
            out.push(Item::separator());
        } else if !is_replaced(&x.name) && !x.label.is_empty() {
            let glyph = if x.checked { "\u{E73E}" } else { line_glyph(&x.name) };
            let has_lines = !x.inside.is_empty();
            let inside = lines(x.inside);
            let item = if !has_lines {
                Item::new(glyph, x.label, popups::key_names(&x.keys), Target::Engine(x.command))
            } else if inside.iter().all(Item::is_line) {
                continue;
            } else {
                Item::new(glyph, x.label, "\u{203A}", Target::Inside(inside))
            };
            out.push(item.low());
        }
    }
    out
}
/// Lines between groups neither start nor end a menu, and never follow each other.
fn tidy(v: &mut Vec<Item>) {
    let mut after_line = true;
    v.retain(|x| {
        let keep = !(x.is_line() && after_line);
        after_line = x.is_line();
        keep
    });
    if v.last().is_some_and(Item::is_line) {
        v.pop();
    }
}
/// Words shown in a menu, on one short line.
fn short(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 28 { s.chars().take(27).chain(['\u{2026}']).collect() } else { s }
}

impl App {
    // Menu of the page
    pub(super) fn page_menu(&mut self, id: u64, mut m: PageMenu) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]) else { return };
        let (is_site, Some(p)) = (o.is_site(), o.page()) else { return };
        let (parent, x, y) = p.corner();
        let point = window::to_window(parent, self.hwnd, (x + m.at.0, y + m.at.1));
        // The engine also offers the way forward when there is none.
        m.lines.retain(|x| id != self.active || x.name != "forward" || self.can_go(false));
        let mut v = lines(std::mem::take(&mut m.lines));
        let call =
            |glyph, title: String, f: Box<dyn FnOnce(&mut App)>| Item::new(glyph, title, "", Target::Call(f)).low();
        let mut before: Vec<Item> = vec![];
        if m.link.starts_with("http") {
            let open = |place| -> Box<dyn FnOnce(&mut App)> {
                let url = m.link.clone();
                Box::new(move |_| post(Event::LinkOpened(id, url, place)))
            };
            before.push(call("\u{E89F}", t("open_beside"), open(LinkPlace::Split)));
            before.push(call("\u{E7B3}", t("open_glance"), open(LinkPlace::Glance)));
            if !self.private {
                before.push(call("\u{E727}", t("open_private"), open(LinkPlace::Private)));
            }
            if links::clean(&m.link) != m.link {
                before.push(call("\u{E8C8}", t("copy_clean_link"), open(LinkPlace::Clipboard)));
            }
            let (url, title) = (m.link.clone(), m.link_text.split_whitespace().collect::<Vec<_>>().join(" "));
            let title = if title.is_empty() { host(&url).to_string() } else { title };
            before.push(call("\u{E736}", t("read_later"), Box::new(move |a| a.read_later(url, title))));
            before.push(Item::separator());
        }
        let words = m.selection.trim().to_string();
        if !words.is_empty() && !m.is_editable {
            let name = t("search_for").replace("{0}", &short(&words));
            let url = self.search_engine().search(&words.chars().take(1500).collect::<String>());
            before.push(call("\u{E721}", name, Box::new(move |a| a.open_tab(&url))));
            if is_site {
                before.push(call("\u{E767}", t("read_selection"), Box::new(move |a| a.read_page(id, "selection"))));
            }
            before.push(Item::separator());
        }
        if m.is_misspelled && m.is_editable && !words.is_empty() {
            let own = i18n::engine_tag(&self.data.settings.language);
            for x in engine::corrections(&words, &[&own, &self.data.settings.spelling]) {
                let text = x.clone();
                let write = move |a: &mut App| {
                    if let Some(p) = a.index_of(id).and_then(|i| a.tabs[i].page()) {
                        p.write_over(&text);
                    }
                };
                before.push(call("\u{E8D3}", x, Box::new(write)));
            }
            before.push(Item::separator());
        }
        let plain = m.link.is_empty() && words.is_empty() && !m.is_editable && m.source.is_empty();
        if is_site && (plain || m.is_video) {
            v.push(Item::separator());
            if m.is_video && id == self.active {
                v.push(tool(Tool::Float));
            }
            if plain {
                if id == self.active {
                    v.push(tool(Tool::Reader));
                    v.push(self.translate_item());
                    v.push(Item::new("\u{E90F}", t("page_tools"), "\u{203A}", Target::Inside(self.tool_items())).low());
                }
                let name = if self.is_to_read(&o.url) { "read_later_remove" } else { "read_later" };
                v.push(Item::action("\u{E736}", name, "", Action::ToggleReading(id)).low());
            }
        }
        // The tools of developers stay last.
        if let Some(i) = v.iter().position(|x| x.icon == INSPECT_GLYPH) {
            let inspect = v.remove(i);
            v.push(Item::separator());
            v.push(inspect);
        }
        before.extend(v);
        tidy(&mut before);
        if before.is_empty() {
            return;
        }
        self.close_popover();
        self.popover.point = point;
        self.waiting_menu = Some(m);
        self.show_items(PopoverKind::Page, before);
    }
    pub(super) fn choose_line(&mut self, m: Option<PageMenu>, command: i32) {
        let Some(m) = m else { return };
        // The command acts on the page that has the keyboard.
        self.focus_page();
        if let Some(p) = self.active_tab().and_then(|o| o.page()) {
            p.press(&m.opens(command));
        }
        m.choose(command);
    }

    // Tools
    pub(super) fn tool_items(&self) -> Vec<Item> {
        let Some(o) = self.active_tab() else { return vec![] };
        if pdf::local_path(&o.url).is_some_and(|_| is_pdf(&o.url)) {
            return [Tool::Annotate, Tool::Print].map(tool).into();
        }
        if !o.is_site() {
            return vec![];
        }
        let mut v = vec![];
        if o.is_pdf {
            v.push(tool(Tool::Annotate));
        } else {
            v.extend([Tool::Reader, Tool::Speak].map(tool));
            v.extend([self.translate_item(), tool(Tool::Float)]);
        }
        let shots = [Tool::ShootVisible, Tool::ShootArea, Tool::ShootFull].map(tool).into();
        v.push(Item::action("\u{E721}", "find", &shortcuts::of("find"), Action::Find).low());
        v.push(Item::new("\u{E722}", t("shoot"), "\u{203A}", Target::Inside(shots)).low());
        v.push(Item::separator());
        v.extend([Tool::ZoomIn, Tool::ZoomOut].map(tool));
        if (o.zoom - 1.0).abs() > 0.004 {
            v.push(tool(Tool::ZoomReset));
        }
        v.push(Item::separator());
        v.extend([Tool::Save, Tool::Pdf, Tool::Print].map(tool));
        v.push(Item::separator());
        v.extend([Tool::QrCode, Tool::Share].map(tool));
        if !self.private {
            v.push(tool(if self.site_app(&o.url).is_some() { Tool::RemoveSite } else { Tool::InstallSite }));
        }
        v.push(Item::separator());
        v.push(tool(Tool::DevTools));
        v
    }
    pub(super) fn zoom_items(&self) -> Vec<Item> {
        [Tool::ZoomIn, Tool::ZoomOut, Tool::ZoomReset].map(tool).into()
    }
    /// Tells how something went, under the menu button.
    pub(super) fn say(&mut self, icon: &'static str, text: &str, more: Vec<Item>) {
        self.say_text(icon, t(text), more);
    }
    pub(super) fn is_hidden_test(&self) -> bool {
        cfg!(debug_assertions) && std::env::var_os("LYS_TEST_FAST_SLEEP").is_some()
    }
    fn say_text(&mut self, icon: &'static str, text: String, more: Vec<Item>) {
        let mut v = vec![Item::info(icon, text, "")];
        v.extend(more);
        // It takes the keyboard, so a window in the background says nothing.
        if self.is_hidden_test() || window::is_foreground(self.hwnd) || window::is_foreground(self.popover_hwnd) {
            self.show_items(PopoverKind::Answer, v);
        }
    }
    pub(super) fn run_tool(&mut self, x: Tool) {
        let id = self.active;
        let usable = |o: &&Tab| o.is_site() || is_pdf(&o.url) && matches!(x, Tool::Annotate | Tool::Print);
        let Some((o, p)) = self.active_tab().filter(usable).and_then(|o| Some((o, o.page()?))) else {
            return;
        };
        let (url, title) = (o.url.clone(), o.name());
        match x {
            Tool::Reader => self.read_page(id, "reader"),
            Tool::Speak => self.read_page(id, "speak"),
            Tool::Translate => self.toggle_translation(id),
            Tool::Float => {
                p.run_as_click(&format!("{FLOAT}()"), move |v| {
                    if v == "none" {
                        post(Event::Told(id, "\u{E714}", "no_video"));
                    }
                });
            }
            Tool::ShootVisible => p.shoot(Shot::Visible, move |v| post(Event::Captured(id, v))),
            Tool::ShootFull => p.shoot(Shot::Full, move |v| post(Event::Captured(id, v))),
            Tool::ShootArea => {
                let o = serde_json::json!({ "text": t("shoot_area_hint") });
                p.run_script(&format!("{}({o})", script(include_str!("../../../pages/area.js"))));
                self.focus_page();
            }
            Tool::Save => p.save_as(),
            Tool::Print => p.print(),
            Tool::Pdf => {
                let path = self.new_file(&title, "pdf");
                let done = path.clone();
                p.save_pdf(&path, move |ok| post(Event::FileSaved(id, ok.then_some(done))));
            }
            Tool::QrCode => match sharing::qr_code(&links::clean(&url)) {
                Some(q) => {
                    let name = Item::info("\u{E774}", host(&url).to_string(), "");
                    let copy = Item::new("\u{E8C8}", t("copy_link"), "", Target::Copy(links::clean(&url)));
                    self.show_items(PopoverKind::Answer, vec![Item::code(q), name, copy]);
                }
                None => self.say("\u{E7BA}", "qr_too_long", vec![]),
            },
            Tool::Share => {
                if !sharing::share(&links::clean(&url), &title) {
                    self.say("\u{E7BA}", "share_failed", vec![]);
                }
            }
            Tool::InstallSite => p.list_icons(id),
            Tool::RemoveSite => {
                if let Some(i) = self.site_app(&url) {
                    self.remove_site(i);
                    self.say("\u{E73E}", "site_removed", vec![]);
                }
            }
            Tool::ZoomIn | Tool::ZoomOut | Tool::ZoomReset => {
                let now = o.zoom;
                let v = match x {
                    Tool::ZoomIn => ZOOMS.into_iter().find(|z| *z > now + 0.004),
                    Tool::ZoomOut => ZOOMS.into_iter().rev().find(|z| *z < now - 0.004),
                    _ => Some(1.0),
                };
                if let Some(v) = v {
                    p.zoom(v);
                    self.zoom_changed(id, v);
                }
            }
            Tool::Annotate => self.annotate(id),
            Tool::DevTools => p.open_devtools(),
            Tool::ReloadFresh => p.reload_fresh(),
            Tool::PhoneWidth => {
                if let Some(o) = self.tab_mut(id) {
                    o.phone = !o.phone;
                }
                self.layout();
                self.invalidate();
            }
        }
    }

    // Reading mode and voices
    /// `mode` is `reader`, `speak` or `selection`.
    pub(super) fn read_page(&mut self, id: u64, mode: &'static str) {
        let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) else { return };
        const NAMES: [&str; 20] = [
            "reader",
            "read_aloud",
            "minutes",
            "text_smaller",
            "text_bigger",
            "narrower",
            "wider",
            "auto",
            "light",
            "sepia",
            "dark",
            "previous",
            "next",
            "pause",
            "resume",
            "stop",
            "speed",
            "voice",
            "no_voice",
            "close",
        ];
        let strings: HashMap<_, _> = NAMES.iter().map(|n| (*n, t(n))).collect();
        let o = serde_json::json!({
            "mode": mode, "strings": strings, "hue": self.data.spaces[self.current_space].hue, "dark": self.dark(),
            "language": i18n::engine_tag(&self.data.settings.language), "prefs": self.data.settings.reader,
        });
        p.ask(&format!("{}({o})", script(include_str!("../../../pages/reader.js"))), move |v| {
            if v == "none" {
                post(Event::Told(id, "\u{E736}", if mode == "selection" { "nothing_selected" } else { "no_article" }));
            }
        });
        if id == self.active {
            self.focus_page();
        }
    }
    pub(super) fn reader_changed(&mut self, text: &str) {
        if let Ok(look) = serde_json::from_str::<ReaderLook>(text) {
            self.data.settings.reader = look.checked();
            self.data.dirty = true;
        }
    }
    pub(super) fn told(&mut self, id: u64, icon: &'static str, text: &str) {
        if id == self.active {
            self.say(icon, text, vec![]);
        }
    }

    // Translation
    fn translate_item(&self) -> Item {
        let on = self.active_tab().is_some_and(|o| o.translation.is_some());
        let (_, glyph) = Tool::Translate.text();
        let name = if on { "show_original" } else { "translate_page" };
        Item::action(glyph, name, &shortcuts::of("translate_page"), Action::Tool(Tool::Translate)).low()
    }
    fn toggle_translation(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        if self.tabs[i].translation.take().is_some() {
            if let Some(x) = &mut self.translator {
                x.cancel(id);
            }
            if let Some(p) = self.tabs[i].page() {
                p.run_quietly("window.__lysTranslation?.stop()");
            }
            return;
        }
        if let Some(part) = self.language_received {
            return self.show_language_progress(part);
        }
        if let Some(p) = self.tabs[i].page() {
            p.ask(&format!("{}({{detect:true}})", script(include_str!("../../../pages/translate.js"))), move |v| {
                post(Event::LanguageFound(id, v.as_str().unwrap_or_default().into()));
            });
        }
    }
    pub(super) fn language_found(&mut self, id: u64, language: &str) {
        let (from, to) = (translate::code(language), translate::code(&i18n::engine_tag(&self.data.settings.language)));
        if from.is_empty() || from == to {
            self.told(id, "\u{F2B7}", if from == to { "translate_same" } else { "translate_unknown" });
        } else if translate::is_ready(&from, &to) {
            self.start_translation(id, from, to);
        } else {
            window::get_language(id, from, to, None);
        }
    }
    pub(super) fn language_step(&mut self, id: u64, from: String, to: String, step: translate::Step) {
        match step {
            translate::Step::Needs(size, files) if id == self.active => {
                let get = move |a: &mut App| {
                    a.show_language_progress(0.0);
                    window::get_language(id, from, to, Some(files));
                };
                let size = t("translate_needs").replace("{0}", &(size >> 20).max(1).to_string());
                let more = vec![
                    Item::info("\u{E72E}", t("translate_private"), ""),
                    Item::separator(),
                    Item::new("\u{E896}", t("translate_download"), "", Target::Call(Box::new(get))),
                ];
                self.say_text("\u{F2B7}", size, more);
            }
            translate::Step::Needs(..) => {}
            translate::Step::Received(part) => {
                self.language_received = Some(part);
                self.set_progress(part);
            }
            translate::Step::Ready => {
                self.language_received = None;
                if self.set_progress(1.0) {
                    self.close_popover();
                }
                self.refresh_languages();
                self.start_translation(id, from, to);
            }
            translate::Step::Failed(why) => {
                if why != "translate_busy" {
                    self.language_received = None;
                }
                self.told(id, "\u{E7BA}", why);
            }
        }
    }
    fn show_language_progress(&mut self, part: f32) {
        self.language_received = Some(part);
        let x = Item::info("\u{E896}", t("translate_loading"), "").with_progress(part);
        self.show_items(PopoverKind::Answer, vec![x]);
    }
    fn start_translation(&mut self, id: u64, from: String, to: String) {
        let Some(i) = self.index_of(id).filter(|i| self.tabs[*i].is_site()) else { return };
        let site = host(&self.tabs[i].url).to_string();
        self.tabs[i].translation = Some([from, to, site]);
        if let Some(p) = self.tabs[i].page() {
            p.run_quietly(&format!("{}({{}})", script(include_str!("../../../pages/translate.js"))));
        }
    }
    /// The next pages of a translated site are translated too.
    pub(super) fn go_on_translating(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        let Some([from, to, site]) = self.tabs[i].translation.take() else { return };
        if site == host(&self.tabs[i].url) {
            self.start_translation(id, from, to);
        }
    }
    pub(super) fn translate_texts(&mut self, id: u64, v: &serde_json::Value) {
        let Some([from, to, _]) = self.index_of(id).and_then(|i| self.tabs[i].translation.clone()) else { return };
        if self.translator.is_none() {
            self.translator = self.data.env.as_ref().and_then(|env| Translator::new(env, self.hwnd).ok());
        }
        if let Some(x) = &mut self.translator {
            x.translate(id, &v["job"], &from, &to, &v["texts"]);
        }
    }
    pub(super) fn translated(&mut self, id: u64, v: &serde_json::Value) {
        let Some(i) = self.index_of(id).filter(|i| self.tabs[*i].translation.is_some()) else { return };
        if !v["error"].is_null() {
            // The engine may be short of memory, so a new one starts next time.
            self.translator = None;
            self.toggle_translation(id);
            return self.told(id, "\u{E7BA}", "translate_failed");
        }
        if let Some(p) = self.tabs[i].page() {
            p.run_quietly(&format!("window.__lysTranslation?.receive({v})"));
        }
    }

    // Floating video
    /// A video goes on in a small window when the user leaves its tab, and comes back with the tab.
    pub(super) fn float_on_leave(&self, from: u64, to: u64) {
        if !self.data.settings.auto_float || from == to {
            return;
        }
        let video = |id: u64| {
            let o = self.index_of(id).map(|i| &self.tabs[i])?;
            let playing = o.player.as_ref().filter(|p| p.video)?;
            Some((o.page()?, !playing.paused))
        };
        if let Some((p, true)) = video(from) {
            p.run_as_click(&format!("{FLOAT}(true)"), |_| {});
        }
        if let Some((p, _)) = video(to) {
            p.run_as_click(&format!("{FLOAT}(false)"), |_| {});
        }
    }

    // Captures and files
    pub(super) fn area_chosen(&mut self, id: u64, area: [f32; 4]) {
        let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) else { return };
        if area.iter().all(|v| v.is_finite() && *v >= 0.0) && area[2] > 0.0 && area[3] > 0.0 {
            p.shoot(Shot::Part(area), move |v| post(Event::Captured(id, v)));
        }
    }
    pub(super) fn captured(&mut self, id: u64, picture: Option<Vec<u8>>) {
        let Some(picture) = picture.map(Rc::new) else { return self.say("\u{E7BA}", "shoot_failed", vec![]) };
        let name = self.index_of(id).map_or(String::new(), |i| host(&self.tabs[i].url).to_string());
        let copied = picture.clone();
        let copy = move |a: &mut App| {
            if window::copy_picture(a.hwnd, &copied).is_err() {
                a.say("\u{E7BA}", "shoot_failed", vec![]);
            }
        };
        let save = move |a: &mut App| {
            let path = a.new_file(&name, "png");
            let ok = std::fs::write(&path, picture.as_slice()).is_ok();
            a.file_saved(ok.then_some(path));
        };
        let more = vec![
            Item::separator(),
            Item::new("\u{E8C8}", t("copy_picture"), "", Target::Call(Box::new(copy))),
            Item::new("\u{E74E}", t("save_picture"), "", Target::Call(Box::new(save))),
        ];
        self.say("\u{E722}", "shoot_ready", more);
    }
    pub(super) fn file_saved(&mut self, path: Option<String>) {
        let Some(path) = path else { return self.say("\u{E7BA}", "save_failed", vec![]) };
        let name = std::path::Path::new(&path).file_name().map_or(path.clone(), |n| n.to_string_lossy().into());
        let shown = path.clone();
        let open = move |_: &mut App| {
            window::open_file(&path);
        };
        let show = move |_: &mut App| window::show_in_folder(&shown);
        let more = vec![
            Item::info("\u{E7C3}", name, ""),
            Item::separator(),
            Item::new("\u{E8E5}", t("open"), "", Target::Call(Box::new(open))),
            Item::new("\u{E838}", t("show_in_folder"), "", Target::Call(Box::new(show))),
        ];
        self.say("\u{E73E}", "saved_in_downloads", more);
    }
    /// A file that does not exist yet in the folder of downloads, named after a page.
    pub(super) fn new_file(&self, name: &str, kind: &str) -> String {
        let name = store::file_name(name, 80);
        let name = if name.is_empty() { window::APP_NAME.into() } else { name };
        let folder = std::path::PathBuf::from(self.download_folder());
        store::free_file(&folder, &name, kind).to_string_lossy().into()
    }

    // Zoom of each site
    pub(super) fn zoom_changed(&mut self, id: u64, v: f64) {
        let private = self.private;
        let Some(o) = self.tab_mut(id).filter(|o| o.is_site()) else { return };
        let site = host(&o.url).to_string();
        let same = (o.zoom - v).abs() < 0.004;
        o.zoom = v;
        if same {
            return;
        }
        // Nothing of a private window is kept.
        if !private && !site.is_empty() {
            if (v - 1.0).abs() < 0.004 {
                self.data.settings.zooms.remove(&site);
            } else {
                self.data.settings.zooms.insert(site.clone(), v);
            }
            self.data.dirty = true;
            // The other tabs of the site follow.
            for o in self.tabs.iter_mut().filter(|o| o.id != id && host(&o.url) == site) {
                o.zoom = v;
                if let Some(p) = &o.page {
                    p.zoom(v);
                }
            }
        }
        self.layout();
    }
    /// Gives a page the zoom that the user chose for its site.
    pub(super) fn apply_zoom(&mut self, id: u64) {
        let Some(i) = self.index_of(id).filter(|i| self.tabs[*i].is_site()) else { return };
        let v = self.data.settings.zooms.get(host(&self.tabs[i].url)).copied().unwrap_or(1.0);
        let o = &mut self.tabs[i];
        if (o.zoom - v).abs() > 0.004 {
            o.zoom = v;
            if let Some(p) = &o.page {
                p.zoom(v);
            }
            self.layout();
        }
    }

    // Sites as apps
    fn site_app(&self, url: &str) -> Option<usize> {
        let origin = store::origin(url);
        self.data.settings.site_apps.iter().position(|a| store::origin(&a.url) == origin)
    }
    /// The icon of a tab is too small for the taskbar, so a site is only installed once its big one is there.
    pub(super) fn icons_listed(&mut self, id: u64, page: &str, answer: &str) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]).filter(|o| o.is_site()) else { return };
        let url = o.url.split(['?', '#']).next().unwrap_or_default().to_string();
        // The title of a page is often a sentence.
        let name = Some(o.name()).filter(|n| n.chars().count() <= 40).unwrap_or_else(|| host(&url).to_string());
        let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
        let answer = read(answer);
        let part = |key: &str| answer[key].as_str().unwrap_or_default();
        window::get_site_icon(id, url, name, read(page), (part("url").to_string(), read(part("data"))));
    }
    pub(super) fn install_site(&mut self, url: &str, name: &str, mut icon: Vec<Vec<u8>>) {
        if self.site_app(url).is_some() {
            return;
        }
        if icon.is_empty() {
            icon.extend(std::fs::read(icon_path(url)));
        }
        match sharing::install_site(url, name, &icon) {
            Ok(a) => {
                self.data.settings.site_apps.push(a);
                (self.data.dirty, self.data.changed.settings) = (true, true);
                self.say("\u{E73E}", "site_installed", vec![]);
            }
            Err(_) => self.say("\u{E7BA}", "install_failed", vec![]),
        }
    }
    pub(super) fn remove_site(&mut self, i: usize) {
        if i < self.data.settings.site_apps.len() {
            sharing::remove_site(&self.data.settings.site_apps.remove(i));
            (self.data.dirty, self.data.changed.settings) = (true, true);
        }
    }

    /// Follows the setting about videos that start by themselves.
    pub(super) fn apply_autoplay(&self) {
        for p in self.tabs.iter().filter(|o| !o.is_app_page()).filter_map(Tab::page) {
            p.block_autoplay(self.data.settings.block_autoplay);
        }
    }

    // PDF files
    /// Opens the PDF file of a tab in a page that can write on it.
    pub(super) fn annotate(&mut self, id: u64) {
        let Some(o) = self.index_of(id).map(|i| &self.tabs[i]) else { return };
        if let Some(path) = pdf::local_path(&o.url) {
            return self.open_pdf(id, std::fs::read(path).ok());
        }
        let js = format!(
            "(async()=>{{const b=await(await fetch(location.href,{{cache:'force-cache'}})).blob();\
            if(b.size>{})return '';const f=new FileReader;\
            return new Promise(d=>{{f.onload=()=>d(f.result.split(',')[1]);f.readAsDataURL(b)}})}})()",
            pdf::MAX_SIZE
        );
        if let Some(p) = o.page() {
            p.run_as_click(&js, move |v| {
                use base64::Engine;
                let bytes = v.as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok());
                post(Event::PdfRead(id, bytes));
            });
        }
    }
    pub(super) fn open_pdf(&mut self, from: u64, bytes: Option<Vec<u8>>) {
        let Some(bytes) = bytes.filter(|v| !v.is_empty() && v.len() <= pdf::MAX_SIZE) else {
            return self.told(from, "\u{E7BA}", "pdf_unreadable");
        };
        let name = self.index_of(from).map_or(String::new(), |i| self.tabs[i].name());
        self.open_tab(PDF_URL);
        let id = self.active;
        if let Some(o) = self.tab_mut(id) {
            // Named after the file, and kept awake: what is drawn only lives in the page.
            (o.custom_name, o.has_input) = (name, true);
        }
        self.pdfs.insert(id, window::open_pdf(id, bytes));
    }
    pub(super) fn pdf_message(&mut self, id: u64, key: &str, v: &serde_json::Value) {
        match key {
            "page" => {
                let n = |k: &str| v[k].as_u64().unwrap_or(0) as u32;
                if let Some(x) = self.pdfs.get(&id) {
                    let _ = x.send(pdf::Job::Draw(n("page"), n("width")));
                }
            }
            "ready" => {
                if let Some(x) = self.pdfs.get(&id) {
                    let _ = x.send(pdf::Job::Sizes);
                } else {
                    self.send(id, "refused", "unreadable".into());
                }
            }
            "save" => {
                let name = self.index_of(id).map_or(String::new(), |i| self.tabs[i].name());
                let name = name.strip_suffix(".pdf").unwrap_or(&name);
                let path = self.new_file(&format!("{name} ({})", t("annotated")), "pdf");
                if let (Some(x), Ok(marks)) = (self.pdfs.get(&id), serde_json::from_value(v.clone())) {
                    let _ = x.send(pdf::Job::Save(marks, path.into()));
                }
            }
            _ => {}
        }
    }
    pub(super) fn pdf_answered(&mut self, id: u64, x: pdf::Answer) {
        match x {
            pdf::Answer::Opened(sizes) => self.send(id, "pages", serde_json::json!(sizes)),
            pdf::Answer::Refused(why) => self.send(id, "refused", why.into()),
            pdf::Answer::Drawn(page, data) => {
                self.send(id, "picture", serde_json::json!({ "page": page, "data": data }));
            }
            pdf::Answer::Saved(path) => {
                self.send(id, "saved", path.is_some().into());
                self.file_saved(path.map(|p| p.to_string_lossy().into()));
            }
        }
    }

    // Error pages
    pub(super) fn show_error(&mut self, id: u64, kind: &str) {
        let Some(i) = self.index_of(id).filter(|i| self.tabs[*i].is_site()) else { return };
        let j = serde_json::json!({
            "strings": i18n::all(), "space": self.data.spaces[self.current_space], "dark": self.dark(),
            "language": i18n::engine_tag(&self.data.settings.language), "site": host(&self.tabs[i].url),
            "kind": if kind == "maybe" { "refused" } else { kind },
        });
        let html = pages::fill(include_str!("../../../pages/error.html"), &j);
        let Some(p) = self.tabs[i].page() else { return };
        if kind == "crash" {
            p.html(&html);
        } else {
            // Written over the page of the engine, so that the address and the way back stay the same.
            let html = serde_json::Value::from(engine::dress(&html));
            // The engine has no status for a refused connection, only its page tells.
            let check = match kind {
                "maybe" => "/ERR_(CONNECTION|EMPTY|ADDRESS|TUNNEL|PROXY)_/.test(document.documentElement.innerHTML)&&",
                _ => "",
            };
            p.run_script(&format!("{check}(document.open(),document.write({html}),document.close())"));
        }
    }

    // Search in the page
    pub(super) fn find(&mut self) {
        if self.active_tab().and_then(Tab::page).is_none() {
            return;
        }
        if self.is_finding() {
            return window::select_all(self.edit);
        }
        self.open_editor(BarMode::Find);
        self.find_again();
    }
    pub fn is_searching_page(&self) -> bool {
        self.is_finding()
    }
    pub(super) fn is_finding(&self) -> bool {
        self.bar.open && self.bar.is_for(BarMode::Find)
    }
    pub(super) fn find_again(&mut self) {
        let text = window::text(self.edit);
        self.find_text.clone_from(&text);
        self.bar.count = None;
        if let (Some(p), Some(env)) = (self.active_tab().and_then(Tab::page), &self.data.env) {
            let _ = p.find(env, &text, self.active);
        }
        window::repaint(self.bar_hwnd);
    }
    pub(super) fn find_step(&mut self, forward: bool) {
        if !self.is_finding() {
            return self.find();
        }
        if let Some(p) = self.active_tab().and_then(Tab::page) {
            p.find_step(forward);
        }
    }
    pub(super) fn found(&mut self, id: u64) {
        if id == self.active && self.is_finding() {
            let typed = !self.find_text.is_empty();
            self.bar.count = self.active_tab().and_then(Tab::page).filter(|_| typed).map(Page::found);
            window::repaint(self.bar_hwnd);
            window::announce(self.bar_hwnd);
        }
    }
    pub(super) fn stop_finding(&self) {
        if let (Some(p), Some(env)) = (self.active_tab().and_then(Tab::page), &self.data.env) {
            let _ = p.find(env, "", self.active);
        }
    }
}

fn is_pdf(url: &str) -> bool {
    url.split(['?', '#']).next().is_some_and(|u| u.to_lowercase().ends_with(".pdf"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menus_have_no_stray_line() {
        let item = || Item::info("", "x".into(), "");
        let line = Item::separator;
        let mut v = vec![line(), item(), line(), line(), item(), line()];
        tidy(&mut v);
        assert_eq!(v.iter().map(Item::is_line).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(short("  a   b "), "a b");
        assert_eq!(short(&"a".repeat(40)).chars().count(), 28);
    }
    #[test]
    fn scripts_are_calls() {
        assert!(script(include_str!("../../../pages/reader.js")).starts_with("(o=>{"));
        assert!(script(include_str!("../../../pages/area.js")).ends_with("})"));
        // Icons are drawn, since the font of Windows is not there.
        let reader = script(include_str!("../../../pages/reader.js"));
        assert!(reader.contains("createElementNS") && !reader.contains("{class:'g'") && !reader.contains("Segoe UI"));
        assert!(is_pdf("https://a.fr/x.PDF?y=1#page=2") && !is_pdf("https://a.fr/pdf"));
    }
}
