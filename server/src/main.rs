//! The server of Lys: accounts, synchronization, tabs sent to a device and shared links.
//! Everything that comes from the browser is encrypted before it leaves the computer.
mod accounts;
mod admin;
mod counts;
mod limits;
mod shares;
mod sync;
#[cfg(test)]
mod tests;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, State},
    http::{HeaderName, HeaderValue, StatusCode, header, request::Parts},
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use limits::Limits;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{net::SocketAddr, sync::Arc, time::Duration};

#[derive(Clone)]
pub struct App {
    pub db: PgPool,
    pub limits: Arc<Limits>,
    pub passes: Arc<admin::Passes>,
}

/// What went wrong, by a name that the browser translates.
#[derive(Debug)]
pub struct Failure(StatusCode, &'static str);
pub type Answer<T> = Result<T, Failure>;
impl Failure {
    pub const INVALID: Failure = Failure(StatusCode::BAD_REQUEST, "invalid");
    pub const REFUSED: Failure = Failure(StatusCode::FORBIDDEN, "refused");
    pub const SIGNED_OUT: Failure = Failure(StatusCode::UNAUTHORIZED, "signed_out");
    pub const NAME_TAKEN: Failure = Failure(StatusCode::CONFLICT, "name_taken");
    pub const MISSING: Failure = Failure(StatusCode::NOT_FOUND, "missing");
    pub const FULL: Failure = Failure(StatusCode::INSUFFICIENT_STORAGE, "full");
    pub const TOO_MANY: Failure = Failure(StatusCode::TOO_MANY_REQUESTS, "too_many");
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}
impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("database: {e}");
        Failure(StatusCode::INTERNAL_SERVER_ERROR, "server")
    }
}

/// Bytes written in base64 in the messages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bytes(pub Vec<u8>);
impl From<Vec<u8>> for Bytes {
    fn from(v: Vec<u8>) -> Self {
        Bytes(v)
    }
}
impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&URL_SAFE_NO_PAD.encode(&self.0))
    }
}
impl<'a> Deserialize<'a> for Bytes {
    fn deserialize<D: Deserializer<'a>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        URL_SAFE_NO_PAD.decode(text).map(Bytes).map_err(serde::de::Error::custom)
    }
}
impl Bytes {
    pub fn check(&self, sizes: std::ops::RangeInclusive<usize>) -> Answer<&[u8]> {
        if sizes.contains(&self.0.len()) { Ok(&self.0) } else { Err(Failure::INVALID) }
    }
}

pub fn hash(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}
pub fn random<const N: usize>() -> [u8; N] {
    let mut v = [0; N];
    getrandom::fill(&mut v).expect("the system gives no random numbers");
    v
}

/// The device that sent the request, known by its token.
pub struct Device {
    pub id: i64,
    pub account: i64,
}
impl FromRequestParts<App> for Device {
    type Rejection = Failure;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Answer<Self> {
        let value = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        let token = value.and_then(|v| v.strip_prefix("Bearer ")).and_then(|t| URL_SAFE_NO_PAD.decode(t).ok());
        let token = hash(&token.ok_or(Failure::SIGNED_OUT)?);
        let found: Option<(i64, i64, bool)> =
            sqlx::query_as("SELECT id, account, seen < now() - interval '1 hour' FROM devices WHERE token = $1")
                .bind(&token)
                .fetch_optional(&app.db)
                .await?;
        let (id, account, old) = found.ok_or(Failure::SIGNED_OUT)?;
        if !app.limits.allow(format!("device {id}"), 600, 600) {
            return Err(Failure::TOO_MANY);
        }
        if old {
            sqlx::query("UPDATE devices SET seen = now() WHERE id = $1").bind(id).execute(&app.db).await?;
        }
        Ok(Device { id, account })
    }
}

async fn health(State(app): State<App>) -> Answer<&'static str> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok("ok")
}
async fn add_headers(mut r: Response) -> Response {
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (HeaderName::from_static("x-robots-tag"), "noindex"),
    ] {
        r.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    r
}

/// Far more than any request that needs no session. Those are read before anything can be checked.
const MAX_OPEN_REQUEST: usize = 16 << 10;

pub fn router(app: App) -> Router {
    let open = Router::new()
        .route("/v1/salt", post(accounts::salt))
        .route("/v1/accounts", post(accounts::create))
        .route("/v1/sessions", post(accounts::sign_in))
        .route("/v1/recovery", post(accounts::recover))
        .route("/v1/reset", post(accounts::reset))
        .route("/v1/count", post(counts::count))
        .route("/v1/admin/pass", post(admin::enter))
        .layer(DefaultBodyLimit::max(MAX_OPEN_REQUEST));
    Router::new()
        .merge(open)
        .route("/health", get(health))
        .route("/v1/accounts/delete", post(accounts::remove))
        .route("/v1/session", delete(accounts::sign_out))
        .route("/v1/password", post(accounts::change_password))
        .route("/v1/devices", get(accounts::devices))
        .route("/v1/devices/{id}", delete(accounts::remove_device))
        .route("/v1/devices/{id}/messages", post(sync::send))
        .route("/v1/sync", post(sync::sync))
        .route("/v1/shares", post(shares::create).get(shares::list))
        .route("/v1/shares/{id}", get(shares::read).delete(shares::remove))
        .route("/s/{id}", get(shares::page))
        .route("/s/{id}/add", get(shares::page))
        .route("/share.js", get(shares::script))
        .route("/v1/admin/ticket", post(admin::ticket))
        .route("/v1/admin/numbers", get(admin::numbers))
        .route("/admin", get(admin::page))
        .route("/admin.js", get(admin::script))
        .layer(DefaultBodyLimit::max(sync::MAX_REQUEST))
        .layer(middleware::map_response(add_headers))
        .with_state(app)
}

/// Deletes what is too old to be useful. A device that comes back after a year has to sign in again, so it
/// cannot miss a deletion.
pub async fn clean(db: &PgPool) -> sqlx::Result<()> {
    for rule in [
        "DELETE FROM shares WHERE expires < now()",
        "DELETE FROM messages WHERE sent < now() - interval '30 days'",
        "DELETE FROM devices WHERE seen < now() - interval '1 year'",
        "DELETE FROM items WHERE data IS NULL AND changed < now() - interval '13 months'",
    ] {
        sqlx::query(rule).execute(db).await?;
    }
    Ok(())
}

async fn stop() {
    let interrupted = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut ended = signal(SignalKind::terminate()).expect("no signals on this system");
        tokio::select! { _ = interrupted => {}, _ = ended.recv() => {} }
    }
    #[cfg(not(unix))]
    interrupted.await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let var = |name: &str, usual: &str| std::env::var(name).unwrap_or(usual.into());
    let address = var("LYS_LISTEN", "127.0.0.1:8787");
    let database = std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is missing")?;
    let pool = PgPoolOptions::new().max_connections(20).acquire_timeout(Duration::from_secs(10));
    let db = pool.connect(&database).await?;
    sqlx::migrate!().run(&db).await?;

    let limits = Arc::new(Limits::new(var("LYS_BEHIND_PROXY", "") == "1"));
    let passes = Arc::<admin::Passes>::default();
    let app = App { db: db.clone(), limits: limits.clone(), passes: passes.clone() };
    tokio::spawn(async move {
        let mut hour = tokio::time::interval(Duration::from_secs(3600));
        loop {
            hour.tick().await;
            limits.forget_old();
            passes.forget_old();
            if let Err(e) = clean(&db).await {
                eprintln!("cleaning: {e}");
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(&address).await?;
    println!("listening on {address}");
    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service).with_graceful_shutdown(stop()).await?;
    Ok(())
}
