//! Numbers and times as the report writes them, in every locale.

use crate::ts::round_long;

/// `value` with a comma between groups of three digits.
#[must_use]
pub fn group(value: u128) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Like [`group`], with a sign for negative numbers.
pub(super) fn group_signed(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}{}", group(value.unsigned_abs().into()))
}

/// Bits per second as whole kbps.
pub(super) fn kbps(bits_per_second: f64) -> i64 {
    round_long(bits_per_second / 1000.0)
}

/// Bits per second as Mbps with two decimals. A negative rate gives 0.
pub(super) fn mbps(bits_per_second: f64) -> String {
    let hundredths = round_long(bits_per_second / 10_000.0).max(0);
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// `value` with a fixed number of decimals. Negative and non-finite values give
/// 0.
pub(super) fn fixed(value: f64, decimals: usize) -> String {
    let value = if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    };
    format!("{value:.decimals$}")
}

/// 100 ns ticks as `h:mm:ss.fff`, truncated.
pub(super) fn time_h(ticks: i64) -> String {
    let (hours, minutes, seconds, millis) = time_parts(ticks);
    format!("{hours}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// 100 ns ticks as `hh:mm:ss.fff`, truncated.
pub(super) fn time_hh(ticks: i64) -> String {
    let (hours, minutes, seconds, millis) = time_parts(ticks);
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// 100 ns ticks as `hh:mm:ss`, truncated. Whole days are dropped, as in all times
/// of the report, and a negative time is shown as 0.
#[must_use]
pub fn time_hh_short(ticks: i64) -> String {
    let (hours, minutes, seconds, _) = time_parts(ticks);
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

/// Hours of the day, minutes, seconds and milliseconds; all 0 for a negative time.
fn time_parts(ticks: i64) -> (i64, i64, i64, i64) {
    let millis = ticks.max(0) / 10_000;
    let seconds = millis / 1000;
    (
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        millis % 1000,
    )
}

#[cfg(test)]
mod tests;
