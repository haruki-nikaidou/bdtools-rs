//! Numbers and times as the report writes them, in every locale.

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

/// 100 ns ticks as `hh:mm:ss`, truncated. Whole days are dropped, and a negative
/// time is shown as 0.
#[must_use]
pub fn time_hh_short(ticks: i64) -> String {
    let (hours, minutes, seconds, _) = time_parts(ticks);
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

/// Hours of the day, minutes, seconds and milliseconds.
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
