//! Accounts and their devices. The server never sees a password, only a key that the browser makes from it.
use crate::{Answer, App, Bytes, Device, Failure, hash, limits::Visitor, random};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

/// More than anyone uses. The one that was away for the longest time makes room.
const MAX_DEVICES: i64 = 30;

fn clean_name(name: &str) -> Answer<String> {
    let name = name.trim().to_lowercase();
    let is_fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c);
    if (3..=32).contains(&name.len()) && name.chars().all(is_fine) { Ok(name) } else { Err(Failure::INVALID) }
}
/// Hashes are compared, so the time it takes says nothing about the key.
fn is_same(key: &Bytes, known: &[u8]) -> bool {
    hash(&key.0) == known
}
fn limit_place(app: &App, from: &Visitor) -> Answer<()> {
    if app.limits.allow(format!("from {}", from.0), 60, 900) { Ok(()) } else { Err(Failure::TOO_MANY) }
}
/// Few enough tries to make guessing useless, for one account and from one place. A try that is refused to a place
/// does not count for the account, so one place alone cannot keep its owner out.
fn limit_tries(app: &App, name: &str, from: &Visitor) -> Answer<()> {
    limit_place(app, from)?;
    let fine = app.limits.allow(format!("name {name} {}", from.0), 20, 900)
        && app.limits.allow(format!("name {name}"), 60, 900);
    if fine { Ok(()) } else { Err(Failure::TOO_MANY) }
}
async fn new_device(db: &mut PgConnection, account: i64) -> Answer<(i64, Bytes)> {
    let token = random::<32>();
    sqlx::query(
        "DELETE FROM devices WHERE id IN (SELECT id FROM devices WHERE account = $1 ORDER BY seen DESC OFFSET $2)",
    )
    .bind(account)
    .bind(MAX_DEVICES - 1)
    .execute(&mut *db)
    .await?;
    let id = sqlx::query_scalar("INSERT INTO devices (account, token) VALUES ($1, $2) RETURNING id")
        .bind(account)
        .bind(hash(&token))
        .fetch_one(db)
        .await?;
    Ok((id, Bytes(token.into())))
}

#[derive(Deserialize)]
pub struct Name {
    name: String,
}
#[derive(Serialize)]
pub struct Salt {
    salt: Bytes,
}
pub async fn salt(State(app): State<App>, from: Visitor, Json(q): Json<Name>) -> Answer<Json<Salt>> {
    let name = clean_name(&q.name)?;
    limit_place(&app, &from)?;
    let salt: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT salt FROM accounts WHERE name = $1").bind(name).fetch_optional(&app.db).await?;
    Ok(Json(Salt { salt: Bytes(salt.ok_or(Failure::REFUSED)?) }))
}

#[derive(Deserialize)]
pub struct NewAccount {
    name: String,
    salt: Bytes,
    auth: Bytes,
    key: Bytes,
    recovery: Bytes,
    recovery_key: Bytes,
}
#[derive(Serialize)]
pub struct Session {
    device: i64,
    token: Bytes,
    /// Only when signing in: whoever creates the account already has its key.
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<Bytes>,
}
pub async fn create(State(app): State<App>, from: Visitor, Json(q): Json<NewAccount>) -> Answer<Json<Session>> {
    let name = clean_name(&q.name)?;
    if !app.limits.allow(format!("new {}", from.0), 20, 86400) {
        return Err(Failure::TOO_MANY);
    }
    let mut t = app.db.begin().await?;
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO accounts (name, salt, auth, key, recovery, recovery_key) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (name) DO NOTHING RETURNING id",
    )
    .bind(name)
    .bind(q.salt.check(16..=32)?)
    .bind(hash(q.auth.check(32..=32)?))
    .bind(q.key.check(32..=128)?)
    .bind(hash(q.recovery.check(32..=32)?))
    .bind(q.recovery_key.check(32..=128)?)
    .fetch_optional(&mut *t)
    .await?;
    let (device, token) = new_device(&mut t, id.ok_or(Failure::NAME_TAKEN)?).await?;
    t.commit().await?;
    Ok(Json(Session { device, token, key: None }))
}

#[derive(Deserialize)]
pub struct SignIn {
    name: String,
    auth: Bytes,
}
pub async fn sign_in(State(app): State<App>, from: Visitor, Json(q): Json<SignIn>) -> Answer<Json<Session>> {
    let name = clean_name(&q.name)?;
    limit_tries(&app, &name, &from)?;
    let mut t = app.db.begin().await?;
    // Waits for a change of password, which would not see the new device and leave it open.
    let found: Option<(i64, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT id, auth, key FROM accounts WHERE name = $1 FOR SHARE")
            .bind(name)
            .fetch_optional(&mut *t)
            .await?;
    let (id, _, key) = found.filter(|x| is_same(&q.auth, &x.1)).ok_or(Failure::REFUSED)?;
    let (device, token) = new_device(&mut t, id).await?;
    t.commit().await?;
    Ok(Json(Session { device, token, key: Some(Bytes(key)) }))
}
pub async fn sign_out(State(app): State<App>, device: Device) -> Answer<()> {
    sqlx::query("DELETE FROM devices WHERE id = $1").bind(device.id).execute(&app.db).await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct Recovery {
    name: String,
    recovery: Bytes,
}
#[derive(Serialize)]
pub struct Recovered {
    recovery_key: Bytes,
}
/// Account that this recovery key opens, with the key of its data.
async fn find_recovery(app: &App, from: &Visitor, q: &Recovery) -> Answer<(i64, Vec<u8>)> {
    let name = clean_name(&q.name)?;
    limit_tries(app, &name, from)?;
    let found: Option<(i64, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT id, recovery, recovery_key FROM accounts WHERE name = $1")
            .bind(name)
            .fetch_optional(&app.db)
            .await?;
    found.filter(|x| is_same(&q.recovery, &x.1)).map(|x| (x.0, x.2)).ok_or(Failure::REFUSED)
}
pub async fn recover(State(app): State<App>, from: Visitor, Json(q): Json<Recovery>) -> Answer<Json<Recovered>> {
    Ok(Json(Recovered { recovery_key: Bytes(find_recovery(&app, &from, &q).await?.1) }))
}

#[derive(Deserialize)]
pub struct NewPassword {
    salt: Bytes,
    auth: Bytes,
    key: Bytes,
}
/// Changes the password and ends the other sessions, since somebody else may know the old one. `proof` is the key
/// that was checked, which another request may have changed meanwhile.
async fn set_password(app: &App, account: i64, kept: i64, proof: &Bytes, p: &NewPassword) -> Answer<()> {
    let mut t = app.db.begin().await?;
    let done = sqlx::query(
        "UPDATE accounts SET salt = $2, auth = $3, key = $4 WHERE id = $1 AND (auth = $5 OR recovery = $5)",
    )
    .bind(account)
    .bind(p.salt.check(16..=32)?)
    .bind(hash(p.auth.check(32..=32)?))
    .bind(p.key.check(32..=128)?)
    .bind(hash(&proof.0))
    .execute(&mut *t)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Failure::REFUSED);
    }
    sqlx::query("DELETE FROM devices WHERE account = $1 AND id <> $2")
        .bind(account)
        .bind(kept)
        .execute(&mut *t)
        .await?;
    t.commit().await?;
    Ok(())
}
#[derive(Deserialize)]
pub struct Reset {
    #[serde(flatten)]
    who: Recovery,
    #[serde(flatten)]
    password: NewPassword,
}
pub async fn reset(State(app): State<App>, from: Visitor, Json(q): Json<Reset>) -> Answer<()> {
    let (id, _) = find_recovery(&app, &from, &q.who).await?;
    set_password(&app, id, 0, &q.who.recovery, &q.password).await
}
#[derive(Deserialize)]
pub struct Change {
    old: Bytes,
    #[serde(flatten)]
    password: NewPassword,
}
/// A stolen session is not enough for what cannot be undone, and cannot use the tries of the other devices.
async fn check_password(app: &App, device: &Device, auth: &Bytes) -> Answer<()> {
    if !app.limits.allow(format!("password {}", device.id), 10, 900) {
        return Err(Failure::TOO_MANY);
    }
    let known: Vec<u8> =
        sqlx::query_scalar("SELECT auth FROM accounts WHERE id = $1").bind(device.account).fetch_one(&app.db).await?;
    if is_same(auth, &known) { Ok(()) } else { Err(Failure::REFUSED) }
}
pub async fn change_password(State(app): State<App>, device: Device, Json(q): Json<Change>) -> Answer<()> {
    check_password(&app, &device, &q.old).await?;
    set_password(&app, device.account, device.id, &q.old, &q.password).await
}
#[derive(Deserialize)]
pub struct Confirmation {
    auth: Bytes,
}
pub async fn remove(State(app): State<App>, device: Device, Json(q): Json<Confirmation>) -> Answer<()> {
    check_password(&app, &device, &q.auth).await?;
    let done = sqlx::query("DELETE FROM accounts WHERE id = $1 AND auth = $2")
        .bind(device.account)
        .bind(hash(&q.auth.0))
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 1 { Ok(()) } else { Err(Failure::REFUSED) }
}

#[derive(Serialize, sqlx::FromRow)]
pub struct DeviceLine {
    id: i64,
    /// In seconds since the Unix epoch.
    seen: i64,
    current: bool,
    /// Only written on the device that asks, when its account can open the panel.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    admin: bool,
}
pub async fn devices(State(app): State<App>, device: Device) -> Answer<Json<Vec<DeviceLine>>> {
    let v = sqlx::query_as(
        "SELECT d.id, extract(epoch FROM seen)::bigint AS seen, d.id = $2 AS current, d.id = $2 AND admin AS admin
         FROM devices d JOIN accounts a ON a.id = account WHERE account = $1 ORDER BY d.id",
    )
    .bind(device.account)
    .bind(device.id)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(v))
}
pub async fn remove_device(State(app): State<App>, device: Device, Path(id): Path<i64>) -> Answer<()> {
    sqlx::query("DELETE FROM devices WHERE id = $1 AND account = $2")
        .bind(id)
        .bind(device.account)
        .execute(&app.db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleans_names() {
        assert_eq!(clean_name(" Lili.Fleur ").unwrap(), "lili.fleur");
        for name in ["", "ab", "a b c", "lys@mail", "\u{e9}t\u{e9}s", &"a".repeat(33)] {
            assert!(clean_name(name).is_err(), "{name}");
        }
    }
}
