use super::*;

#[test]
fn an_empty_scan_reads_one_hundred_percent() {
    let (percent, _, remaining) = progress_stats(0, 0, Duration::from_secs(5));
    assert_eq!(percent, 100);
    assert_eq!(remaining, 0);
}

#[test]
fn percent_is_the_byte_ratio() {
    assert_eq!(progress_stats(0, 200, Duration::ZERO).0, 0);
    assert_eq!(progress_stats(50, 200, Duration::ZERO).0, 25);
    assert_eq!(progress_stats(200, 200, Duration::ZERO).0, 100);
}

#[test]
fn the_estimate_works_in_milliseconds() {
    assert_eq!(
        progress_stats(100, 200, Duration::from_millis(500)),
        (50, 0, 0)
    );
    assert_eq!(progress_stats(100, 200, Duration::from_secs(4)).2, 4);
    // 1.5 s remain after half a second.
    assert_eq!(
        progress_stats(50, 200, Duration::from_millis(500)),
        (25, 0, 1)
    );
}

#[test]
fn remaining_is_zero_before_any_bytes() {
    assert_eq!(progress_stats(0, 200, Duration::from_secs(3)).2, 0);
}

#[test]
fn an_estimate_past_a_u64_of_seconds_saturates() {
    let elapsed = Duration::from_secs(u64::from(u32::MAX));
    assert_eq!(progress_stats(1, u64::MAX, elapsed).2, u64::MAX);
}

#[test]
fn the_remaining_field_shows_a_placeholder_until_a_byte_is_measured() {
    let remaining = progress_stats(0, 200, Duration::from_secs(190)).2;
    assert_eq!(remaining_hms(0, remaining), "--:--:--");
    let remaining = progress_stats(50, 200, Duration::from_secs(4)).2;
    assert_eq!(remaining_hms(50, remaining), "00:00:12");
    assert_eq!(remaining_hms(200, 0), "00:00:00");
}

#[test]
fn hms_formats_hours_minutes_seconds() {
    assert_eq!(hms(0), "00:00:00");
    assert_eq!(hms(61), "00:01:01");
    assert_eq!(hms(3661), "01:01:01");
    assert_eq!(hms(90_061), "25:01:01");
}
