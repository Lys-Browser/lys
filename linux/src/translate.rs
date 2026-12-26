//! Translation of pages on this computer, with the engine and the languages that Mozilla makes for Firefox.
//! They are downloaded when a page needs them for the first time.
use crate::{
    app::{Event, post_for},
    crypto,
    engine::{Chromium, Worker},
    http, store,
    x11::Handle,
};
use ruzstd::decoding::StreamingDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const LISTS: &str = "https://firefox.settings.services.mozilla.com/v1/buckets/main/collections/";
const FILES: &str = "https://firefox-settings-attachments.cdn.mozilla.net/";
/// The only engine that works with `pages/bergamot.js`.
const ENGINE: &str = "f38ef807636a7c994afedaab7ff8ffe0d590d21897f05139f747b80fd7bbe926";
/// Time without any text after which the engine gives its memory back.
const IDLE: Duration = Duration::from_secs(90);
/// No real file comes close. Nothing larger is read.
const MAX_SIZE: usize = 200 << 20;

#[derive(Deserialize, Clone, Debug)]
struct Attachment {
    location: String,
    size: u64,
}
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    file_type: String,
    #[serde(default)]
    source_language: String,
    #[serde(default)]
    target_language: String,
    #[serde(default, rename = "filter_expression")]
    filter: String,
    decompressed_hash: String,
    attachment: Attachment,
}
/// What the engine has to know about the files of a folder.
#[derive(Serialize, Deserialize)]
struct Pair {
    files: Vec<String>,
    precision: String,
    size: u64,
}
/// Files of one folder that are not on the computer yet.
pub struct Missing {
    folder: String,
    records: Vec<Record>,
}
/// How a download goes.
pub enum Step {
    /// Bytes to receive, and the files themselves.
    Needs(u64, Vec<Missing>),
    /// Between 0 and 1.
    Received(f32),
    Ready,
    /// Name of the text that says why.
    Failed(&'static str),
}

pub fn root() -> PathBuf {
    store::profile_dir().join("translate")
}
/// Name that Mozilla gives to a language.
pub fn code(tag: &str) -> String {
    let tag = tag.trim().to_lowercase().replace('_', "-");
    match tag.split('-').next().unwrap_or_default() {
        "zh" if ["tw", "hk", "mo", "hant"].iter().any(|x| tag.split('-').any(|p| p == *x)) => "zh-Hant".into(),
        "zh" => "zh-Hans".into(),
        "no" => "nb".into(),
        "iw" => "he".into(),
        "in" => "id".into(),
        "fil" => "tl".into(),
        x => x.into(),
    }
}
/// Folders to go from one language to another. English is in the middle of the others.
pub fn path(from: &str, to: &str) -> Vec<(String, String)> {
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    if from == "en" || to == "en" { vec![pair(from, to)] } else { vec![pair(from, "en"), pair("en", to)] }
}
fn is_code(s: &str) -> bool {
    (2..=7).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
}
fn read_pair(folder: &str) -> Option<Pair> {
    serde_json::from_slice(&fs::read(root().join(folder).join("pair.json")).ok()?).ok()
}
pub fn is_ready(from: &str, to: &str) -> bool {
    root().join(ENGINE).exists() && path(from, to).iter().all(|(a, b)| read_pair(&format!("{a}_{b}")).is_some())
}
/// Languages on the computer: both codes and the size of their files.
pub fn installed() -> Vec<(String, String, u64)> {
    let Ok(v) = fs::read_dir(root()) else { return vec![] };
    let mut v: Vec<_> = v
        .flatten()
        .filter_map(|d| {
            let name = d.file_name().into_string().ok()?;
            let (a, b) = name.split_once('_').filter(|(a, b)| is_code(a) && is_code(b))?;
            Some((a.to_string(), b.to_string(), read_pair(&name)?.size))
        })
        .collect();
    v.sort();
    v
}
pub fn remove(from: &str, to: &str) {
    if is_code(from) && is_code(to) {
        let _ = fs::remove_dir_all(root().join(format!("{from}_{to}")));
    }
}

// Download
/// A test version is only better than nothing.
fn rank(version: &str) -> (bool, Vec<u32>) {
    let is_final = !version.contains(|c: char| c.is_ascii_alphabetic());
    let numbers = version.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok());
    (is_final, numbers.collect())
}
/// Files of the best version of a pair.
fn choose(all: &[Record], from: &str, to: &str) -> Option<Vec<Record>> {
    let usable = |r: &&Record| {
        r.source_language == from
            && r.target_language == to
            && !r.filter.contains("== 'Android'")
            && !r.filter.contains("channel")
    };
    let v: Vec<&Record> = all.iter().filter(usable).collect();
    let mut versions: Vec<&str> = v.iter().map(|r| r.version.as_str()).collect();
    versions.sort_by_key(|x| std::cmp::Reverse(rank(x)));
    versions.dedup();
    versions.into_iter().find_map(|version| {
        let find = |kind: &str| v.iter().find(|r| r.version == version && r.file_type == kind).map(|r| (*r).clone());
        let mut files = vec![find("model")?, find("lex")?];
        match find("vocab") {
            Some(x) => files.push(x),
            None => files.extend([find("srcvocab")?, find("trgvocab")?]),
        }
        Some(files)
    })
}
fn list(name: &str) -> Option<Vec<Record>> {
    #[derive(Deserialize)]
    struct List {
        data: Vec<Value>,
    }
    let text = crate::feeds::download(&format!("{LISTS}{name}/records"))?;
    let v: List = serde_json::from_str(&text).ok()?;
    Some(v.data.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect())
}
/// Asks Mozilla which files are missing. Slow, like `fetch`: both run on their own thread.
pub fn missing(from: &str, to: &str) -> Step {
    let mut v = vec![];
    if !root().join(ENGINE).exists() {
        let Some(all) = list("translations-wasm-v2") else { return Step::Failed("translate_offline") };
        let Some(engine) = all.into_iter().find(|r| r.decompressed_hash == ENGINE) else {
            return Step::Failed("translate_old");
        };
        v.push(Missing { folder: String::new(), records: vec![engine] });
    }
    let pairs: Vec<_> = path(from, to).into_iter().filter(|(a, b)| read_pair(&format!("{a}_{b}")).is_none()).collect();
    if !pairs.is_empty() {
        let Some(all) = list("translations-models-v2") else { return Step::Failed("translate_offline") };
        for (a, b) in pairs {
            let Some(records) = choose(&all, &a, &b).filter(|_| is_code(&a) && is_code(&b)) else {
                return Step::Failed("translate_unknown");
            };
            v.push(Missing { folder: format!("{a}_{b}"), records });
        }
    }
    let size = v.iter().flat_map(|m| &m.records).map(|r| r.attachment.size).sum();
    Step::Needs(size, v)
}
/// Downloads the files. A folder only gets its name once it is complete.
pub fn fetch(v: &[Missing], mut progress: impl FnMut(f32)) -> Step {
    // Two windows would write in the same folders.
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return Step::Failed("translate_busy");
    }
    let total = v.iter().flat_map(|m| &m.records).map(|r| r.attachment.size).sum::<u64>().max(1) as f32;
    let mut before = 0;
    let ok =
        v.iter().all(|m| fetch_folder(m, |n| progress((before + n) as f32 / total)).inspect(|n| before += n).is_some());
    BUSY.store(false, Ordering::Release);
    if ok { Step::Ready } else { Step::Failed("translate_offline") }
}
fn fetch_folder(m: &Missing, mut progress: impl FnMut(u64)) -> Option<u64> {
    let part = root().join(format!("{}.part", m.folder));
    fs::create_dir_all(&part).ok()?;
    let (mut before, mut size) = (0, 0);
    for r in &m.records {
        let kind = if m.folder.is_empty() { ENGINE } else { &r.file_type };
        let file = part.join(kind);
        // What an interrupted download already has is kept.
        let is_good = |v: &[u8]| hex(&crypto::sha256(&[v])) == r.decompressed_hash;
        let content = match fs::read(&file).ok().filter(|v| is_good(v)) {
            Some(v) => v,
            None => {
                let packed = receive(&format!("{FILES}{}", r.attachment.location), |n| progress(before + n))?;
                let mut v = vec![];
                let reader = StreamingDecoder::new(packed.as_slice()).ok()?;
                reader.take(MAX_SIZE as u64).read_to_end(&mut v).ok()?;
                if !is_good(&v) {
                    return None;
                }
                fs::write(&file, &v).ok()?;
                v
            }
        };
        size += content.len() as u64;
        before += r.attachment.size;
        progress(before);
    }
    if m.folder.is_empty() {
        fs::rename(part.join(ENGINE), root().join(ENGINE)).ok()?;
        let _ = fs::remove_dir(&part);
        return Some(before);
    }
    let alphas = !m.records[0].name.ends_with("intgemm8.bin");
    let pair = Pair {
        files: m.records.iter().map(|r| r.file_type.clone()).collect(),
        precision: if alphas { "int8shiftAlphaAll" } else { "int8shiftAll" }.into(),
        size,
    };
    fs::write(part.join("pair.json"), serde_json::to_vec(&pair).ok()?).ok()?;
    let to = root().join(&m.folder);
    let _ = fs::remove_dir_all(&to);
    fs::rename(&part, &to).ok()?;
    Some(before)
}
fn receive(url: &str, mut progress: impl FnMut(u64)) -> Option<Vec<u8>> {
    let a = http::get_with(url, vec![], |n| progress(n as u64))?;
    (a.body.len() <= MAX_SIZE).then_some(a.body)
}
fn hex(v: &[u8]) -> String {
    v.iter().map(|b| format!("{b:02x}")).collect()
}

// Engine
/// A page that nobody sees, in a process of its own, which translates for the tabs of a window.
pub struct Translator {
    page: Worker,
    last_used: Instant,
}
impl Translator {
    pub fn new(_env: &Chromium, parent: Handle) -> crate::x11::Outcome<Self> {
        let script = include_str!("../../pages/bergamot.js");
        let html = include_str!("../../pages/translator.html").replace("/*BERGAMOT*/", script);
        let page = Worker::new(parent, html.replace("/*ENGINE*/", ENGINE), |v| {
            if let Some(tab) = v["tab"].as_u64() {
                post_for(tab, Event::Translated(tab, v));
            }
        })?;
        Ok(Translator { page, last_used: Instant::now() })
    }
    /// The answer comes with `Event::Translated`.
    pub fn translate(&mut self, tab: u64, job: &Value, from: &str, to: &str, texts: &Value) {
        let pairs = path(from, to).into_iter().filter_map(|(a, b)| {
            let p = read_pair(&format!("{a}_{b}"))?;
            Some(serde_json::json!({ "folder": format!("{a}_{b}"), "files": p.files, "precision": p.precision }))
        });
        let pairs: Vec<_> = pairs.collect();
        self.tell(serde_json::json!({ "tab": tab, "job": job, "pairs": pairs, "texts": texts }));
    }
    /// Forgets the texts that a page no longer needs.
    pub fn cancel(&mut self, tab: u64) {
        self.tell(serde_json::json!({ "cancel": tab }));
    }
    fn tell(&mut self, message: Value) {
        self.last_used = Instant::now();
        self.page.tell(&message);
    }
    pub fn is_idle(&self) -> bool {
        self.last_used.elapsed() > IDLE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_have_the_names_of_mozilla() {
        let v = ["fr-CH", "zh-CN", "zh_TW", "ZH-Hant-HK", "pt-BR", "no", "EN"].map(code);
        assert_eq!(v, ["fr", "zh-Hans", "zh-Hant", "zh-Hant", "pt", "nb", "en"]);
        assert_eq!((path("en", "fr").len(), path("de", "fr").len()), (1, 2));
        assert_eq!(path("de", "fr")[1], ("en".into(), "fr".into()));
    }
    #[test]
    fn the_best_version_is_chosen() {
        let r = |version: &str, kind: &str, filter: &str| {
            let json = serde_json::json!({
                "version": version, "fileType": kind, "sourceLanguage": "en", "targetLanguage": "fr",
                "filter_expression": filter, "decompressedHash": version, "attachment": { "location": "x", "size": 1 },
            });
            serde_json::from_value::<Record>(json).unwrap()
        };
        let mut all = vec![];
        for (version, filter) in [("3.0", ""), ("3.1", ""), ("3.2a1", ""), ("4.0", "env.appinfo.OS == 'Android'")] {
            all.extend(["vocab", "lex", "model"].map(|k| r(version, k, filter)));
        }
        all.push(r("3.5", "model", ""));
        let v = choose(&all, "en", "fr").unwrap();
        assert_eq!(v.iter().map(|x| x.file_type.as_str()).collect::<Vec<_>>(), ["model", "lex", "vocab"]);
        assert!(v.iter().all(|x| x.version == "3.1"));
        assert!(choose(&all, "fr", "en").is_none());
    }
}
