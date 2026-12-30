//! What Lys does with the page on screen: its menu, the search in its text, captures, printing and copies.
use crate::{
    app::{Event, post},
    engine::{Page, SAVING, read_bool, read_string},
};
use serde_json::Value;
use std::time::Instant;
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::Foundation::{POINT, RECT},
    core::{HSTRING, Interface, Result},
};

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
    args: ICoreWebView2ContextMenuRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}
impl PageMenu {
    pub fn read(args: &ICoreWebView2ContextMenuRequestedEventArgs) -> Result<Self> {
        unsafe {
            let target = args.ContextMenuTarget()?;
            let mut at = POINT::default();
            args.Location(&mut at)?;
            let text = |has: bool, f: &dyn Fn(*mut windows::core::PWSTR) -> Result<()>| {
                if has { read_string(f) } else { String::new() }
            };
            let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
            target.Kind(&mut kind)?;
            let lines = read_lines(&args.MenuItems()?)?;
            let menu = PageMenu {
                is_misspelled: lines.iter().any(|x| x.name == "spellcheck"),
                lines,
                link: text(read_bool(|p| target.HasLinkUri(p)), &|p| target.LinkUri(p)),
                link_text: text(read_bool(|p| target.HasLinkText(p)), &|p| target.LinkText(p)),
                source: text(read_bool(|p| target.HasSourceUri(p)), &|p| target.SourceUri(p)),
                selection: text(read_bool(|p| target.HasSelection(p)), &|p| target.SelectionText(p)),
                is_editable: read_bool(|p| target.IsEditable(p)),
                is_video: kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_VIDEO,
                at: (at.x, at.y),
                deferral: args.GetDeferral()?,
                args: args.clone(),
            };
            args.SetHandled(true)?;
            Ok(menu)
        }
    }
    /// Lets the engine run one of its own commands.
    pub fn choose(self, command: i32) {
        if self.lines.iter().any(|x| x.command == command && x.name.starts_with("save")) {
            SAVING.set(Some(Instant::now()));
        }
        unsafe {
            let _ = self.args.SetSelectedCommandId(command);
        }
    }
}
impl Drop for PageMenu {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}
fn read_lines(items: &ICoreWebView2ContextMenuItemCollection) -> Result<Vec<MenuLine>> {
    let (mut v, mut n) = (vec![], 0);
    unsafe {
        items.Count(&mut n)?;
        for i in 0..n {
            let x = items.GetValueAtIndex(i)?;
            let (mut kind, mut command) = (COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default(), 0);
            x.Kind(&mut kind)?;
            let separator = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR;
            // What cannot be used would only make the menu longer.
            if !separator && !read_bool(|p| x.IsEnabled(p)) {
                continue;
            }
            x.CommandId(&mut command)?;
            let has_lines = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU;
            let inside = if has_lines { read_lines(&x.Children()?)? } else { vec![] };
            if has_lines && inside.iter().all(|x| x.separator) {
                continue;
            }
            v.push(MenuLine {
                name: read_string(|p| x.Name(p)),
                label: plain_label(&read_string(|p| x.Label(p))),
                keys: read_string(|p| x.ShortcutKeyDescription(p)),
                command,
                checked: read_bool(|p| x.IsChecked(p)),
                separator,
                inside,
            });
        }
    }
    Ok(v)
}
/// Without the mark of the key that opens an entry: `Cop&y` is `Copy`, and `コピー(&C)` is `コピー`.
fn plain_label(s: &str) -> String {
    let mut s = s.to_string();
    if let Some(i) = s.find("(&") {
        if let Some(end) = s[i..].find(')') {
            s.replace_range(i..=i + end, "");
        }
    }
    s.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&").trim().into()
}

/// Why a page did not open, as written in the names of its texts.
pub fn failure(g: &ICoreWebView2NavigationCompletedEventArgs) -> Option<&'static str> {
    let (mut error, mut status) = (COREWEBVIEW2_WEB_ERROR_STATUS::default(), 0);
    unsafe {
        let _ = g.WebErrorStatus(&mut error);
        if let Ok(g) = g.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
            let _ = g.HttpStatusCode(&mut status);
        }
    }
    if status != 0 {
        return None;
    }
    Some(match error {
        // The engine tries again by itself behind its page, and gives up on it at once.
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED => {
            return None;
        }
        COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => "offline",
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => "unknown",
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => "slow",
        COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
        | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET => "refused",
        COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN => "maybe",
        // The page of the engine explains the others better, such as a refused certificate.
        _ => "",
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shot {
    Visible,
    Full,
    /// Left, top, width and height in the window of the page.
    Part([f32; 4]),
}

impl Page {
    /// Runs a script and gives its result, as JSON.
    pub fn ask(&self, js: &str, done: impl FnOnce(Value) + 'static) {
        let ready = ExecuteScriptCompletedHandler::create(Box::new(move |_, s| {
            done(serde_json::from_str(&s).unwrap_or_default());
            Ok(())
        }));
        unsafe {
            let _ = self.web.ExecuteScript(&HSTRING::from(js), &ready);
        }
    }
    fn devtools(&self, method: &str, parameters: &Value, done: impl FnOnce(Option<Value>) + 'static) {
        let ready = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, s| {
            done(r.ok().and_then(|_| serde_json::from_str(&s).ok()));
            Ok(())
        }));
        let (method, parameters) = (HSTRING::from(method), HSTRING::from(parameters.to_string()));
        unsafe {
            let _ = self.web.CallDevToolsProtocolMethod(&method, &parameters, &ready);
        }
    }
    /// Runs a script that the engine does not take for a click, unlike `run_script`.
    pub fn run_quietly(&self, js: &str) {
        self.devtools("Runtime.evaluate", &serde_json::json!({ "expression": js }), |_| ());
    }
    /// Like `ask`, for what Lys does by itself. After a script that the engine takes for a click, a page can open tabs.
    pub fn ask_quietly(&self, js: &str, done: impl FnOnce(Value) + 'static) {
        let v = serde_json::json!({ "expression": js, "returnByValue": true });
        self.devtools("Runtime.evaluate", &v, |r| done(r.map_or(Value::Null, |r| r["result"]["value"].clone())));
    }
    /// Runs a script as if the user had just clicked in the page, which some features ask for.
    pub fn run_as_click(&self, js: &str, done: impl FnOnce(Value) + 'static) {
        let v = serde_json::json!({
            "expression": js, "userGesture": true, "awaitPromise": true, "returnByValue": true,
        });
        self.devtools("Runtime.evaluate", &v, |r| done(r.map_or(Value::Null, |r| r["result"]["value"].clone())));
    }

    // Search in the page
    /// Shows every place of a text and goes to the first one. `Event::Found` follows the count.
    pub fn find(&self, env: &ICoreWebView2Environment, text: &str, id: u64) -> Result<()> {
        unsafe {
            let find = self.web.cast::<ICoreWebView2_28>()?.Find()?;
            if text.is_empty() {
                return find.Stop();
            }
            let options = env.cast::<ICoreWebView2Environment15>()?.CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::from(text))?;
            options.SetShouldHighlightAllMatches(true)?;
            options.SetSuppressDefaultFindDialog(true)?;
            let ready = FindStartCompletedHandler::create(Box::new(move |_| {
                post(Event::Found(id));
                Ok(())
            }));
            find.Start(&options, &ready)
        }
    }
    pub fn find_step(&self, forward: bool) {
        let Ok(find) = self.web.cast::<ICoreWebView2_28>().and_then(|w| unsafe { w.Find() }) else { return };
        unsafe {
            let _ = if forward { find.FindNext() } else { find.FindPrevious() };
        }
    }
    /// Place of the current match, from one, and their number.
    pub fn found(&self) -> (i32, i32) {
        let (mut at, mut n) = (0, 0);
        if let Ok(find) = self.web.cast::<ICoreWebView2_28>().and_then(|w| unsafe { w.Find() }) {
            unsafe {
                let _ = find.ActiveMatchIndex(&mut at);
                let _ = find.MatchCount(&mut n);
            }
        }
        (at.min(n), n)
    }
    pub(crate) fn follow_tools(&self, id: u64) -> Result<()> {
        let mut j = 0i64;
        unsafe {
            if let Ok(find) = self.web.cast::<ICoreWebView2_28>().and_then(|w| w.Find()) {
                let changed = move || post(Event::Found(id));
                find.add_MatchCountChanged(
                    &FindMatchCountChangedEventHandler::create(Box::new(move |_, _| {
                        changed();
                        Ok(())
                    })),
                    &mut j,
                )?;
                find.add_ActiveMatchIndexChanged(
                    &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |_, _| {
                        changed();
                        Ok(())
                    })),
                    &mut j,
                )?;
            }
            self.ctl.add_ZoomFactorChanged(
                &ZoomFactorChangedEventHandler::create(Box::new(move |c, _| {
                    let mut v = 1.0;
                    if let Some(c) = c {
                        c.ZoomFactor(&mut v)?;
                    }
                    post(Event::ZoomChanged(id, v));
                    Ok(())
                })),
                &mut j,
            )
        }
    }

    // Captures. A PNG file comes back, or nothing when the engine refuses.
    pub fn shoot(&self, shot: Shot, done: impl FnOnce(Option<Vec<u8>>) + 'static) {
        let decode = |v: Option<Value>| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.decode(v?["data"].as_str()?).ok()
        };
        if shot == Shot::Visible {
            let v = serde_json::json!({ "format": "png" });
            return self.devtools("Page.captureScreenshot", &v, move |v| done(decode(v)));
        }
        let web = self.web.clone();
        self.devtools("Page.getLayoutMetrics", &serde_json::json!({}), move |m| {
            let Some(m) = m else { return done(None) };
            let n = |v: &Value| v.as_f64().unwrap_or(0.0);
            let (page, view) = (&m["cssContentSize"], &m["cssVisualViewport"]);
            let clip = match shot {
                Shot::Part([x, y, w, h]) => {
                    let (x, y) = (x as f64 + n(&view["pageX"]), y as f64 + n(&view["pageY"]));
                    serde_json::json!({ "x": x, "y": y, "width": w, "height": h, "scale": 1 })
                }
                _ => {
                    // The engine repeats the top of taller pictures, so a very long page is made smaller.
                    let (w, h) = (n(&page["width"]), n(&page["height"]));
                    let density = n(&m["visualViewport"]["clientWidth"]) / n(&view["clientWidth"]).max(1.0);
                    let scale = (16000.0 / (h * density.max(1.0)).max(1.0)).min(1.0);
                    serde_json::json!({ "x": 0, "y": 0, "width": w, "height": h, "scale": scale })
                }
            };
            let full = shot == Shot::Full;
            let v = serde_json::json!({ "format": "png", "clip": clip, "captureBeyondViewport": full }).to_string();
            let ready = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, s| {
                done(decode(r.ok().and_then(|_| serde_json::from_str(&s).ok())));
                Ok(())
            }));
            unsafe {
                let method = HSTRING::from("Page.captureScreenshot");
                let _ = web.CallDevToolsProtocolMethod(&method, &HSTRING::from(v), &ready);
            }
        });
    }

    // Paper and files
    pub fn open_devtools(&self) {
        unsafe {
            let _ = self.web.OpenDevToolsWindow();
        }
    }
    pub fn reload_fresh(&self) {
        self.devtools("Page.reload", &serde_json::json!({ "ignoreCache": true }), |_| ());
    }
    pub fn print(&self) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_16>() {
            unsafe {
                let _ = w.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER);
            }
        }
    }
    pub fn save_pdf(&self, path: &str, done: impl FnOnce(bool) + 'static) {
        let Ok(w) = self.web.cast::<ICoreWebView2_7>() else { return done(false) };
        let ready = PrintToPdfCompletedHandler::create(Box::new(move |r, ok| {
            done(r.is_ok() && ok);
            Ok(())
        }));
        unsafe {
            let _ = w.PrintToPdf(&HSTRING::from(path), None, &ready);
        }
    }
    pub fn save_as(&self) {
        SAVING.set(Some(Instant::now()));
        if let Ok(w) = self.web.cast::<ICoreWebView2_25>() {
            unsafe {
                let _ = w.ShowSaveAsUI(&ShowSaveAsUICompletedHandler::create(Box::new(|_, _| Ok(()))));
            }
        }
    }
    /// Writes in place of what is selected, as the keyboard would.
    pub fn write_over(&self, text: &str) {
        self.devtools("Input.insertText", &serde_json::json!({ "text": text }), |_| ());
    }
    /// Adds a script to the next pages, and gives the number to take it back with.
    pub fn add_script(&self, js: &str, done: impl FnOnce(String) + 'static) {
        let ready = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, id| {
            done(id);
            Ok(())
        }));
        unsafe {
            let _ = self.web.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &ready);
        }
    }
    pub fn remove_script(&self, script: &str) {
        unsafe {
            let _ = self.web.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(script));
        }
    }
    /// Corner of the page in the window that holds it, in pixels.
    pub fn corner(&self) -> (windows::Win32::Foundation::HWND, i32, i32) {
        let (mut b, mut parent) = (RECT::default(), Default::default());
        unsafe {
            let _ = self.ctl.Bounds(&mut b);
            let _ = self.ctl.ParentWindow(&mut parent);
        }
        (parent, b.left, b.top)
    }
}

/// Scripts in `pages/` start with a comment, which must not end up in a call.
pub fn script(source: &str) -> &str {
    source[source.find("\n(").map_or(0, |i| i + 1)..].trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_lose_their_keys() {
        let labels = ["Cop&y", "\u{30b3}\u{30d4}\u{30fc}(&C)", "Save && close", "Print"].map(plain_label);
        assert_eq!(labels, ["Copy", "\u{30b3}\u{30d4}\u{30fc}", "Save & close", "Print"]);
    }
}
