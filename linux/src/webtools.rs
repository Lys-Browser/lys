//! What Lys does with the page on screen: its menu, the search in its text, captures, printing and copies.
use crate::{
    app::{Event, post},
    engine::{Chromium, Page, SAVING},
    store,
    x11::{self, Handle},
};
use cef::*;
use serde_json::{Value, json};
use std::time::Instant;

/// One line of the menu that the engine prepares for a right click.
pub struct MenuLine {
    /// Name that does not depend on the language.
    pub name: String,
    pub label: String,
    pub keys: String,
    pub command: i32,
    pub checked: bool,
    pub separator: bool,
    pub inside: Vec<MenuLine>,
}

/// A right click that waits for a choice. Dropping it chooses nothing.
pub struct PageMenu {
    pub lines: Vec<MenuLine>,
    pub link: String,
    pub link_text: String,
    /// Address of the picture or the video under the mouse.
    pub source: String,
    pub selection: String,
    pub is_editable: bool,
    pub is_video: bool,
    /// The word under the mouse is wrong for the spell checker, and selected.
    pub is_misspelled: bool,
    /// In pixels, from the corner of the page.
    pub at: (i32, i32),
    pub callback: Option<RunContextMenuCallback>,
}
impl PageMenu {
    /// The address that a command opens in a tab, which is not always the link.
    pub fn opens(&self, command: i32) -> String {
        let text = self.selection.trim();
        match command {
            // A picture, then a video or a sound.
            50123 | 50125 | 50136 => self.source.clone(),
            // The selected text, when it is an address.
            50190 if store::is_web(text) => text.into(),
            50190 => format!("https://{text}"),
            _ => self.link.clone(),
        }
    }
    /// Lets the engine run one of its own commands.
    pub fn choose(mut self, command: i32) {
        // Those that save something, which ask for the place themselves.
        if matches!(command, 50103 | 50120 | 50130 | 50131 | 50170 | 35004) {
            SAVING.set(Some(Instant::now()));
        }
        if let Some(c) = self.callback.take() {
            crate::engine::on_chromium(move || c.cont(command, Default::default()));
        }
    }
}
impl Drop for PageMenu {
    fn drop(&mut self) {
        if let Some(c) = self.callback.take() {
            crate::engine::on_chromium(move || c.cancel());
        }
    }
}
/// Without the mark of the key that opens an entry: `Cop&y` is `Copy`, and `コピー(&C)` is `コピー`.
pub fn plain_label(s: &str) -> String {
    let mut s = s.to_string();
    if let Some(i) = s.find("(&") {
        if let Some(end) = s[i..].find(')') {
            s.replace_range(i..=i + end, "");
        }
    }
    s.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&").trim().into()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shot {
    Visible,
    Full,
    /// Left, top, width and height in the window of the page.
    Part([f32; 4]),
}
/// The file in an answer of `Page.captureScreenshot`.
pub fn picture(v: Option<Value>) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(v?["data"].as_str()?).ok()
}

wrap_pdf_print_callback! {
    struct Printed {
        done: std::sync::Arc<dyn Fn(bool) + Send + Sync>,
    }

    impl PdfPrintCallback {
        fn on_pdf_print_finished(&self, _path: Option<&CefString>, ok: std::os::raw::c_int) {
            (self.done)(ok != 0);
        }
    }
}

impl Page {
    /// Runs a script and gives its result.
    pub fn ask(&self, js: &str, done: impl FnOnce(Value) + 'static) {
        self.run_as_click(js, done);
    }
    /// Runs a script that the engine does not take for a click, unlike `run_script`.
    pub fn run_quietly(&self, js: &str) {
        self.devtools("Runtime.evaluate", json!({ "expression": js }), |_| ());
    }
    /// Like `ask`, for what Lys does by itself. After a script that the engine takes for a click, a page can open tabs.
    pub fn ask_quietly(&self, js: &str, done: impl FnOnce(Value) + 'static) {
        let v = json!({ "expression": js, "returnByValue": true });
        self.devtools("Runtime.evaluate", v, |r| done(r.map_or(Value::Null, |r| r["result"]["value"].clone())));
    }
    /// Runs a script as if the user had just clicked in the page, which some features ask for.
    pub fn run_as_click(&self, js: &str, done: impl FnOnce(Value) + 'static) {
        let v = json!({ "expression": js, "userGesture": true, "awaitPromise": true, "returnByValue": true });
        self.devtools("Runtime.evaluate", v, |r| done(r.map_or(Value::Null, |r| r["result"]["value"].clone())));
    }

    // Search in the page
    /// Shows every place of a text and goes to the first one. `Event::Found` follows the count.
    pub fn find(&self, _env: &Chromium, text: &str, id: u64) {
        let words = text.to_string();
        self.start_finding(text);
        self.with_host(move |h| match words.is_empty() {
            true => h.stop_finding(1),
            false => h.find(Some(&CefString::from(words.as_str())), 1, 0, 0),
        });
        post(Event::Found(id));
    }
    pub fn find_step(&self, forward: bool) {
        let words = self.words();
        if !words.is_empty() {
            self.with_host(move |h| h.find(Some(&CefString::from(words.as_str())), forward as _, 0, 1));
        }
    }

    // Captures. A PNG file comes back, or nothing when the engine refuses.
    pub fn shoot(&self, shot: Shot, done: impl FnOnce(Option<Vec<u8>>) + Send + 'static) {
        let behind = self.backdrop();
        // A whole page can be a big picture.
        let done = move |v: Option<Vec<u8>>| {
            std::thread::spawn(move || done(v.and_then(|v| crate::draw::fill_behind(v, behind).ok())));
        };
        if shot == Shot::Visible {
            return self.devtools("Page.captureScreenshot", json!({ "format": "png" }), |v| done(picture(v)));
        }
        let page = self.remote();
        self.devtools("Page.getLayoutMetrics", json!({}), move |m| {
            let Some(m) = m else { return done(None) };
            let n = |v: &Value| v.as_f64().unwrap_or(0.0);
            let (content, view) = (&m["cssContentSize"], &m["cssVisualViewport"]);
            let clip = match shot {
                Shot::Part([x, y, w, h]) => {
                    let (x, y) = (x as f64 + n(&view["pageX"]), y as f64 + n(&view["pageY"]));
                    json!({ "x": x, "y": y, "width": w, "height": h, "scale": 1 })
                }
                _ => {
                    // The engine repeats the top of taller pictures, so a very long page is made smaller.
                    let (w, h) = (n(&content["width"]), n(&content["height"]));
                    let density = n(&m["visualViewport"]["clientWidth"]) / n(&view["clientWidth"]).max(1.0);
                    let scale = (16000.0 / (h * density.max(1.0)).max(1.0)).min(1.0);
                    json!({ "x": 0, "y": 0, "width": w, "height": h, "scale": scale })
                }
            };
            let v = json!({ "format": "png", "clip": clip, "captureBeyondViewport": shot == Shot::Full });
            page.devtools("Page.captureScreenshot", v, |v| done(picture(v)));
        });
    }

    // Paper and files
    pub fn open_devtools(&self) {
        self.with_host(|h| h.show_dev_tools(None, None, None, None));
    }
    pub fn reload_fresh(&self) {
        self.devtools("Page.reload", json!({ "ignoreCache": true }), |_| ());
    }
    pub fn print(&self) {
        self.with_host(|h| h.print());
    }
    pub fn save_pdf(&self, path: &str, done: impl FnOnce(bool) + 'static) {
        let (path, done) = (path.to_string(), self.later(move |v| done(v.is_some())));
        self.with_host(move |h| {
            let settings = PdfPrintSettings { print_background: 1, ..Default::default() };
            let mut printed = Printed::new(done);
            h.print_to_pdf(Some(&CefString::from(path.as_str())), Some(&settings), Some(&mut printed));
        });
    }
    pub fn save_as(&self) {
        const SAVE_PAGE: i32 = 35004;
        SAVING.set(Some(Instant::now()));
        self.with_host(|h| h.execute_chrome_command(SAVE_PAGE, WindowOpenDisposition::CURRENT_TAB));
    }
    /// Writes in place of what is selected, as the keyboard would.
    pub fn write_over(&self, text: &str) {
        self.devtools("Input.insertText", json!({ "text": text }), |_| ());
    }
    /// Corner of the page in the window that holds it, in pixels.
    pub fn corner(&self) -> (Handle, i32, i32) {
        let (x, y) = x11::corner_of(self.host());
        (x11::parent(self.host()), x, y)
    }
}

/// Scripts in `pages/` start with a comment, which must not end up in a call.
pub fn script(source: &str) -> String {
    crate::engine::dress_script(source[source.find("\n(").map_or(0, |i| i + 1)..].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_lose_their_keys() {
        let labels = ["Cop&y", "\u{30b3}\u{30d4}\u{30fc}(&C)", "Save && close", "Print"].map(plain_label);
        assert_eq!(labels, ["Copy", "\u{30b3}\u{30d4}\u{30fc}", "Save & close", "Print"]);
    }
    #[test]
    fn the_menu_knows_what_it_opens() {
        let mut m = PageMenu {
            lines: vec![],
            link: "https://a.fr/".into(),
            link_text: String::new(),
            source: "https://img.example/a.png".into(),
            selection: " b.example/x ".into(),
            is_editable: false,
            is_video: false,
            is_misspelled: false,
            at: (0, 0),
            callback: None,
        };
        assert_eq!([50100, 50123, 50190].map(|c| m.opens(c)), [&m.link, &m.source, "https://b.example/x"]);
        m.selection = "http://b.example/".into();
        assert_eq!(m.opens(50190), "http://b.example/");
    }
}
