//! The panel of the people who run Lys. Lys asks for a ticket with the account, and opens the page with it. The page
//! changes it for a pass at once, so an address left in a history opens nothing.
use crate::{Answer, App, Device, Failure, hash, limits::Visitor, random};
use axum::{
    Json,
    extract::{FromRequestParts, State},
    http::{header, request::Parts},
    response::IntoResponse,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const TICKET: Duration = Duration::from_secs(60);
const PASS: Duration = Duration::from_secs(12 * 3600);

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ticket,
    Pass,
}
/// Kept in memory: a restart of the server closes the panel.
#[derive(Default)]
pub struct Passes(Mutex<HashMap<Vec<u8>, (Kind, i64, Instant)>>);
impl Passes {
    fn give(&self, kind: Kind, device: i64) -> Key {
        let key = random::<32>();
        let end = Instant::now() + if kind == Kind::Ticket { TICKET } else { PASS };
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(hash(&key), (kind, device, end));
        Key { key: URL_SAFE_NO_PAD.encode(key) }
    }
    /// The device that a key was given to. A ticket works once.
    fn read(&self, kind: Kind, key: &str) -> Option<i64> {
        let key = hash(&URL_SAFE_NO_PAD.decode(key).ok()?);
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (_, device, _) = *all.get(&key).filter(|x| x.0 == kind && x.2 > Instant::now())?;
        if kind == Kind::Ticket {
            all.remove(&key);
        }
        Some(device)
    }
    pub fn forget_old(&self) {
        let now = Instant::now();
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, x| x.2 > now);
    }
}

#[derive(Serialize, Deserialize)]
pub struct Key {
    key: String,
}

/// The device must still be signed in, so ending a stolen session closes the panel too.
async fn check(app: &App, device: i64) -> Answer<()> {
    let admin: Option<bool> =
        sqlx::query_scalar("SELECT admin FROM accounts a JOIN devices d ON d.account = a.id WHERE d.id = $1")
            .bind(device)
            .fetch_optional(&app.db)
            .await?;
    // The same answer as an address that does not exist.
    if admin == Some(true) { Ok(()) } else { Err(Failure::MISSING) }
}
pub async fn ticket(State(app): State<App>, device: Device) -> Answer<Json<Key>> {
    check(&app, device.id).await?;
    Ok(Json(app.passes.give(Kind::Ticket, device.id)))
}
pub async fn enter(State(app): State<App>, from: Visitor, Json(q): Json<Key>) -> Answer<Json<Key>> {
    if !app.limits.allow(format!("admin {}", from.0), 30, 900) {
        return Err(Failure::TOO_MANY);
    }
    let device = app.passes.read(Kind::Ticket, &q.key).ok_or(Failure::SIGNED_OUT)?;
    check(&app, device).await?;
    Ok(Json(app.passes.give(Kind::Pass, device)))
}

/// Someone whose account still has the right to look.
pub struct Admin;
impl FromRequestParts<App> for Admin {
    type Rejection = Failure;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Answer<Self> {
        let value = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        let key = value.and_then(|v| v.strip_prefix("Bearer ")).ok_or(Failure::SIGNED_OUT)?;
        let device = app.passes.read(Kind::Pass, key).ok_or(Failure::SIGNED_OUT)?;
        check(app, device).await?;
        Ok(Admin)
    }
}

/// Only totals: no name, and nothing about one account.
#[derive(Serialize, sqlx::FromRow)]
pub struct Totals {
    accounts: i64,
    accounts_week: i64,
    devices: i64,
    devices_day: i64,
    devices_week: i64,
    shares: i64,
    /// Encrypted data of every account, and size of the whole database.
    bytes: i64,
    database: i64,
    counted: i64,
    counted_day: i64,
    counted_week: i64,
    counted_month: i64,
}
#[derive(Serialize, sqlx::FromRow)]
pub struct Day {
    day: String,
    computers: i64,
    new: i64,
    accounts: i64,
}
#[derive(Serialize, sqlx::FromRow)]
pub struct Part {
    kind: String,
    value: String,
    total: i64,
}
#[derive(Serialize)]
pub struct Numbers {
    totals: Totals,
    /// The last 90 days, the oldest first.
    days: Vec<Day>,
    /// What computers used in the last 7 days.
    parts: Vec<Part>,
}
pub async fn numbers(State(app): State<App>, _: Admin) -> Answer<Json<Numbers>> {
    let totals = sqlx::query_as(
        "WITH t AS (SELECT (now() AT TIME ZONE 'UTC')::date AS today),
              c AS (SELECT * FROM counts, t WHERE value = '')
         SELECT (SELECT count(*) FROM accounts) AS accounts,
                (SELECT count(*) FROM accounts WHERE created > now() - interval '7 days') AS accounts_week,
                (SELECT count(*) FROM devices) AS devices,
                (SELECT count(*) FROM devices WHERE seen > now() - interval '1 day') AS devices_day,
                (SELECT count(*) FROM devices WHERE seen > now() - interval '7 days') AS devices_week,
                (SELECT count(*) FROM shares WHERE expires > now()) AS shares,
                (SELECT coalesce(sum(bytes), 0)::bigint FROM accounts) AS bytes,
                pg_database_size(current_database()) AS database,
                (SELECT coalesce(sum(total), 0)::bigint FROM c WHERE kind = 'new') AS counted,
                (SELECT coalesce(sum(total), 0)::bigint FROM c WHERE kind = 'day' AND day = today) AS counted_day,
                (SELECT coalesce(sum(total), 0)::bigint FROM c
                 WHERE kind = 'week' AND day >= date_trunc('week', today)::date) AS counted_week,
                (SELECT coalesce(sum(total), 0)::bigint FROM c
                 WHERE kind = 'month' AND day >= date_trunc('month', today)::date) AS counted_month",
    )
    .fetch_one(&app.db)
    .await?;
    let days = sqlx::query_as(
        "WITH d AS (SELECT (now() AT TIME ZONE 'UTC')::date - i AS day FROM generate_series(0, 89) AS i)
         SELECT to_char(day, 'YYYY-MM-DD') AS day,
                coalesce((SELECT total FROM counts c WHERE c.day = d.day AND kind = 'day' AND value = ''), 0) AS computers,
                coalesce((SELECT total FROM counts c WHERE c.day = d.day AND kind = 'new' AND value = ''), 0) AS new,
                (SELECT count(*) FROM accounts WHERE (created AT TIME ZONE 'UTC')::date = d.day) AS accounts
         FROM d ORDER BY d.day",
    )
    .fetch_all(&app.db)
    .await?;
    let parts = sqlx::query_as(
        "SELECT kind, value, sum(total)::bigint AS total FROM counts
         WHERE value <> '' AND day > (now() AT TIME ZONE 'UTC')::date - 7
         GROUP BY kind, value ORDER BY total DESC, value",
    )
    .fetch_all(&app.db)
    .await?;
    Ok(Json(Numbers { totals, days, parts }))
}

/// The page is the same for everyone, and shows nothing without a pass. The downloads come from GitHub.
pub async fn page() -> impl IntoResponse {
    let rules = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; \
                 connect-src 'self' https://api.github.com; base-uri 'none'; form-action 'none'; \
                 frame-ancestors 'none'";
    let headers = [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CONTENT_SECURITY_POLICY, rules)];
    (headers, include_str!("../web/admin.html"))
}
pub async fn script() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/admin.js"))
}
