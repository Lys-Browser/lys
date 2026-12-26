//! Encrypted items, each with the number of its last change. A device asks for what changed since the last number
//! it saw, and sends its own changes with the number of the version they were made on.
use crate::{Answer, App, Bytes, Device, Failure};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const MAX_REQUEST: usize = 8 << 20;
const MAX_ITEM: usize = 1 << 20;
/// Room of one account.
const MAX_BYTES: i64 = 100 << 20;
/// Even deleted or tiny items take room in the database. Years of browsing stay far below.
const MAX_ROWS: i64 = 500_000;
const MAX_ITEMS: usize = 1000;
/// Items and bytes of one answer. The browser asks again for the rest.
const PAGE: i64 = 1000;
const PAGE_BYTES: usize = 4 << 20;
const MAX_MESSAGE: usize = 16 << 10;
const MAX_MESSAGES: i64 = 100;

#[derive(Deserialize)]
pub struct Request {
    since: i64,
    #[serde(default)]
    items: Vec<Change>,
    /// Messages that the device has shown.
    #[serde(default)]
    read: Vec<i64>,
}
#[derive(Deserialize)]
pub struct Change {
    id: Bytes,
    /// Number of the version that was changed, zero for a new item or one that was deleted.
    base: i64,
    /// Nothing to delete it.
    data: Option<Bytes>,
}
#[derive(Serialize, Default)]
pub struct Reply {
    /// Number to ask from the next time.
    since: i64,
    more: bool,
    items: Vec<Item>,
    /// New number of each change, in the order they came. Nothing for a change made on an old version, whose new
    /// one is in `items`.
    saved: Vec<Option<i64>>,
    messages: Vec<Message>,
}
#[derive(Serialize)]
struct Item {
    id: Bytes,
    seq: i64,
    data: Option<Bytes>,
}
#[derive(Serialize)]
struct Message {
    id: i64,
    data: Bytes,
}

pub async fn sync(State(app): State<App>, device: Device, Json(q): Json<Request>) -> Answer<Json<Reply>> {
    if q.items.len() > MAX_ITEMS || q.read.len() > MAX_ITEMS {
        return Err(Failure::INVALID);
    }
    for x in &q.items {
        x.id.check(16..=16)?;
        if let Some(d) = &x.data {
            d.check(1..=MAX_ITEM)?;
        }
    }
    let mut reply = Reply { since: q.since, ..Default::default() };
    if !q.items.is_empty() {
        reply.saved = save(&app, device.account, &q.items).await?;
    }
    if !q.read.is_empty() {
        sqlx::query("DELETE FROM messages WHERE device = $1 AND id = ANY($2)")
            .bind(device.id)
            .bind(&q.read)
            .execute(&app.db)
            .await?;
    }

    // The database stops at the first item that is too much, so a whole account never comes into memory.
    let rows: Vec<(Vec<u8>, i64, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT id, seq, data FROM (
             SELECT *, sum(coalesce(length(data), 0)) OVER (ORDER BY seq) - coalesce(length(data), 0) AS before
             FROM (SELECT id, seq, data FROM items WHERE account = $1 AND seq > $2 ORDER BY seq LIMIT $3) AS page
         ) AS sizes WHERE before <= $4 ORDER BY seq",
    )
    .bind(device.account)
    .bind(q.since)
    .bind(PAGE)
    .bind(PAGE_BYTES as i64)
    .fetch_all(&app.db)
    .await?;
    reply.more = rows.len() as i64 == PAGE;
    let mut size = 0;
    for (id, seq, data) in rows {
        size += data.as_ref().map_or(0, Vec::len);
        if size > PAGE_BYTES && reply.since > q.since {
            reply.more = true;
            break;
        }
        reply.since = seq;
        // What the device has just sent does not come back.
        if !reply.saved.contains(&Some(seq)) {
            reply.items.push(Item { id: Bytes(id), seq, data: data.map(Bytes) });
        }
    }
    let messages: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT id, data FROM messages WHERE device = $1 ORDER BY id LIMIT $2")
            .bind(device.id)
            .bind(MAX_MESSAGES)
            .fetch_all(&app.db)
            .await?;
    reply.messages = messages.into_iter().map(|(id, data)| Message { id, data: Bytes(data) }).collect();
    Ok(Json(reply))
}

async fn save(app: &App, account: i64, items: &[Change]) -> Answer<Vec<Option<i64>>> {
    let mut t = app.db.begin().await?;
    // The row of the account stays locked until the end, so the numbers follow the order in which changes show.
    let (mut seq, before): (i64, i64) = sqlx::query_as("SELECT seq, bytes FROM accounts WHERE id = $1 FOR UPDATE")
        .bind(account)
        .fetch_one(&mut *t)
        .await?;
    let ids: Vec<&[u8]> = items.iter().map(|x| x.id.0.as_slice()).collect();
    let known: Vec<(Vec<u8>, i64, i64)> = sqlx::query_as(
        "SELECT id, CASE WHEN data IS NULL THEN 0 ELSE seq END, coalesce(length(data), 0)::bigint
         FROM items WHERE account = $1 AND id = ANY($2)",
    )
    .bind(account)
    .bind(&ids)
    .fetch_all(&mut *t)
    .await?;
    let mut known: HashMap<&[u8], (i64, i64)> = known.iter().map(|x| (x.0.as_slice(), (x.1, x.2))).collect();

    let (mut bytes, mut added) = (before, 0);
    let (mut saved, mut new_ids, mut seqs, mut data) = (vec![], vec![], vec![], vec![]);
    for x in items {
        let (last, size) = known.get(x.id.0.as_slice()).copied().unwrap_or_default();
        // Another device has changed it since. The same item cannot come twice in one request either.
        if last != x.base || new_ids.contains(&x.id.0.as_slice()) {
            saved.push(None);
            continue;
        }
        seq += 1;
        let new = x.data.as_ref().map(|d| d.0.as_slice());
        let new_size = new.map_or(0, <[u8]>::len) as i64;
        bytes += new_size - size;
        added += i64::from(known.insert(&x.id.0, (seq, new_size)).is_none());
        new_ids.push(x.id.0.as_slice());
        seqs.push(seq);
        data.push(new);
        saved.push(Some(seq));
    }
    if bytes > MAX_BYTES && bytes > before {
        return Err(Failure::FULL);
    }
    // There are never more rows than changes, so most accounts are never counted.
    if added > 0 && seq > MAX_ROWS {
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE account = $1")
            .bind(account)
            .fetch_one(&mut *t)
            .await?;
        if rows + added > MAX_ROWS {
            return Err(Failure::FULL);
        }
    }
    if !new_ids.is_empty() {
        sqlx::query(
            "INSERT INTO items (account, id, seq, data)
             SELECT $1, * FROM unnest($2::bytea[], $3::bigint[], $4::bytea[])
             ON CONFLICT (account, id) DO UPDATE SET seq = excluded.seq, data = excluded.data, changed = now()",
        )
        .bind(account)
        .bind(&new_ids)
        .bind(&seqs)
        .bind(&data)
        .execute(&mut *t)
        .await?;
        sqlx::query("UPDATE accounts SET seq = $2, bytes = $3 WHERE id = $1")
            .bind(account)
            .bind(seq)
            .bind(bytes)
            .execute(&mut *t)
            .await?;
    }
    t.commit().await?;
    Ok(saved)
}

#[derive(Deserialize)]
pub struct Sent {
    data: Bytes,
}
/// Leaves a message for another device of the same account.
pub async fn send(State(app): State<App>, device: Device, Path(id): Path<i64>, Json(q): Json<Sent>) -> Answer<()> {
    let sent = sqlx::query(
        "INSERT INTO messages (device, data) SELECT id, $3 FROM devices WHERE id = $1 AND account = $2
         AND (SELECT count(*) FROM messages WHERE device = $1) < $4",
    )
    .bind(id)
    .bind(device.account)
    .bind(q.data.check(1..=MAX_MESSAGE)?)
    .bind(MAX_MESSAGES)
    .execute(&app.db)
    .await?;
    if sent.rows_affected() == 1 { Ok(()) } else { Err(Failure::MISSING) }
}
