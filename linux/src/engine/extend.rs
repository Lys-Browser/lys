//! Extensions, and what Chromium keeps. CEF has no functions for these, so Lys uses the pages of Chromium that do,
//! in a page that nobody sees.
use super::*;
use crate::extensions;
use std::fs;

const EXTENSIONS: &str = "chrome://extensions/";
const CLEAR: &str = "chrome://settings/clearBrowserData";

/// Runs a script in a page of Chromium. `folders` are what the page gets when it asks for them.
fn drive(tab: &Arc<Tab>, url: &str, js: String, folders: Vec<String>, done: impl FnOnce(Option<Value>) + 'static) {
    drive_in(tab.host, &tab.profile, url, js, folders, done);
}
fn drive_in(
    over: Handle,
    profile: &Profile,
    url: &str,
    js: String,
    folders: Vec<String>,
    done: impl FnOnce(Option<Value>) + 'static,
) {
    let folders = Arc::new(Mutex::new(folders));
    let Ok(tool) = Tab::new(0, x11::top(over), profile, Kind::Tool(folders)) else { return done(None) };
    let page = tool.clone();
    let ticket = Ticket::new(move |v| {
        page.close();
        done(v);
    });
    tool.lock().after_load.push(Box::new(move |b| evaluate(b, &js, move |v| ticket.give(v))));
    tool.load(url, (800, 600));
}

/// Loads, changes and lists extensions. The page has the same functions as the one of Chrome.
const MANAGE: &str = r"(async o=>{
const d=chrome.developerPrivate,m=chrome.management;
const call=(on,name,...a)=>new Promise((ok,no)=>on[name](...a,r=>{const e=chrome.runtime?.lastError;e?no(new Error(e.message)):ok(r)}));
await call(d,'updateProfileConfiguration',{inDeveloperMode:true});
const list=()=>call(d,'getExtensionsInfo',{includeDisabled:true,includeTerminated:true});
const isOn=x=>x.state==='ENABLED',turn=(id,on)=>call(m,'setEnabled',id,on);
let failed=false;
const known=new Map((await list()).map(x=>[x.id,x]));
for(const id of o.gone||[])if(known.has(id)&&isOn(known.get(id)))await turn(id,false).catch(()=>0);
for(const x of o.wanted||[]){
  const now=known.get(x.id);
  if(now){if(isOn(now)!==x.enabled)await turn(x.id,x.enabled).catch(()=>0)}
}
for(const x of o.load||[]){
  if(x.id&&known.has(x.id)&&!x.again){await turn(x.id,true).catch(()=>0);continue}
  if(x.id&&known.has(x.id)){await call(d,'reload',x.id,{failQuietly:true}).catch(()=>{failed=true});continue}
  const r=await call(d,'loadUnpacked',{failQuietly:true,populateError:true}).catch(e=>({error:e}));
  if(r&&r.error)failed=true;
}
return {failed,list:(await list()).map(x=>({id:x.id,name:x.name,enabled:isOn(x)}))};
})";

fn manage(tab: &Arc<Tab>, o: Value, folders: Vec<String>, done: impl FnOnce(Option<Value>) + 'static) {
    drive(tab, EXTENSIONS, format!("({MANAGE})({o})"), folders, done);
}
fn read(id: u64, answer: Option<&Value>) {
    let list = answer.and_then(|a| a["list"].as_array().cloned()).unwrap_or_default();
    let line = |x: &Value| {
        let of = |k: &str| x[k].as_str().unwrap_or_default().to_string();
        Extension { id: of("id"), name: of("name"), enabled: x["enabled"] == true, pinned: false }
    };
    // The engine lists its own parts too, which have no folder in Lys.
    let v = list.iter().map(line).filter(|e| extensions::is_installed(&e.id)).collect();
    post(Event::ExtensionsRead(id, v));
}
pub(super) fn list(tab: &Arc<Tab>, id: u64) {
    manage(tab, json!({}), vec![], move |v| read(id, v.as_ref()));
}
pub(super) fn renew(tab: &Arc<Tab>, panel: u64, extension: &str) {
    let folder = extensions::folder(extension).to_string_lossy().into();
    let o = json!({ "load": [{ "id": extension, "again": true }] });
    manage(tab, o, vec![folder], move |_| post(Event::PanelMessage(panel, "renewed".into())));
}
pub(super) fn add(tab: &Arc<Tab>, id: u64, folder: &Path) {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let o = json!({ "load": [{ "id": name, "again": true }] });
    manage(tab, o, vec![folder.to_string_lossy().into()], move |v| {
        if v.as_ref().is_none_or(|v| v["failed"] == true) {
            post(Event::ExtensionFailed(id));
        }
        read(id, v.as_ref());
    });
}
pub(super) fn change(tab: &Arc<Tab>, id: u64, extension: String, enable: Option<bool>) {
    let o = match enable {
        Some(on) => json!({ "wanted": [{ "id": extension, "enabled": on }] }),
        // Chromium asks the user again before it removes one. Without its folder, it forgets it at the next start.
        None => json!({ "gone": [extension] }),
    };
    manage(tab, o, vec![], move |v| {
        if enable.is_none() {
            extensions::delete(&extension);
        }
        read(id, v.as_ref());
    });
}
thread_local!(static FOLLOWED: RefCell<HashMap<Profile, String>> = RefCell::default());
/// Does nothing while a profile already has what is wanted.
pub(super) fn follow(tab: &Arc<Tab>, wanted: &[Extension], gone: &[String]) {
    let lines: Vec<_> = wanted.iter().map(|x| json!({ "id": x.id, "enabled": x.enabled })).collect();
    let (o, p) = (json!({ "wanted": lines, "gone": gone }), tab.profile.clone());
    let key = o.to_string();
    let same = FOLLOWED.with_borrow(|v| v.get(&p).map_or(wanted.is_empty() && gone.is_empty(), |k| *k == key));
    if same {
        return;
    }
    FOLLOWED.with_borrow_mut(|v| v.insert(p, key));
    let (tab, wanted) = (tab.clone(), wanted.to_vec());
    let next = tab.clone();
    manage(&tab, o, vec![], move |v| {
        let v = v.unwrap_or_default();
        let has = |id: &str| v["list"].as_array().into_iter().flatten().any(|x| x["id"] == id);
        let left: Vec<_> = wanted.iter().filter(|x| x.enabled && !has(&x.id)).collect();
        if left.is_empty() {
            return;
        }
        let folders = left.iter().map(|x| extensions::folder(&x.id).to_string_lossy().into()).collect();
        let load: Vec<_> = left.iter().map(|x| json!({ "id": x.id })).collect();
        manage(&next, json!({ "load": load }), folders, |_| ());
    });
}

/// Chromium shows downloads in windows of its own over the page. Only an extension can ask it not to, so Lys has a
/// small one, which starts with the first download.
const QUIET: [(&str, &str); 2] = [
    (
        "manifest.json",
        r#"{"manifest_version":3,"name":"Lys","version":"1.0","permissions":["downloads","downloads.ui"],
"background":{"service_worker":"quiet.js"}}"#,
    ),
    ("quiet.js", "chrome.downloads.setUiOptions({enabled:false});chrome.runtime.onStartup.addListener(()=>{});"),
];
/// What waits in a profile, or nothing once it is ready.
type Waiting = Option<Vec<Box<dyn FnOnce()>>>;
thread_local!(static READY: RefCell<HashMap<Profile, Waiting>> = RefCell::default());
/// Calls `then` once Chromium says nothing about downloads.
pub(super) fn quiet(tab: &Arc<Tab>, then: impl FnOnce() + 'static) {
    // Private windows follow the main profile.
    let profile = if tab.profile == Profile::Private { Profile::Shared } else { tab.profile.clone() };
    match READY.with_borrow(|v| v.get(&profile).map(|w| w.is_none())) {
        Some(true) => return then(),
        Some(false) => {
            return READY
                .with_borrow_mut(|v| v.get_mut(&profile).and_then(Option::as_mut).unwrap().push(Box::new(then)));
        }
        None => READY.with_borrow_mut(|v| v.insert(profile.clone(), Some(vec![Box::new(then)]))),
    };
    let folder = store::profile_dir().join("engine/lys-quiet");
    let _ = fs::create_dir_all(&folder);
    QUIET.iter().for_each(|(name, text)| drop(fs::write(folder.join(name), text)));
    // The extension needs a moment to speak to Chromium.
    let js = format!("({MANAGE})({}).then(()=>new Promise(ok=>setTimeout(()=>ok(true),250)))", json!({ "load": [{}] }));
    let host = tab.host;
    mail(Mail::Task(Box::new(move || {
        let of = profile.clone();
        drive_in(host, &of, EXTENSIONS, js, vec![folder.to_string_lossy().into()], move |_| {
            on_chromium(move || {
                let waiting = READY.with_borrow_mut(|v| v.insert(profile, None));
                waiting.flatten().unwrap_or_default().into_iter().for_each(|then| then());
            });
        });
    })));
}

/// The settings page of Chromium knows these ranges, in seconds.
const RANGES: [(u64, u32); 5] = [(15 * 60, 6), (3600, 0), (86_400, 1), (7 * 86_400, 2), (28 * 86_400, 3)];
const EVERYTHING: u32 = 4;
fn range(since: u64, now: u64) -> u32 {
    let age = now.saturating_sub(since);
    // A minute may go by between the choice and this.
    RANGES.iter().find(|r| since != 0 && age <= r.0 + 60).map_or(EVERYTHING, |r| r.1)
}
pub(super) fn clear(tab: &Arc<Tab>, id: u64, since: u64, history: bool, cookies: bool, cache: bool) {
    let kinds = [
        (history, "browser.clear_data.browsing_history"),
        (cookies, "browser.clear_data.cookies"),
        (cache, "browser.clear_data.cache"),
    ];
    let kinds: Vec<_> = kinds.iter().filter(|k| k.0).map(|k| k.1).collect();
    if kinds.is_empty() {
        return post(Event::DataCleared(id));
    }
    let js = format!(
        "(async(kinds,range)=>{{const {{sendWithPromise}}=await import('chrome://resources/js/cr.js');\
         await sendWithPromise('clearBrowsingData',kinds,range);return true}})({},{})",
        json!(kinds),
        range(since, store::now())
    );
    drive(tab, CLEAR, js, vec![], move |v| {
        if v.is_some() {
            post(Event::DataCleared(id));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_ranges_of_chromium() {
        let now = 1_000_000_000;
        assert_eq!([3600, 86_400, 604_800].map(|age| range(now - age, now)), [0, 1, 2]);
        assert_eq!((range(0, now), range(now - 900 * 86_400, now)), (EVERYTHING, EVERYTHING));
    }
}
