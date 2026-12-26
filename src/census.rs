//! Counts the computers that use Lys, only when the user accepted. Once a day, Lys tells its server its version, the
//! one of Windows and its language, and whether it is the first time this week, this month or ever. Nothing says
//! which computer it is.
use crate::{account, profiles, store, window};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

/// In the folder of the first profile: the answer is the one of this computer, and never syncs.
pub const FILE: &str = "count.json";
/// Without an answer, the next try waits this long.
const RETRY: Duration = Duration::from_secs(3600);
static TRIED: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(default)]
struct Census {
    /// Nothing until the user has chosen.
    accepted: Option<bool>,
    /// Last day it was counted, in days since the Unix epoch.
    day: Option<u64>,
}
fn file() -> PathBuf {
    profiles::root().join(FILE)
}
fn load() -> Census {
    fs::read(file()).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default()
}
fn save(c: Census) {
    if let Ok(v) = serde_json::to_vec(&c) {
        store::write_file(&file(), &v);
    }
}
fn server() -> String {
    #[cfg(debug_assertions)]
    return std::env::var("LYS_TEST_COUNT").unwrap_or_default();
    #[cfg(not(debug_assertions))]
    account::SERVER.into()
}

pub fn answer() -> Option<bool> {
    load().accepted
}
pub fn set_answer(yes: bool) {
    save(Census { accepted: Some(yes), ..load() });
    if let Ok(mut t) = TRIED.lock() {
        *t = None;
    }
}

/// Year and month of a day, by the method of Howard Hinnant.
fn month(day: u64) -> (u64, u64) {
    let z = day + 719_468;
    let of_era = z % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let m = (5 * (of_era - (365 * year + year / 4 - year / 100)) + 2) / 153;
    // The year of this method starts in March.
    (z / 146_097 * 400 + year + u64::from(m >= 10), if m < 10 { m + 3 } else { m - 9 })
}
/// Number of the week, from Monday. The epoch was a Thursday.
fn week(day: u64) -> u64 {
    (day + 3) / 7
}

/// Whether it is time to look at the file again.
pub fn is_due() -> bool {
    TRIED.lock().is_ok_and(|t| t.is_none_or(|t| t.elapsed() >= RETRY))
}
/// Counts this computer if it has not been counted today. Runs on its own thread.
pub fn visit(language: &str) {
    if let Ok(mut t) = TRIED.lock() {
        *t = Some(Instant::now());
    }
    let (census, today, server) = (load(), store::now() / 86400, server());
    if census.accepted != Some(true) || census.day == Some(today) || server.is_empty() {
        return;
    }
    let first = |same: fn(u64, u64) -> bool| census.day.is_none_or(|d| !same(d, today));
    let sent = account::count(
        &server,
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "windows": if window::windows_build() >= 22000 { "11" } else { "10" },
            "language": language,
            "new": census.day.is_none(),
            "week": first(|a, b| week(a) == week(b)),
            "month": first(|a, b| month(a) == month(b)),
        }),
    );
    // The user may have changed their mind meanwhile.
    if sent {
        save(Census { day: Some(today), ..load() });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn knows_weeks_and_months() {
        // 1 January 1970, 29 February 2024, 1 March 2024, 31 December 2026 and 1 January 2027.
        let days = [0, 19_782, 19_783, 20_818, 20_819];
        assert_eq!(days.map(month), [(1970, 1), (2024, 2), (2024, 3), (2026, 12), (2027, 1)]);
        // Sunday 27 December 2026, then Monday.
        assert!(week(20_814) != week(20_815) && week(20_815) == week(20_821) && week(20_821) != week(20_822));
    }
}
