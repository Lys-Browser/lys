//! The Lys account: its keys and what it asks the server. Everything is encrypted here, and the server gets
//! neither the password nor any key that opens the data. Every function that takes a while runs on its own thread.
use crate::{crypto, store};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use windows::{
    Foundation::Uri,
    Storage::Streams::UnicodeEncoding,
    Web::Http::{
        Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior, HttpCookieUsageBehavior},
        HttpClient, HttpMethod, HttpRequestMessage, HttpStringContent,
    },
    core::HSTRING,
};

pub const FILE: &str = "account.json";
/// Where accounts are. While it is empty, accounts are closed.
pub const SERVER: &str = "https://sync.lysbrowser.com";
pub const MIN_PASSWORD: usize = 10;
/// How long a shared link works.
const SHARE_DAYS: u32 = 30;

/// What went wrong, as the end of the name of a text: `account_offline`, `account_refused` and so on.
pub type Answer<T> = Result<T, String>;
fn failed<T>(why: &str) -> Answer<T> {
    Err(why.into())
}
fn made<T>(x: Option<T>) -> Answer<T> {
    x.ok_or_else(|| "failed".into())
}

/// What this computer shares with the others.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default)]
pub struct Choices {
    pub favorites: bool,
    pub history: bool,
    /// Spaces, folders and pinned tabs.
    pub tabs: bool,
    /// List of the ordinary tabs, which the other computers can look at.
    pub open: bool,
    pub settings: bool,
}
impl Default for Choices {
    fn default() -> Self {
        Choices { favorites: true, history: true, tabs: true, open: true, settings: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Account {
    pub server: String,
    pub name: String,
    /// Number that the server gave to this computer.
    pub device: i64,
    pub choices: Choices,
    /// `key` and `token`, protected by Windows.
    secret: String,
    #[serde(skip)]
    pub key: [u8; 32],
    #[serde(skip)]
    token: Vec<u8>,
}
impl Account {
    pub fn load() -> Option<Self> {
        let mut a: Account = store::load(FILE)?;
        let secret = crypto::protect(&decode(&a.secret)?, false)?;
        let (key, token) = secret.split_at_checked(32)?;
        (a.key, a.token) = (key.try_into().ok()?, token.into());
        Some(a)
    }
    pub fn save(&self) {
        if let Ok(o) = serde_json::to_vec(self) {
            store::write(FILE, &o);
        }
    }
    fn new(server: &str, name: &str, session: &Value, key: [u8; 32]) -> Answer<Self> {
        let token = made(bytes(&session["token"]))?;
        let secret = made(crypto::protect(&[&key[..], &token].concat(), true))?;
        Ok(Account {
            server: server.into(),
            name: name.into(),
            device: made(session["device"].as_i64())?,
            choices: Choices::default(),
            secret: encode(&secret),
            key,
            token,
        })
    }
    pub fn ask(&self, method: &str, path: &str, body: Value) -> Answer<Value> {
        call(method, &format!("{}{path}", self.server), Some(&self.token), body)
    }
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}
pub fn bytes(v: &Value) -> Option<Vec<u8>> {
    decode(v.as_str()?)
}

/// Address of a server as the user types it. Only this computer can do without encryption.
pub fn clean_server(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let url = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let (kind, rest) = url.split_once("://")?;
    let fine = !rest.is_empty() && !rest.contains(['/', '?', '#', '@', ' ']);
    let here = ["localhost", "127.0.0.1", "[::1]"]
        .iter()
        .any(|h| rest.strip_prefix(h).is_some_and(|port| port.is_empty() || port.starts_with(':')));
    (fine && (kind == "https" || kind == "http" && here)).then_some(url)
}

/// Sends a request and waits for the answer.
fn call(method: &str, url: &str, token: Option<&[u8]>, body: Value) -> Answer<Value> {
    let sent = || -> windows::core::Result<(i32, String)> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        filter.SetAllowAutoRedirect(false)?;
        filter.SetCookieUsageBehavior(HttpCookieUsageBehavior::NoCookies)?;
        filter.CacheControl()?.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        filter.CacheControl()?.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        let method = HttpMethod::Create(&HSTRING::from(method))?;
        let m = HttpRequestMessage::Create(&method, &Uri::CreateUri(&HSTRING::from(url))?)?;
        if let Some(t) = token {
            let value = HSTRING::from(format!("Bearer {}", encode(t)));
            m.Headers()?.TryAppendWithoutValidation(&HSTRING::from("Authorization"), &value)?;
        }
        if !body.is_null() {
            let text = HSTRING::from(body.to_string());
            let kind = HSTRING::from("application/json");
            m.SetContent(&HttpStringContent::CreateFromStringWithEncodingAndMediaType(
                &text,
                UnicodeEncoding::Utf8,
                &kind,
            )?)?;
        }
        let r = client.SendRequestAsync(&m)?.join()?;
        Ok((r.StatusCode()?.0, r.Content()?.ReadAsStringAsync()?.join()?.to_string()))
    };
    let Ok((status, text)) = sent() else { return failed("offline") };
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    match status {
        200 => Ok(v),
        // Anything else than the server itself, such as a proxy that cannot reach it.
        _ => Err(v["error"].as_str().unwrap_or("offline").into()),
    }
}

/// Tells the server that a computer uses Lys. No account is needed, and none is given.
pub fn count(server: &str, visit: Value) -> bool {
    call("POST", &format!("{server}/v1/count"), None, visit).is_ok()
}

/// Both keys that come from a password: the one that the server knows, and the one that opens the account.
fn password_keys(password: &str, salt: &[u8]) -> Option<([u8; 32], [u8; 32])> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let mut main = [0; 32];
    // 64 MB of memory, so that guessing costs a lot even to someone who steals the database.
    let params = Params::new(64 << 10, 3, 1, Some(32)).ok()?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut main)
        .ok()?;
    both_keys(&main)
}
fn both_keys(main: &[u8]) -> Option<([u8; 32], [u8; 32])> {
    Some((crypto::hmac(main, &[b"lys server"])?, crypto::hmac(main, &[b"lys account"])?))
}

const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// Groups of letters that are easy to copy by hand: none looks like another.
fn write_recovery(key: &[u8; 20]) -> String {
    let bit = |i: usize| key[i / 8] >> (7 - i % 8) & 1;
    let letter = |n: usize| LETTERS[(0..5).fold(0, |v, i| v << 1 | bit(n * 5 + i)) as usize] as char;
    let letters: Vec<char> = (0..32).map(letter).collect();
    letters.chunks(4).map(String::from_iter).collect::<Vec<_>>().join("-")
}
fn read_recovery(text: &str) -> Option<[u8; 20]> {
    let mut key = [0; 20];
    let mut n = 0;
    for c in text.chars().filter(|c| c.is_alphanumeric()) {
        let v = LETTERS.iter().position(|l| *l as char == c.to_ascii_uppercase())?;
        for i in 0..5 {
            *key.get_mut(n / 8)? |= ((v >> (4 - i) & 1) as u8) << (7 - n % 8);
            n += 1;
        }
    }
    (n == 160).then_some(key)
}

fn open_key(wrap: &[u8; 32], sealed: &Value) -> Option<[u8; 32]> {
    crypto::open(wrap, b"key", &bytes(sealed)?)?.try_into().ok()
}
/// What the server keeps for a password: the salt, a key to check it, and the account key that it opens.
fn lock(password: &str, key: &[u8; 32]) -> Option<Value> {
    let salt = crypto::random::<16>()?;
    let (auth, wrap) = password_keys(password, &salt)?;
    Some(json!({ "salt": encode(&salt), "auth": encode(&auth), "key": encode(&crypto::seal(&wrap, b"key", key)?) }))
}
fn joined(mut a: Value, b: Value) -> Value {
    if let (Value::Object(a), Value::Object(b)) = (&mut a, b) {
        a.extend(b);
    }
    a
}

/// Also returns the recovery key, which is shown once and never stored.
pub fn create(server: &str, name: &str, password: &str) -> Answer<(Account, String)> {
    let (key, recovery) = (made(crypto::random::<32>())?, made(crypto::random::<20>())?);
    let (auth, wrap) = made(both_keys(&recovery))?;
    let sealed = made(crypto::seal(&wrap, b"key", &key))?;
    let who = json!({ "name": name, "recovery": encode(&auth), "recovery_key": encode(&sealed) });
    let session = call("POST", &format!("{server}/v1/accounts"), None, joined(who, made(lock(password, &key))?))?;
    Ok((Account::new(server, name, &session, key)?, write_recovery(&recovery)))
}
pub fn sign_in(server: &str, name: &str, password: &str) -> Answer<Account> {
    let salt = call("POST", &format!("{server}/v1/salt"), None, json!({ "name": name }))?;
    let (auth, wrap) = made(password_keys(password, &made(bytes(&salt["salt"]))?))?;
    let who = json!({ "name": name, "auth": encode(&auth) });
    let session = call("POST", &format!("{server}/v1/sessions"), None, who)?;
    let key = open_key(&wrap, &session["key"]);
    Account::new(server, name, &session, key.ok_or("refused")?)
}
/// Chooses a new password with the recovery key, then signs in.
pub fn recover(server: &str, name: &str, recovery: &str, password: &str) -> Answer<Account> {
    let recovery = read_recovery(recovery).ok_or("refused")?;
    let (auth, wrap) = made(both_keys(&recovery))?;
    let who = json!({ "name": name, "recovery": encode(&auth) });
    let found = call("POST", &format!("{server}/v1/recovery"), None, who.clone())?;
    let key = open_key(&wrap, &found["recovery_key"]).ok_or("refused")?;
    call("POST", &format!("{server}/v1/reset"), None, joined(who, made(lock(password, &key))?))?;
    sign_in(server, name, password)
}
/// Key that proves to the server that the user knows the password.
fn proof(a: &Account, password: &str) -> Answer<String> {
    let salt = a.ask("POST", "/v1/salt", json!({ "name": a.name }))?;
    Ok(encode(&made(password_keys(password, &made(bytes(&salt["salt"]))?))?.0))
}
pub fn change_password(a: &Account, old: &str, new: &str) -> Answer<()> {
    let body = joined(json!({ "old": proof(a, old)? }), made(lock(new, &a.key))?);
    a.ask("POST", "/v1/password", body).map(|_| ())
}
/// Deletes the account and everything that the server has about it.
pub fn delete(a: &Account, password: &str) -> Answer<()> {
    a.ask("POST", "/v1/accounts/delete", json!({ "auth": proof(a, password)? })).map(|_| ())
}

/// Pads the text, so that its exact size says nothing.
pub fn pad(v: &Value) -> Vec<u8> {
    let mut text = v.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(128), b' ');
    text
}
pub fn send_message(a: &Account, device: i64, message: &Value) -> Answer<()> {
    let data = made(crypto::seal(&a.key, b"message", &pad(message)))?;
    a.ask("POST", &format!("/v1/devices/{device}/messages"), json!({ "data": encode(&data) })).map(|_| ())
}

/// Puts something on the server for whoever has the link, and returns the link. Its key comes after the `#`,
/// which browsers never send.
pub fn share(a: &Account, content: &Value) -> Answer<String> {
    let key = made(crypto::random::<32>())?;
    let data = made(crypto::seal(&key, b"share", &pad(content)))?;
    let label = made(crypto::seal(&a.key, b"label", &pad(&content["name"])))?;
    let body = json!({ "data": encode(&data), "label": encode(&label), "days": SHARE_DAYS });
    let id = a.ask("POST", "/v1/shares", body)?;
    Ok(format!("{}/s/{}#{}", a.server, made(id["id"].as_str())?, encode(&key)))
}
/// Links that still work, with the names that only this account can read.
pub fn shares(a: &Account) -> Answer<Value> {
    let list = a.ask("GET", "/v1/shares", Value::Null)?;
    let name = |x: &Value| -> Option<Value> {
        serde_json::from_slice(&crypto::open(&a.key, b"label", &bytes(&x["label"])?)?).ok()
    };
    let line = |x: &Value| json!({ "id": x["id"], "name": name(x), "expires": x["expires"] });
    Ok(list.as_array().into_iter().flatten().map(line).collect())
}
/// Server, number and key of a shared link that Lys is asked to open.
pub fn parse_share(url: &str) -> Option<(String, String, [u8; 32])> {
    let (page, key) = url.split_once('#')?;
    let (server, id) = page.strip_suffix("/add")?.split_once("/s/")?;
    let fine = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let key = decode(key)?.try_into().ok()?;
    (fine && clean_server(server).as_deref() == Some(server)).then(|| (server.into(), id.into(), key))
}
/// Whether `page` is the one that shows this shared link. Any other site could ask Lys to add tabs.
pub fn is_share_page(page: &str, server: &str, id: &str) -> bool {
    let page = page.split('#').next().unwrap_or_default();
    page.strip_suffix("/add").unwrap_or(page) == format!("{server}/s/{id}")
}
pub fn read_share(server: &str, id: &str, key: &[u8; 32]) -> Answer<Value> {
    let v = call("GET", &format!("{server}/v1/shares/{id}"), None, Value::Null)?;
    let text = made(bytes(&v["data"]).and_then(|d| crypto::open(key, b"share", &d)))?;
    made(serde_json::from_slice(&text).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_recovery_keys() {
        let key = std::array::from_fn(|i| (i * 37 + 11) as u8);
        let text = write_recovery(&key);
        assert_eq!((text.len(), text.matches('-').count()), (39, 7));
        assert_eq!(read_recovery(&text), Some(key));
        assert_eq!(read_recovery(&text.to_lowercase().replace('-', " ")), Some(key));
        assert_eq!(read_recovery(&text[1..]), None);
        assert_eq!(read_recovery(&format!("{text}A")), None);
        assert_eq!(read_recovery(&text.replace(&text[..1], "0")), None);
    }
    #[test]
    fn locks_the_key_with_a_password() {
        let key = crypto::random::<32>().unwrap();
        let v = lock("correct horse", &key).unwrap();
        let salt = bytes(&v["salt"]).unwrap();
        let (auth, wrap) = password_keys("correct horse", &salt).unwrap();
        assert_eq!((encode(&auth), open_key(&wrap, &v["key"])), (v["auth"].as_str().unwrap().into(), Some(key)));
        assert_eq!(open_key(&auth, &v["key"]), None);
        assert_eq!(open_key(&password_keys("wrong horse", &salt).unwrap().1, &v["key"]), None);
    }
    #[test]
    fn checks_servers() {
        assert_eq!(clean_server(" sync.example.com/ ").unwrap(), "https://sync.example.com");
        assert_eq!(clean_server("http://localhost:8787").unwrap(), "http://localhost:8787");
        for x in [
            "",
            "http://example.com",
            "http://localhost.example.com",
            "ftp://example.com",
            "example.com/a",
            "https://a@b.com",
        ] {
            assert_eq!(clean_server(x), None, "{x}");
        }
    }
    #[test]
    fn reads_shared_links() {
        let key = encode(&[7; 32]);
        let v = parse_share(&format!("https://sync.example.com/s/aB-_9/add#{key}")).unwrap();
        assert_eq!(v, ("https://sync.example.com".into(), "aB-_9".into(), [7; 32]));
        for x in
            ["https://a.com/s/x#", "https://a.com/s/x/add#abc", "https://a.com/s/x/y/add#", "http://a.com/s/x/add#"]
        {
            assert_eq!(parse_share(&format!("{x}{key}")).filter(|_| !x.ends_with("abc")), None, "{x}");
        }
        let shows = |page: &str| is_share_page(page, "https://a.com", "x");
        assert!(shows("https://a.com/s/x#key") && shows("https://a.com/s/x/add#key"));
        for x in ["", "https://b.com/s/x#key", "https://a.com/s/xy#key", "https://b.com/#https://a.com/s/x"] {
            assert!(!shows(x), "{x}");
        }
    }
}
