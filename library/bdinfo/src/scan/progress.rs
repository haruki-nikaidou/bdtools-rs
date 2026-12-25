//! Numbers and times of a progress display.

use std::time::Duration;

/// Shown in place of the remaining time while there is no estimate. It is as wide
/// as a time.
pub const NO_ESTIMATE: &str = "--:--:--";

/// Percent done, elapsed seconds and estimated remaining seconds, for `done` of
/// `total` bytes after `elapsed`.
///
/// Nothing to read counts as 100 percent. Before the first byte the remaining
/// time is 0, which [`remaining_hms`] shows as unknown.
#[must_use]
pub fn progress_stats(done: u64, total: u64, elapsed: Duration) -> (u64, u64, u64) {
    let percent = done.saturating_mul(100).checked_div(total).unwrap_or(100);
    // In milliseconds, so that there is an estimate within the first second.
    let remaining = elapsed
        .as_millis()
        .saturating_mul(u128::from(total.saturating_sub(done)))
        .checked_div(u128::from(done) * 1000)
        .unwrap_or(0);
    (
        percent,
        elapsed.as_secs(),
        u64::try_from(remaining).unwrap_or(u64::MAX),
    )
}

/// Seconds as `hh:mm:ss`. The hours go on past 24, unlike in the report.
#[must_use]
pub fn hms(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
}

/// The remaining time as [`hms`], or [`NO_ESTIMATE`] while `done` is 0.
#[must_use]
pub fn remaining_hms(done: u64, remaining_seconds: u64) -> String {
    if done == 0 {
        NO_ESTIMATE.to_owned()
    } else {
        hms(remaining_seconds)
    }
}

#[cfg(test)]
mod tests;
