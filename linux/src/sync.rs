//! Synchronization between the computers of an account. What Lys stores becomes a list of items, each with a name
//! such as `favorite/0/https://example.com/`. `Shadow` remembers the list as the server last had it: what differs
//! from it has changed here. The server only sees numbers and encrypted bytes.
use crate::{
    account::{Choices, bytes, encode, pad},
    crypto, store,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const FILE: &str = "sync.json";
pub type Items = BTreeMap<String, Value>;

/// Items and bytes of one request.
const MAX_ITEMS: usize = 500;
const MAX_BYTES: usize = 3 << 20;
/// The server refuses longer items.
const MAX_ITEM: usize = 900 << 10;
/// Far more than it takes. The rest waits for the next time.
const MAX_ROUNDS: usize = 500;

/// Part of the name before the first `/`.
fn kind(key: &str) -> &str {
    key.split('/').next().unwrap_or_default()
}
/// The items that another version of Lys may send, and that this one does not know, are left alone.
fn is_wanted(c: &Choices, key: &str) -> bool {
    match kind(key) {
        "setting" => c.settings,
        "favorite" | "reading" => c.favorites,
        "visit" => c.history,
        "space" | "folder" | "tab" => c.tabs,
        "order" if key.starts_with("order/favorite") => c.favorites,
        "order" => c.tabs,
        "open" => true,
        _ => false,
    }
}
/// Titles change all the time by themselves, so a new one alone is not worth sending.
fn fingerprint(key: &str, v: &Value) -> u64 {
    let mut v = v.clone();
    match kind(key) {
        "tab" => v["title"] = Value::Null,
        "open" => v["tabs"].as_array_mut().into_iter().flatten().for_each(|x| x["title"] = Value::Null),
        _ => {}
    }
    store::hash(&v.to_string())
}
/// Whether the user changed nothing between these two.
pub fn is_same(key: &str, a: Option<&Value>, b: Option<&Value>) -> bool {
    a.map(|v| fingerprint(key, v)) == b.map(|v| fingerprint(key, v))
}
pub fn list(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| Some(x.as_str()?.into())).collect()
}

/// One item as the server has it.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
struct Entry {
    /// Zero until the server has it.
    seq: i64,
    hash: u64,
    /// When it was found to be different here, zero while it is not.
    changed: u64,
    /// Visits that the server counted.
    count: u64,
    /// Content of an `order` item.
    order: Vec<String>,
    /// This computer could not use it, so its absence does not mean that the user deleted it.
    absent: bool,
}
impl Entry {
    fn new(key: &str, seq: i64, v: &Value) -> Self {
        let order = if kind(key) == "order" { list(v) } else { vec![] };
        Entry { seq, hash: fingerprint(key, v), count: v["count"].as_u64().unwrap_or(0), order, ..Default::default() }
    }
    fn differs(&self, key: &str, v: &Value) -> bool {
        if kind(key) == "order" && self.seq != 0 {
            // What is gone from the list is known from its own item.
            let mine = list(v);
            let known: HashSet<&String> = mine.iter().collect();
            return mine.iter().ne(self.order.iter().filter(|x| known.contains(x)));
        }
        self.seq == 0 || self.hash != fingerprint(key, v)
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Shadow {
    /// Number of the last change that was read.
    since: i64,
    /// Everything was read once. Until then, what the server has wins.
    linked: bool,
    items: BTreeMap<String, Entry>,
    /// Last time it worked, in seconds since the Unix epoch.
    pub time: u64,
    /// Open tabs of the other computers, by item.
    pub others: Items,
}
impl Shadow {
    /// Reads everything again, as on a computer that was just added.
    pub fn read_again(&mut self) {
        (self.since, self.linked) = (0, false);
    }
    /// The files behind these kinds could not be read, so nothing in them was deleted by the user.
    pub fn forget(&mut self, kinds: &[&str]) {
        let before = self.items.len();
        self.items.retain(|k, _| !kinds.contains(&kind(k)));
        if self.items.len() != before {
            self.read_again();
        }
    }
    /// Notes what is different here, and since when.
    fn compare(&mut self, local: &Items, now: u64) {
        for (key, v) in local {
            let e = self.items.entry(key.clone()).or_default();
            e.absent = false;
            if !e.differs(key, v) {
                e.changed = 0;
            } else if e.changed == 0 {
                e.changed = now;
            }
        }
        self.items.retain(|key, e| {
            // Settings always have a value. One that is not listed is only kept for this computer.
            if !local.contains_key(key) && !e.absent && kind(key) != "setting" && e.changed == 0 {
                e.changed = now;
            }
            local.contains_key(key) || e.seq != 0
        });
    }
    /// Whether there is something to send.
    pub fn is_late(&self, local: &Items, choices: &Choices) -> bool {
        let changed = |(key, v): (&String, &Value)| self.items.get(key).is_none_or(|e| e.differs(key, v));
        let gone = |(key, e): (&String, &Entry)| {
            !local.contains_key(key)
                && !e.absent
                && is_wanted(choices, key)
                && !["setting", "order"].contains(&kind(key))
        };
        local.iter().filter(|x| is_wanted(choices, x.0)).any(changed) || self.items.iter().any(gone)
    }
    /// Request that deletes one item of the server, when there is nothing else to exchange.
    pub fn removal(&self, key: &[u8; 32], name: &str) -> Option<Value> {
        let id = Keys::new(key)?.id(name)?;
        let item = json!({ "id": encode(&id), "base": self.items.get(name)?.seq, "data": null });
        Some(json!({ "since": self.since, "items": [item] }))
    }
    /// After `Outcome::changes` were applied: what this computer made of them is not a change by the user.
    pub fn settle(&mut self, applied: &[&String], local: &Items) {
        for key in applied {
            let Some(e) = self.items.get_mut(*key) else { continue };
            match local.get(*key) {
                _ if ["visit", "order"].contains(&kind(key)) => {}
                Some(v) => e.hash = fingerprint(key, v),
                None => e.absent = true,
            }
        }
    }
}

/// What this computer has to do once the server has answered.
pub struct Outcome {
    pub shadow: Shadow,
    /// New value of each item, or nothing to delete it.
    pub changes: BTreeMap<String, Option<Value>>,
    /// Spaces, folders and tabs that both sides had: the number here, then the one of the account.
    pub renamed: Vec<(String, String)>,
    /// The items of this computer, with their new numbers.
    pub before: Items,
    pub messages: Vec<(i64, Value)>,
}

pub struct Request<'a> {
    pub key: &'a [u8; 32],
    pub choices: Choices,
    pub local: Items,
    /// The user never chose how the only space of this computer looks.
    pub plain: bool,
    /// Messages that were shown.
    pub read: Vec<i64>,
    pub now: u64,
}

struct Keys {
    ids: [u8; 32],
    data: [u8; 32],
}
impl Keys {
    fn new(key: &[u8; 32]) -> Option<Self> {
        Some(Keys { ids: crypto::hmac(key, &[b"ids"])?, data: crypto::hmac(key, &[b"items"])? })
    }
    fn id(&self, key: &str) -> Option<Vec<u8>> {
        Some(crypto::hmac(&self.ids, &[key.as_bytes()])?[..16].to_vec())
    }
    fn seal(&self, id: &[u8], key: &str, v: &Value, time: u64) -> Option<Vec<u8>> {
        crypto::seal(&self.data, id, &pad(&json!({ "k": key, "v": v, "t": time })))
    }
    fn open(&self, id: &[u8], data: &[u8]) -> Option<(String, Value, u64)> {
        let mut v: Value = serde_json::from_slice(&crypto::open(&self.data, id, data)?).ok()?;
        Some((v["k"].as_str()?.into(), v["v"].take(), v["t"].as_u64()?))
    }
}

/// Exchanges changes with the server until both sides have the same. `ask` sends one request. Nothing is lost when
/// it fails: the next time starts again from the same `shadow`, and finds its own changes on the server.
pub fn run(
    r: Request,
    mut shadow: Shadow,
    mut ask: impl FnMut(Value) -> Result<Value, String>,
) -> Result<Outcome, String> {
    let keys = Keys::new(r.key).ok_or("failed")?;
    let mut local = r.local;
    local.retain(|k, v| is_wanted(&r.choices, k) && v.to_string().len() < MAX_ITEM);
    shadow.items.retain(|k, _| is_wanted(&r.choices, k));
    let first = !shadow.linked;
    if !first {
        shadow.compare(&local, r.now);
    }
    let mut before = local.clone();
    let (mut changes, mut renamed, mut messages) = (BTreeMap::new(), vec![], vec![]);
    let mut names: HashMap<Vec<u8>, String> =
        shadow.items.keys().chain(local.keys()).filter_map(|k| Some((keys.id(k)?, k.clone()))).collect();

    // Everything is read before anything is sent.
    let (mut incoming, mut up_to_date) = (HashMap::new(), false);
    for _ in 0..MAX_ROUNDS {
        let (mut sent, mut items, mut size) = (vec![], vec![], 0);
        if up_to_date {
            for (key, e) in shadow.items.iter().filter(|x| x.1.changed != 0) {
                let id = keys.id(key).ok_or("failed")?;
                let data = match local.get(key) {
                    Some(v) => Some(encode(&keys.seal(&id, key, v, e.changed).ok_or("failed")?)),
                    None => None,
                };
                size += data.as_ref().map_or(0, String::len);
                if !items.is_empty() && size > MAX_BYTES || items.len() == MAX_ITEMS {
                    break;
                }
                items.push(json!({ "id": encode(&id), "base": e.seq, "data": data }));
                sent.push(key.clone());
            }
            if items.is_empty() {
                break;
            }
        }
        let reply = ask(json!({ "since": shadow.since, "items": items, "read": r.read }))?;
        let saved = reply["saved"].as_array().map_or(&[][..], Vec::as_slice);
        for (key, seq) in sent.iter().zip(saved) {
            let Some(seq) = seq.as_i64() else { continue };
            match local.get(key) {
                Some(v) => drop(shadow.items.insert(key.clone(), Entry::new(key, seq, v))),
                None => drop(shadow.items.remove(key)),
            }
        }
        for x in reply["items"].as_array().into_iter().flatten() {
            let (Some(id), Some(seq)) = (bytes(&x["id"]), x["seq"].as_i64()) else { continue };
            let item = match bytes(&x["data"]) {
                // Data that cannot be opened was not written with the keys of this account.
                Some(data) => {
                    let o = keys.open(&id, &data).filter(|o| keys.id(&o.0).as_ref() == Some(&id));
                    o.map(|(key, v, time)| (key, Some(v), time))
                }
                None => names.get(&id).map(|k| (k.clone(), None, 0)),
            };
            let Some((key, v, time)) = item.filter(|x| is_wanted(&r.choices, &x.0)) else { continue };
            incoming.insert(key, (v, time, seq));
        }
        for x in reply["messages"].as_array().into_iter().flatten() {
            let text = bytes(&x["data"]).and_then(|d| crypto::open(r.key, b"message", &d));
            let message = text.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
            if let Some(id) = x["id"].as_i64().filter(|id| messages.iter().all(|m: &(i64, Value)| m.0 != *id)) {
                messages.push((id, message));
            }
        }
        shadow.since = reply["since"].as_i64().unwrap_or(shadow.since);
        if reply["more"] == true {
            continue;
        }

        if first && !up_to_date {
            renamed = find_twins(&mut local, &incoming, r.plain);
            before = local.clone();
            shadow.compare(&local, r.now);
            names.extend(local.keys().filter_map(|k| Some((keys.id(k)?, k.clone()))));
        }
        for (key, (v, time, seq)) in incoming.drain() {
            names.insert(keys.id(&key).ok_or("failed")?, key.clone());
            let new = resolve(&mut shadow, &local, first, &key, (v, time, seq));
            if let Some(new) = new {
                match &new {
                    Some(v) => drop(local.insert(key.clone(), v.clone())),
                    None => drop(local.remove(&key)),
                }
                changes.insert(key, new);
            }
        }
        (shadow.linked, up_to_date) = (true, true);
    }
    shadow.time = r.now;
    Ok(Outcome { shadow, changes, renamed, before, messages })
}

/// Value of an item on the server, or nothing if it was deleted, when it was changed and its number.
type Remote = (Option<Value>, u64, i64);

/// Chooses between an item of the server and what this computer has. Returns what must change here.
fn resolve(
    shadow: &mut Shadow,
    local: &Items,
    first: bool,
    key: &str,
    (theirs, time, seq): Remote,
) -> Option<Option<Value>> {
    let (mine, e) = (local.get(key), shadow.items.get(key).cloned().unwrap_or_default());
    if seq <= e.seq {
        return None;
    }
    let Some(theirs) = theirs else {
        // Something that was changed here is still useful, even if it was deleted elsewhere.
        if mine.is_some() && e.changed != 0 {
            shadow.items.insert(key.into(), Entry { changed: e.changed, ..Default::default() });
            return None;
        }
        shadow.items.remove(key);
        return mine.map(|_| None);
    };
    let synced = Entry::new(key, seq, &theirs);
    let Some(mine) = mine else {
        shadow.items.insert(key.into(), synced);
        return Some(Some(theirs));
    };
    if fingerprint(key, mine) == synced.hash {
        shadow.items.insert(key.into(), synced);
        return None;
    }
    if e.changed != 0 && kind(key) == "visit" {
        // Both computers have opened the page since the last time.
        let number = |v: &Value, name: &str| v[name].as_u64().unwrap_or(0);
        let (a, b) = (number(mine, "count"), number(&theirs, "count"));
        let mut both = theirs.clone();
        both["count"] = (if first { a.max(b) } else { b + a.saturating_sub(e.count) }).min(u32::MAX as u64).into();
        if number(mine, "time") > number(&theirs, "time") {
            (both["time"], both["title"]) = (mine["time"].clone(), mine["title"].clone());
        }
        let changed = if both == theirs { 0 } else { e.changed };
        shadow.items.insert(key.into(), Entry { changed, ..synced });
        return (both != *mine).then_some(Some(both));
    }
    if e.changed > time && !first {
        // Sent again, now that it is based on the last version.
        shadow.items.insert(key.into(), Entry { changed: e.changed, ..synced });
        return None;
    }
    shadow.items.insert(key.into(), synced);
    Some(Some(theirs))
}

/// The first time, both sides can have the same space or pinned tab under two numbers. Those of the account win.
fn find_twins(local: &mut Items, remote: &HashMap<String, Remote>, plain: bool) -> Vec<(String, String)> {
    let mut all = vec![];
    for (kind, fields) in [
        ("space/", &["name"][..]),
        ("folder/", &["name", "space", "parent", "feed"]),
        ("tab/", &["url", "space", "folder", "pinned"]),
    ] {
        let look = |v: &Value| fields.iter().map(|f| v[f].clone()).collect::<Vec<_>>();
        let mut theirs: Vec<(&str, Vec<Value>)> = remote
            .iter()
            .filter(|(k, _)| !local.contains_key(*k))
            .filter_map(|(k, x)| Some((k.strip_prefix(kind)?, look(x.0.as_ref()?))))
            .collect();
        theirs.sort_by_key(|x| x.0);
        let mine: Vec<(String, Vec<Value>)> =
            local.iter().filter_map(|(k, v)| Some((k.strip_prefix(kind)?.into(), look(v)))).collect();
        let only = plain && mine.len() == 1 && kind == "space/";
        for (uid, what) in mine {
            if remote.get(&format!("{kind}{uid}")).is_some_and(|x| x.0.is_some()) {
                continue;
            }
            let mut twin = theirs.iter().position(|x| x.1 == what);
            if only && twin.is_none() {
                // The space that Lys made on a new computer is the first one of the account.
                let first = remote.get("order/space").and_then(|x| list(x.0.as_ref()?).into_iter().next());
                twin = theirs.iter().position(|x| Some(x.0) == first.as_deref());
            }
            if let Some(i) = twin {
                let other = theirs.remove(i).0.to_string();
                rename(local, &uid, &other);
                all.push((uid, other));
            }
        }
    }
    all
}
/// Numbers are long and random, so they can be replaced wherever they are.
fn rename(local: &mut Items, from: &str, to: &str) {
    let is_about = |k: &str| ["space", "favorite", "folder", "tab", "order"].contains(&kind(k));
    let keys: Vec<String> = local.keys().filter(|k| is_about(k)).cloned().collect();
    for key in keys {
        let Some(v) = local.remove(&key) else { continue };
        let text = v.to_string();
        let v = if text.contains(from) { serde_json::from_str(&text.replace(from, to)).unwrap_or(v) } else { v };
        local.insert(key.replace(from, to), v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same rules as the real server, which has tests of its own.
    #[derive(Default)]
    struct Server {
        seq: i64,
        items: BTreeMap<String, (i64, Value)>,
        fails_after: Option<usize>,
    }
    impl Server {
        fn ask(&mut self, q: Value) -> Result<Value, String> {
            if let Some(n) = &mut self.fails_after {
                *n = n.checked_sub(1).ok_or("offline")?;
            }
            let (mut saved, mut mine) = (vec![], vec![]);
            for x in q["items"].as_array().unwrap() {
                let id = x["id"].as_str().unwrap().to_string();
                let last = self.items.get(&id).filter(|x| !x.1.is_null()).map_or(0, |x| x.0);
                if last != x["base"].as_i64().unwrap() {
                    saved.push(Value::Null);
                    continue;
                }
                self.seq += 1;
                self.items.insert(id, (self.seq, x["data"].clone()));
                saved.push(self.seq.into());
                mine.push(self.seq);
            }
            let since = q["since"].as_i64().unwrap();
            let mut new: Vec<_> = self.items.iter().filter(|x| x.1.0 > since).collect();
            new.sort_by_key(|x| x.1.0);
            let more = new.len() > 3;
            new.truncate(3);
            let end = new.last().map_or(since, |x| x.1.0);
            let items: Vec<_> = new
                .iter()
                .filter(|x| !mine.contains(&x.1.0))
                .map(|(id, x)| json!({ "id": id, "seq": x.0, "data": x.1 }))
                .collect();
            Ok(json!({ "since": end, "more": more, "saved": saved, "items": items, "messages": [] }))
        }
    }
    #[derive(Default)]
    struct Computer {
        items: Items,
        shadow: Shadow,
        choices: Choices,
        plain: bool,
    }
    impl Computer {
        fn new(items: &[(&str, Value)]) -> Self {
            let items = items.iter().map(|x| (x.0.to_string(), x.1.clone())).collect();
            Computer { items, ..Default::default() }
        }
        fn try_sync(&mut self, s: &mut Server, now: u64) -> Result<Vec<(String, String)>, String> {
            let r = Request {
                key: &[7; 32],
                choices: self.choices,
                local: self.items.clone(),
                plain: self.plain,
                read: vec![],
                now,
            };
            let o = run(r, self.shadow.clone(), |q| s.ask(q))?;
            let others = std::mem::take(&mut self.items).into_iter().filter(|x| !is_wanted(&self.choices, &x.0));
            let others: Vec<_> = others.collect();
            self.items = o.before;
            self.items.extend(others);
            for (key, v) in &o.changes {
                match v {
                    Some(v) => drop(self.items.insert(key.clone(), v.clone())),
                    None => drop(self.items.remove(key)),
                }
            }
            self.shadow = o.shadow;
            self.shadow.settle(&o.changes.keys().collect::<Vec<_>>(), &self.items);
            Ok(o.renamed)
        }
        fn sync(&mut self, s: &mut Server, now: u64) {
            self.try_sync(s, now).unwrap();
        }
        fn set(&mut self, key: &str, v: Value) {
            self.items.insert(key.into(), v);
        }
    }
    fn pair(items: &[(&str, Value)]) -> (Server, Computer, Computer) {
        let (mut s, mut a, mut b) = (Server::default(), Computer::new(items), Computer::default());
        a.sync(&mut s, 10);
        b.sync(&mut s, 11);
        assert_eq!(a.items, b.items);
        (s, a, b)
    }

    #[test]
    fn copies_changes_and_deletions() {
        let many: Vec<_> = (0..10).map(|i| (format!("favorite/0/{i}"), json!({ "title": i }))).collect();
        let many: Vec<_> = many.iter().map(|x| (x.0.as_str(), x.1.clone())).collect();
        let (mut s, mut a, mut b) = pair(&many);
        a.set("favorite/0/3", json!({ "title": "new" }));
        b.items.remove("favorite/0/4");
        b.set("favorite/0/x", json!({ "title": "x" }));
        assert!(a.shadow.is_late(&a.items, &a.choices) && b.shadow.is_late(&b.items, &b.choices));
        a.sync(&mut s, 20);
        b.sync(&mut s, 21);
        a.sync(&mut s, 22);
        assert_eq!(a.items, b.items);
        assert_eq!((a.items.len(), &a.items["favorite/0/3"]["title"]), (10, &json!("new")));
        assert!(!a.shadow.is_late(&a.items, &a.choices));
        // Once both agree, nothing goes back and forth.
        let seq = s.seq;
        a.sync(&mut s, 23);
        b.sync(&mut s, 24);
        assert_eq!(s.seq, seq);
        // A setting without a value is not a deleted one.
        a.set("setting/home_sites", Value::Null);
        a.sync(&mut s, 25);
        b.sync(&mut s, 26);
        assert_eq!(b.items.get("setting/home_sites"), Some(&Value::Null));
        let seq = s.seq;
        b.sync(&mut s, 27);
        assert_eq!(s.seq, seq);
        // What was deleted can be added again.
        a.set("favorite/0/4", json!({ "title": "back" }));
        a.sync(&mut s, 30);
        b.sync(&mut s, 31);
        assert_eq!(b.items["favorite/0/4"]["title"], "back");
    }
    #[test]
    fn settles_conflicts() {
        let (mut s, mut a, mut b) = pair(&[("setting/a", json!(1)), ("setting/b", json!(1)), ("tab/1", json!({}))]);
        // The last change wins, whatever the order in which they arrive.
        a.set("setting/a", json!("early"));
        a.shadow.compare(&a.items, 20);
        b.set("setting/a", json!("late"));
        b.sync(&mut s, 25);
        a.sync(&mut s, 30);
        assert_eq!(a.items["setting/a"], "late");
        a.set("setting/b", json!("late"));
        b.set("setting/b", json!("early"));
        b.shadow.compare(&b.items, 40);
        a.sync(&mut s, 50);
        b.sync(&mut s, 60);
        assert_eq!(b.items["setting/b"], "late");
        // A change is worth more than a deletion.
        a.items.remove("tab/1");
        b.set("tab/1", json!({ "name": "kept" }));
        a.sync(&mut s, 70);
        b.sync(&mut s, 71);
        a.sync(&mut s, 72);
        assert_eq!((&a.items["tab/1"]["name"], &a.items), (&json!("kept"), &b.items));
    }
    #[test]
    fn adds_visits_together() {
        let visit = |count: u32, time: u32| json!({ "title": "", "count": count, "time": time });
        let (mut s, mut a, mut b) = pair(&[("visit/x", visit(5, 10))]);
        a.set("visit/x", visit(7, 20));
        b.set("visit/x", visit(6, 30));
        a.sync(&mut s, 40);
        b.sync(&mut s, 41);
        a.sync(&mut s, 42);
        assert_eq!((&a.items["visit/x"], &b.items["visit/x"]), (&visit(8, 30), &visit(8, 30)));
        // A computer that already had this history does not count it twice.
        let mut c = Computer::new(&[("visit/x", visit(9, 5)), ("visit/y", visit(1, 1))]);
        c.sync(&mut s, 50);
        assert_eq!((&c.items["visit/x"], c.items.len()), (&visit(9, 30), 2));
    }
    #[test]
    fn joins_a_second_computer() {
        let space = |name: &str| json!({ "name": name });
        let tab = |url: &str, space: &str| json!({ "url": url, "space": space, "folder": "", "pinned": false });
        let (mut s, ..) = pair(&[
            ("space/aaaa", space("Work")),
            ("space/bbbb", space("Home")),
            ("order/space", json!(["bbbb", "aaaa"])),
            ("tab/cccc", tab("https://a.com/", "aaaa")),
        ]);
        let mut c = Computer::new(&[
            ("space/1111", space("Work")),
            ("order/space", json!(["1111"])),
            ("tab/2222", tab("https://a.com/", "1111")),
            ("tab/3333", tab("https://b.com/", "1111")),
        ]);
        let renamed = c.try_sync(&mut s, 20).unwrap();
        assert_eq!(renamed, [("1111".into(), "aaaa".into()), ("2222".into(), "cccc".into())]);
        assert_eq!((c.items.len(), &c.items["tab/3333"]["space"]), (6 - 1, &json!("aaaa")));
        // The one that Lys made by itself is the first one of the account, but not one that the user has changed.
        let mut d = Computer::new(&[("space/4444", space("Other")), ("order/space", json!(["4444"]))]);
        assert!(
            d.try_sync(&mut Server { items: s.items.clone(), seq: s.seq, ..Default::default() }, 30)
                .unwrap()
                .is_empty()
        );
        let mut d = Computer::new(&[("space/4444", space("Other")), ("order/space", json!(["4444"]))]);
        d.plain = true;
        assert_eq!(d.try_sync(&mut s, 30).unwrap(), [("4444".into(), "bbbb".into())]);
        assert_eq!(d.items["space/bbbb"]["name"], "Home");
    }
    #[test]
    fn keeps_the_order() {
        let (mut s, mut a, mut b) = pair(&[("order/tab", json!(["1", "2", "3"]))]);
        // An item that only one side has does not make them argue.
        a.set("order/tab", json!(["1", "3"]));
        assert!(!a.shadow.is_late(&a.items, &a.choices));
        a.set("order/tab", json!(["3", "1"]));
        a.sync(&mut s, 20);
        b.sync(&mut s, 21);
        assert_eq!(b.items["order/tab"], json!(["3", "1"]));
    }
    #[test]
    fn goes_on_after_a_failure() {
        let visits: Vec<_> = (0..1200).map(|i| (format!("visit/{i}"), json!({ "count": 1, "time": i }))).collect();
        let visits: Vec<_> = visits.iter().map(|x| (x.0.as_str(), x.1.clone())).collect();
        let (mut s, mut a) = (Server { fails_after: Some(3), ..Default::default() }, Computer::new(&visits));
        assert_eq!(a.try_sync(&mut s, 10), Err("offline".into()));
        assert!(!s.items.is_empty() && !a.shadow.linked);
        s.fails_after = None;
        a.sync(&mut s, 20);
        assert_eq!((s.items.len(), s.seq), (1200, 1200));
        assert!(a.items.values().all(|v| v["count"] == 1));
    }
    #[test]
    fn leaves_out_what_is_not_wanted() {
        let (mut s, mut a, mut b) = pair(&[("visit/x", json!({ "count": 1, "time": 1 })), ("setting/a", json!(1))]);
        // Turning history off deletes nothing, on neither side.
        a.choices.history = false;
        a.items.remove("visit/x");
        a.sync(&mut s, 20);
        b.sync(&mut s, 21);
        assert!(b.items.contains_key("visit/x"));
        a.choices.history = true;
        a.shadow.read_again();
        a.sync(&mut s, 30);
        assert!(a.items.contains_key("visit/x"));
        // Neither does a file that could not be read.
        a.items.remove("visit/x");
        a.shadow.forget(&["visit"]);
        a.sync(&mut s, 40);
        assert!(a.items.contains_key("visit/x"));
        // A setting that only counts here is not sent, and an item that cannot be used is not deleted.
        a.items.remove("setting/a");
        b.set("tab/1", json!({}));
        b.sync(&mut s, 50);
        let local = a.items.clone();
        a.sync(&mut s, 51);
        a.items = local;
        a.shadow.settle(&[&"tab/1".into()], &a.items);
        a.sync(&mut s, 52);
        b.sync(&mut s, 53);
        assert!(b.items.contains_key("tab/1") && b.items.contains_key("setting/a"));
    }
    #[test]
    fn hides_everything_from_the_server() {
        let (s, ..) = pair(&[("favorite/0/https://secret.example/", json!({ "title": "secret" }))]);
        for (id, (_, data)) in &s.items {
            let data = bytes(data).unwrap();
            assert!(!id.contains("secret") && !String::from_utf8_lossy(&data).contains("secret"));
            assert_eq!((data.len() - 28) % 128, 0);
        }
        // An item cannot be given for another one.
        let keys = Keys { ids: [1; 32], data: [2; 32] };
        let sealed = keys.seal(b"a", "tab/1", &json!(1), 5).unwrap();
        assert_eq!(keys.open(b"a", &sealed), Some(("tab/1".into(), json!(1), 5)));
        assert_eq!(keys.open(b"b", &sealed), None);
    }
}
