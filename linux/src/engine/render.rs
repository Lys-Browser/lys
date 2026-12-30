//! What runs in the processes of the pages: the part of WebView2 that the scripts of Lys use, `chrome.webview`.
use super::*;
use std::os::raw::c_int;

/// Name of the messages between Lys and the pages.
pub const MESSAGE: &str = "lys";
/// Where a new page finds what it runs before anything else.
pub const SCRIPT: &str = "script";

/// Gives back the function that hands a message over to the listeners.
const BRIDGE: &str = r#"(post=>{
const heard=new Set,chrome=window.chrome||(window.chrome={});
const webview={postMessage:m=>post(typeof m==='string'?'s'+m:'j'+JSON.stringify(m)),
addEventListener:(name,f)=>{if(name==='message')heard.add(f)},removeEventListener:(_,f)=>heard.delete(f)};
Object.defineProperty(chrome,'webview',{value:Object.freeze(webview),configurable:true});
return(data,json)=>{const e={data:json?JSON.parse(data):data,source:webview};for(const f of [...heard])try{typeof f==='function'?f(e):f.handleEvent(e)}catch(x){setTimeout(()=>{throw x})}}
})"#;

struct Listener {
    frame: String,
    context: V8Context,
    hear: V8Value,
}
thread_local! {
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(vec![]) };
    /// By the number of the browser, with how many have it: a page that changes site gets a new browser before the old
    /// one goes, and both have the same number.
    static SCRIPTS: RefCell<HashMap<i32, (String, u32)>> = RefCell::default();
}
fn keep_script(browser: i32, script: String) {
    SCRIPTS.with_borrow_mut(|v| {
        let known = v.entry(browser).or_default();
        *known = (script, known.1 + 1);
    });
}
fn leave_script(browser: i32) {
    SCRIPTS.with_borrow_mut(|v| {
        let Some(known) = v.get_mut(&browser) else { return };
        known.1 -= 1;
        if known.1 == 0 {
            v.remove(&browser);
        }
    });
}
fn script_of(browser: i32) -> Option<String> {
    SCRIPTS.with_borrow(|v| v.get(&browser).map(|s| s.0.clone()))
}

/// What tells this process apart from the others, in the name of its main thread. The sandbox hides its real
/// number from it.
pub(super) fn number() -> u32 {
    static NUMBER: OnceLock<u32> = OnceLock::new();
    *NUMBER.get_or_init(|| {
        let n = getrandom::u32().unwrap_or(1);
        if let Ok(name) = std::ffi::CString::new(format!("{RENDERER}{n:08x}")) {
            let _ = rustix::thread::set_name(&name);
        }
        n
    })
}
fn tell(f: &Frame, s: &str) {
    let Some(mut m) = process_message_create(Some(&text(MESSAGE))) else { return };
    if let Some(list) = m.argument_list() {
        list.set_string(0, Some(&text(s)));
    }
    f.send_process_message(ProcessId::BROWSER, Some(&mut m));
}

wrap_v8_handler! {
    struct Post;

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> c_int {
            let first = arguments.and_then(|a| a.first()?.as_ref()).filter(|v| v.is_string() != 0);
            let frame = v8_context_get_current_context().and_then(|c| c.frame());
            if let (Some(v), Some(f)) = (first, frame) {
                tell(&f, &taken(v.string_value()));
            }
            1
        }
    }
}
fn eval(c: &V8Context, code: &str) -> Option<V8Value> {
    let (mut value, mut error) = (None, None);
    c.eval(Some(&text(code)), None, 0, Some(&mut value), Some(&mut error));
    value
}

wrap_render_process_handler! {
    pub(super) struct Renderer;

    impl RenderProcessHandler {
        fn on_browser_created(&self, browser: Option<&mut Browser>, extra_info: Option<&mut DictionaryValue>) {
            if let (Some(b), Some(e)) = (browser, extra_info) {
                keep_script(b.identifier(), taken(e.string(Some(&text(SCRIPT)))));
            }
        }
        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let Some(b) = browser {
                leave_script(b.identifier());
            }
        }
        fn on_context_created(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            let (Some(b), Some(f), Some(c)) = (browser, frame, context) else { return };
            // The tools for developers have no script, and need nothing.
            let Some(script) = script_of(b.identifier()) else { return };
            let post = v8_value_create_function(Some(&text("post")), Some(&mut Post::new()));
            let hear = eval(c, BRIDGE).and_then(|make| make.execute_function(None, Some(&[post])));
            if let Some(hear) = hear.filter(|h| h.is_function() != 0) {
                let l = Listener { frame: taken(f.identifier()), context: c.clone(), hear };
                LISTENERS.with_borrow_mut(|v| {
                    v.retain(|x| x.frame != l.frame);
                    v.push(l);
                });
            }
            // For the task manager.
            tell(f, &format!("p{}", number()));
            if !script.is_empty() {
                eval(c, &script);
            }
        }
        fn on_context_released(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            if let Some(c) = context {
                LISTENERS.with_borrow_mut(|v| v.retain(|l| l.context.is_same(Some(&mut c.clone())) == 0));
            }
        }
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> c_int {
            let (Some(f), Some(v)) = (frame, message.and_then(|m| m.argument_list())) else { return 0 };
            let name = taken(f.identifier());
            let found = LISTENERS.with_borrow(|l| {
                l.iter().find(|l| l.frame == name).map(|l| (l.context.clone(), l.hear.clone()))
            });
            if let Some((mut c, hear)) = found {
                let data = v8_value_create_string(Some(&CefString::from(&v.string(1))));
                hear.execute_function_with_context(Some(&mut c), None, Some(&[data, v8_value_create_bool(v.bool(0))]));
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_keeps_its_script_when_it_changes_browser() {
        keep_script(1, "old".into());
        keep_script(1, "new".into());
        // The old one goes last.
        leave_script(1);
        assert_eq!(script_of(1).as_deref(), Some("new"));
        leave_script(1);
        assert_eq!(script_of(1), None);
        leave_script(1);
    }
}
