//! Runs the real routes on a real database, the one of `LYS_TEST_DATABASE`.
use crate::{App, Bytes, limits::Limits, router};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct Server(SocketAddr, sqlx::PgPool);
impl Server {
    async fn start() -> Option<Self> {
        let Ok(url) = std::env::var("LYS_TEST_DATABASE") else {
            eprintln!("LYS_TEST_DATABASE is not set, so this test did nothing");
            return None;
        };
        let db = sqlx::PgPool::connect(&url).await.expect("no database");
        sqlx::migrate!().run(&db).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = router(App { db: db.clone(), limits: Arc::new(Limits::new(false)), passes: Arc::default() });
        tokio::spawn(async move { axum::serve(listener, app).await });
        Some(Server(address, db))
    }
    async fn ask(&self, method: &str, path: &str, token: &str, body: Value) -> (u16, Value) {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let mut s = TcpStream::connect(self.0).await.unwrap();
        let head = format!(
            "{method} {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\nauthorization: Bearer {token}\r\n\
             content-type: application/json\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        s.write_all((head + &body).as_bytes()).await.unwrap();
        let mut text = String::new();
        s.read_to_string(&mut text).await.unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), serde_json::from_str(body).unwrap_or(Value::Null))
    }
    async fn fine(&self, method: &str, path: &str, token: &str, body: Value) -> Value {
        let (status, v) = self.ask(method, path, token, body).await;
        assert_eq!(status, 200, "{path}: {v}");
        v
    }
}
fn bytes(n: u8, size: usize) -> Value {
    json!(Bytes(vec![n; size]))
}
fn new_name() -> String {
    format!("t{:x}", u64::from_le_bytes(crate::random()))
}
fn account(name: &str) -> Value {
    json!({ "name": name, "salt": bytes(1, 16), "auth": bytes(2, 32), "key": bytes(3, 60),
            "recovery": bytes(4, 32), "recovery_key": bytes(5, 60) })
}
fn token(v: &Value) -> String {
    v["token"].as_str().unwrap().into()
}

#[tokio::test]
async fn opens_and_closes_accounts() {
    let Some(s) = Server::start().await else { return };
    let name = new_name();
    let first = token(&s.fine("POST", "/v1/accounts", "", account(&name)).await);
    assert_eq!(s.ask("POST", "/v1/accounts", "", account(&name.to_uppercase())).await.0, 409);
    assert_eq!(s.fine("POST", "/v1/salt", "", json!({ "name": name })).await["salt"], bytes(1, 16));
    let wrong = json!({ "name": name, "auth": bytes(9, 32) });
    assert_eq!(s.ask("POST", "/v1/sessions", "", wrong).await.0, 403);
    let second = s.fine("POST", "/v1/sessions", "", json!({ "name": name, "auth": bytes(2, 32) })).await;
    assert_eq!(second["key"], bytes(3, 60));
    let second = token(&second);

    let devices = s.fine("GET", "/v1/devices", &first, Value::Null).await;
    assert_eq!((&devices[0]["current"], &devices[1]["current"]), (&json!(true), &json!(false)));

    // A new password ends the other session and replaces the key.
    let mut change = json!({ "old": bytes(9, 32), "salt": bytes(6, 16), "auth": bytes(7, 32), "key": bytes(8, 60) });
    assert_eq!(s.ask("POST", "/v1/password", &first, change.clone()).await.0, 403);
    change["old"] = bytes(2, 32);
    s.fine("POST", "/v1/password", &first, change).await;
    assert_eq!(s.ask("GET", "/v1/devices", &second, Value::Null).await.0, 401);

    // So does the recovery key, for everyone.
    assert_eq!(s.ask("POST", "/v1/recovery", "", json!({ "name": name, "recovery": bytes(1, 32) })).await.0, 403);
    let found = s.fine("POST", "/v1/recovery", "", json!({ "name": name, "recovery": bytes(4, 32) })).await;
    assert_eq!(found["recovery_key"], bytes(5, 60));
    let reset = json!({ "name": name, "recovery": bytes(4, 32), "salt": bytes(1, 16), "auth": bytes(2, 32),
                        "key": bytes(3, 60) });
    s.fine("POST", "/v1/reset", "", reset).await;
    assert_eq!(s.ask("GET", "/v1/devices", &first, Value::Null).await.0, 401);

    let last = s.fine("POST", "/v1/sessions", "", json!({ "name": name, "auth": bytes(2, 32) })).await;
    assert_eq!(s.ask("POST", "/v1/accounts/delete", &token(&last), json!({ "auth": bytes(9, 32) })).await.0, 403);
    s.fine("POST", "/v1/accounts/delete", &token(&last), json!({ "auth": bytes(2, 32) })).await;
    assert_eq!(s.ask("POST", "/v1/salt", "", json!({ "name": name })).await.0, 403);
}

#[tokio::test]
async fn keeps_changes_in_order() {
    let Some(s) = Server::start().await else { return };
    let name = new_name();
    let a = token(&s.fine("POST", "/v1/accounts", "", account(&name)).await);
    let b = s.fine("POST", "/v1/sessions", "", json!({ "name": name, "auth": bytes(2, 32) })).await;
    let (b_id, b) = (b["device"].clone(), token(&b));
    let item = |id: u8, base: i64, data: Value| json!({ "id": bytes(id, 16), "base": base, "data": data });

    let sent =
        json!({ "since": 0, "items": [item(1, 0, bytes(1, 9)), item(2, 0, bytes(2, 9)), item(1, 0, bytes(3, 9))] });
    let r = s.fine("POST", "/v1/sync", &a, sent).await;
    assert_eq!((r["saved"].clone(), r["since"].clone()), (json!([1, 2, null]), json!(2)));
    assert_eq!(r["items"], json!([]));

    let r = s.fine("POST", "/v1/sync", &b, json!({ "since": 0 })).await;
    assert_eq!(
        r["items"],
        json!([{ "id": bytes(1, 16), "seq": 1, "data": bytes(1, 9) },
                                  { "id": bytes(2, 16), "seq": 2, "data": bytes(2, 9) }])
    );
    // Both change the same item, and only the first one is kept.
    s.fine("POST", "/v1/sync", &b, json!({ "since": 2, "items": [item(1, 1, bytes(4, 9))] })).await;
    let late = json!({ "since": 2, "items": [item(1, 1, bytes(5, 9)), item(2, 2, Value::Null)] });
    let r = s.fine("POST", "/v1/sync", &a, late).await;
    assert_eq!(r["saved"], json!([null, 4]));
    assert_eq!(r["items"], json!([{ "id": bytes(1, 16), "seq": 3, "data": bytes(4, 9) }]));
    let r = s.fine("POST", "/v1/sync", &b, json!({ "since": 3 })).await;
    assert_eq!(r["items"], json!([{ "id": bytes(2, 16), "seq": 4, "data": null }]));

    // What was deleted can come back.
    let again = json!({ "since": 4, "items": [item(2, 0, bytes(8, 9))] });
    assert_eq!(s.fine("POST", "/v1/sync", &a, again).await["saved"], json!([5]));

    // A message waits until it is read.
    s.fine("POST", &format!("/v1/devices/{b_id}/messages"), &a, json!({ "data": bytes(6, 20) })).await;
    let r = s.fine("POST", "/v1/sync", &b, json!({ "since": 5 })).await;
    assert_eq!(r["messages"][0]["data"], bytes(6, 20));
    let r = s.fine("POST", "/v1/sync", &b, json!({ "since": 5, "read": [r["messages"][0]["id"]] })).await;
    assert_eq!(r["messages"], json!([]));

    // Nobody else can read or write any of it.
    let other = token(&s.fine("POST", "/v1/accounts", "", account(&new_name())).await);
    assert_eq!(s.fine("POST", "/v1/sync", &other, json!({ "since": 0 })).await["items"], json!([]));
    let message = json!({ "data": bytes(6, 20) });
    assert_eq!(s.ask("POST", &format!("/v1/devices/{b_id}/messages"), &other, message).await.0, 404);
    s.fine("DELETE", &format!("/v1/devices/{b_id}"), &other, Value::Null).await;
    s.fine("POST", "/v1/sync", &b, json!({ "since": 4 })).await;
    assert_eq!(s.ask("POST", "/v1/sync", "AAAA", json!({ "since": 0 })).await.0, 401);
}

#[tokio::test]
async fn sends_long_lists_in_parts() {
    let Some(s) = Server::start().await else { return };
    let a = token(&s.fine("POST", "/v1/accounts", "", account(&new_name())).await);
    for part in 0..3u16 {
        let items: Vec<_> = (0..700u16)
            .map(|i| {
                let mut id = vec![0; 16];
                id[..4].copy_from_slice(&[part.to_le_bytes(), i.to_le_bytes()].concat());
                json!({ "id": Bytes(id), "base": 0, "data": bytes(1, 50) })
            })
            .collect();
        s.fine("POST", "/v1/sync", &a, json!({ "since": part * 700, "items": items })).await;
    }
    let (mut since, mut n, mut more) = (json!(0), 0, true);
    while more {
        let r = s.fine("POST", "/v1/sync", &a, json!({ "since": since })).await;
        n += r["items"].as_array().unwrap().len();
        (since, more) = (r["since"].clone(), r["more"].as_bool().unwrap());
    }
    assert_eq!((n, since), (2100, json!(2100)));
}

#[tokio::test]
async fn shares_links() {
    let Some(s) = Server::start().await else { return };
    let a = token(&s.fine("POST", "/v1/accounts", "", account(&new_name())).await);
    let new = json!({ "data": bytes(1, 99), "label": bytes(2, 40), "days": 7 });
    assert_eq!(s.ask("POST", "/v1/shares", "", new.clone()).await.0, 401);
    let id = s.fine("POST", "/v1/shares", &a, new).await["id"].as_str().unwrap().to_string();
    assert_eq!(s.fine("GET", &format!("/v1/shares/{id}"), "", Value::Null).await["data"], bytes(1, 99));
    assert_eq!(s.fine("GET", "/v1/shares", &a, Value::Null).await[0]["label"], bytes(2, 40));
    assert_eq!(s.ask("GET", &format!("/s/{id}"), "", Value::Null).await.0, 200);
    s.fine("DELETE", &format!("/v1/shares/{id}"), &a, Value::Null).await;
    assert_eq!(s.ask("GET", &format!("/v1/shares/{id}"), "", Value::Null).await.0, 404);
}

#[tokio::test]
async fn counts_computers_for_the_admins() {
    let Some(s) = Server::start().await else { return };
    let name = new_name();
    let a = token(&s.fine("POST", "/v1/accounts", "", account(&name)).await);
    // Anyone else gets the answer of an address that does not exist.
    assert_eq!(s.ask("POST", "/v1/admin/ticket", &a, Value::Null).await.0, 404);
    assert_eq!(s.ask("POST", "/v1/admin/ticket", "", Value::Null).await.0, 401);
    assert_eq!(s.ask("GET", "/v1/admin/numbers", &a, Value::Null).await.0, 401);
    assert!(s.fine("GET", "/v1/devices", &a, Value::Null).await[0].get("admin").is_none());

    let right = "UPDATE accounts SET admin = $2 WHERE name = $1";
    sqlx::query(right).bind(&name).bind(true).execute(&s.1).await.unwrap();
    assert_eq!(s.fine("GET", "/v1/devices", &a, Value::Null).await[0]["admin"], json!(true));
    let ticket = s.fine("POST", "/v1/admin/ticket", &a, Value::Null).await;
    // A ticket is not a pass, and works once.
    assert_eq!(s.ask("GET", "/v1/admin/numbers", ticket["key"].as_str().unwrap(), Value::Null).await.0, 401);
    let pass = s.fine("POST", "/v1/admin/pass", "", ticket.clone()).await["key"].as_str().unwrap().to_string();
    assert_eq!(s.ask("POST", "/v1/admin/pass", "", ticket).await.0, 401);

    let before = s.fine("GET", "/v1/admin/numbers", &pass, Value::Null).await;
    let visit = |new: bool| json!({ "version": "9.8.7", "windows": "11", "language": "fr", "new": new, "week": new, "month": new });
    s.fine("POST", "/v1/count", "", visit(true)).await;
    s.fine("POST", "/v1/count", "", visit(false)).await;
    for (key, value) in [("version", "a.b.c"), ("windows", "12"), ("language", "xx")] {
        let mut wrong = visit(true);
        wrong[key] = json!(value);
        assert_eq!(s.ask("POST", "/v1/count", "", wrong).await.0, 400);
    }
    let mut linux = visit(false);
    linux["windows"] = json!("linux");
    s.fine("POST", "/v1/count", "", linux).await;
    let after = s.fine("GET", "/v1/admin/numbers", &pass, Value::Null).await;
    let more = |key: &str| after["totals"][key].as_i64().unwrap() - before["totals"][key].as_i64().unwrap();
    assert_eq!(["counted", "counted_day", "counted_week", "counted_month"].map(more), [1, 3, 1, 1]);
    let days = after["days"].as_array().unwrap();
    assert_eq!((days.len(), &days[89]["computers"]), (90, &after["totals"]["counted_day"]));
    for value in ["9.8.7", "11", "linux"] {
        assert!(after["parts"].as_array().unwrap().iter().any(|x| x["value"] == value), "{value}");
    }

    // Losing the right closes the panel at once.
    sqlx::query(right).bind(&name).bind(false).execute(&s.1).await.unwrap();
    assert_eq!(s.ask("GET", "/v1/admin/numbers", &pass, Value::Null).await.0, 404);
}
