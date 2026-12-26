//! Counts the computers that agreed to it. A computer says that it is there at most once a day, and whether that is
//! its first time of the week, of the month or ever, so the server can count without knowing which one it is.
use crate::{Answer, App, Failure, limits::Visitor};
use axum::{Json, extract::State};
use serde::Deserialize;

/// The versions of Windows, and Linux, which sends its name in the same field.
const SYSTEMS: [&str; 3] = ["10", "11", "linux"];
const LANGUAGES: [&str; 13] = ["ar", "de", "en", "es", "fr", "it", "ja", "ko", "pl", "pt", "ru", "tr", "zh"];

#[derive(Deserialize)]
pub struct Visit {
    version: String,
    windows: String,
    language: String,
    new: bool,
    week: bool,
    month: bool,
}

/// Three short numbers, so that nobody can fill the table with anything else.
fn is_version(text: &str) -> bool {
    let parts: Vec<_> = text.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

pub async fn count(State(app): State<App>, from: Visitor, Json(q): Json<Visit>) -> Answer<()> {
    // Several computers can share one address.
    if !app.limits.allow(format!("count {}", from.0), 50, 86400) {
        return Err(Failure::TOO_MANY);
    }
    let known = LANGUAGES.contains(&q.language.as_str()) && SYSTEMS.contains(&q.windows.as_str());
    if !known || !is_version(&q.version) {
        return Err(Failure::INVALID);
    }
    // Always in this order, so that two requests never wait for each other.
    let lines = [
        ("day", "", true),
        ("week", "", q.week),
        ("month", "", q.month),
        ("new", "", q.new),
        ("version", &q.version, true),
        ("windows", &q.windows, true),
        ("language", &q.language, true),
    ];
    let (kinds, values): (Vec<_>, Vec<_>) = lines.iter().filter(|x| x.2).map(|x| (x.0, x.1)).unzip();
    sqlx::query(
        "INSERT INTO counts (day, kind, value, total)
         SELECT (now() AT TIME ZONE 'UTC')::date, kind, value, 1 FROM unnest($1::text[], $2::text[]) AS x (kind, value)
         ON CONFLICT (day, kind, value) DO UPDATE SET total = counts.total + 1",
    )
    .bind(&kinds)
    .bind(&values)
    .execute(&app.db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn knows_versions() {
        assert!(is_version("0.5.0") && is_version("12.0.104"));
        for x in ["", "0.5", "0.5.0.1", "0.5.x", "0..1", "1.2.3456", "0.5.0-beta"] {
            assert!(!is_version(x), "{x}");
        }
    }
}
