//! Saved passwords. Windows encrypts each one for the current user.
//! They are only decrypted to fill in a form, or when the user asks to see one.
use crate::{
    crypto::{self, protect},
    sqlite::Db,
    store::{self, host},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};

const FILE: &str = "passwords.json";

#[derive(Serialize, Deserialize, Clone)]
pub struct Login {
    pub host: String,
    pub user: String,
    /// Encrypted, in hexadecimal.
    secret: String,
}
impl Login {
    pub fn password(&self) -> Option<String> {
        let bytes: Option<Vec<u8>> = (0..self.secret.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(self.secret.get(i..i + 2)?, 16).ok())
            .collect();
        String::from_utf8(protect(&bytes?, false)?).ok()
    }
}

pub fn load() -> Vec<Login> {
    store::load(FILE).unwrap_or_default()
}
pub fn save(v: &[Login]) {
    if let Ok(b) = serde_json::to_vec(v) {
        store::write(FILE, &b);
    }
}
/// Adds the passwords of a CSV file made by a browser or a password manager.
/// Returns how many are new or different, or `None` if the file has no such columns.
pub fn import(v: &mut Vec<Login>, csv: &str) -> Option<usize> {
    let mut n = 0;
    for (url, user, password) in read_csv(csv)? {
        n += remember(v, &host(&url).to_lowercase(), &user, &password) as usize;
    }
    Some(n)
}
/// Adds or replaces a password. Returns whether something changed.
pub fn remember(v: &mut Vec<Login>, host: &str, user: &str, password: &str) -> bool {
    let old = v.iter().position(|l| l.host == host && l.user == user);
    if old.is_some_and(|i| v[i].password().as_deref() == Some(password)) {
        return false;
    }
    let Some(secret) = protect(password.as_bytes(), true) else { return false };
    let secret = secret.iter().map(|b| format!("{b:02x}")).collect();
    let login = Login { host: host.into(), user: user.into(), secret };
    match old {
        Some(i) => v[i] = login,
        None => v.push(login),
    }
    true
}
/// Takes over the passwords that earlier versions left in the engine, which must not run yet.
/// Returns `false` if one of them cannot be read, so that the engine keeps them all.
pub fn take_from_engine(v: &mut Vec<Login>) -> bool {
    let engine = store::profile_dir().join("engine/EBWebView");
    let file = engine.join("Default/Login Data");
    if !file.is_file() {
        return true;
    }
    let state = std::fs::read(engine.join("Local State")).ok();
    let state: serde_json::Value = state.and_then(|s| serde_json::from_slice(&s).ok()).unwrap_or_default();
    let key = state["os_crypt"]["encrypted_key"].as_str().and_then(|k| BASE64_STANDARD.decode(k).ok());
    let key = key.and_then(|k| protect(k.strip_prefix(b"DPAPI")?, false));
    let (mut complete, mut changed) = (true, false);
    let sql = "SELECT origin_url, username_value, password_value FROM logins WHERE blacklisted_by_user = 0";
    let read = Db::open(&file).and_then(|db| {
        db.each(sql, None, |row| {
            let (host, user, secret) = (host(&row.text(0)).to_lowercase(), row.text(1), row.blob(2));
            let password = decrypt(&secret, key.as_deref());
            match password.filter(|_| !host.is_empty()) {
                // What the user saved in Lys since is more recent.
                Some(_) if v.iter().any(|l| l.host == host && l.user == user) => {}
                Some(p) => changed |= remember(v, &host, &user, &p),
                None => complete = false,
            }
        })
    });
    if changed {
        save(v);
    }
    read.is_some() && complete
}
fn decrypt(secret: &[u8], key: Option<&[u8]>) -> Option<String> {
    let rest = secret.strip_prefix(b"v10")?;
    let (nonce, data) = rest.split_at_checked(12)?;
    String::from_utf8(crypto::aes_gcm(key?, nonce, data)?).ok()
}
/// Tells Lys that the sign-in worked, unless the page still asks for a password.
pub const SIGNED_IN: &str = "setTimeout(()=>{
    const asks=[...document.querySelectorAll('input[type=password]')].some(e=>e.getClientRects().length);
    if(!asks)chrome.webview.postMessage('nav-signed');
},600)";
/// Script that fills in the empty fields of a sign-in form, as long as the page is still on the same site.
pub fn fill_script(origin: &str, user: &str, password: &str) -> String {
    let data = serde_json::json!([origin, user, password]).to_string();
    format!("({})(...{data})", include_str!("../pages/login.js").trim())
}

/// Address, user name and password of each line.
fn read_csv(text: &str) -> Option<Vec<(String, String, String)>> {
    let mut rows = rows(text.trim_start_matches('\u{feff}')).into_iter();
    let names: Vec<_> = rows.next()?.into_iter().map(|n| n.trim().to_lowercase()).collect();
    let column = |known: &[&str]| known.iter().find_map(|k| names.iter().position(|n| n == k));
    let url = column(&["url", "login_uri", "website", "origin", "web site"])?;
    let user = column(&["username", "login_username", "user", "login", "login name"])?;
    let password = column(&["password", "login_password"])?;
    let get = |r: &[String], i: usize| r.get(i).cloned().unwrap_or_default();
    let found = rows.map(|r| (get(&r, url), get(&r, user), get(&r, password)));
    Some(found.filter(|x| x.0.starts_with("http") && !host(&x.0).is_empty() && !x.2.is_empty()).collect())
}
fn rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut c = text.chars().peekable();
    while let Some(x) = c.next() {
        match x {
            '"' if quoted && c.peek() == Some(&'"') => {
                cell.push('"');
                c.next();
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            x => cell.push(x),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_csv() {
        let csv = "\u{feff}name,url,username,password,note\r\nA,https://www.a.fr/x,me,\"p,\"\"1\"\"\",\r\n\
            B,android://x@app/,me,p,\r\nC,https://c.fr,you,two\nlines?,\n";
        let mut v = vec![];
        assert_eq!(import(&mut v, csv), Some(2));
        assert_eq!((v[0].host.as_str(), v[0].user.as_str()), ("a.fr", "me"));
        assert_eq!(v[0].password().as_deref(), Some("p,\"1\""));
        // The whole password in hex. Its first letters alone can come up by chance in the encrypted text.
        assert!(!v[0].secret.contains("702c223122"));
        assert_eq!(import(&mut v, csv), Some(0));
        assert_eq!(import(&mut v, "a,b\n1,2"), None);
    }
}
