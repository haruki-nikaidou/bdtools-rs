use super::*;
use crate::playlist::chapters::seconds_to_ticks;

#[test]
fn numbers_are_grouped_by_thousands() {
    assert_eq!(group(0), "0");
    assert_eq!(group(7), "7");
    assert_eq!(group(1_000), "1,000");
    assert_eq!(group(1_234_567), "1,234,567");
    assert_eq!(group(u128::from(u64::MAX)), "18,446,744,073,709,551,615");
}

#[test]
fn time_spellings_truncate_wrap_and_clamp() {
    // 26 h 3 min 24.5678999 s
    assert_eq!(time_hh_short(938_045_678_999), "02:03:24");
    assert_eq!(time_parts(938_045_678_999), (2, 3, 24, 567));
    assert_eq!(time_parts(-1), (0, 0, 0, 0));
}

#[test]
fn the_seconds_resolution_spelling_reads_a_playlist_length() {
    let cell = |seconds: f64| time_hh_short(seconds_to_ticks(seconds));
    assert_eq!(cell(0.0), "00:00:00");
    assert_eq!(cell(100.0), "00:01:40");
    assert_eq!(cell(3661.0), "01:01:01");
    assert_eq!(cell(93_600.0 + 65.0), "02:01:05");
    assert_eq!(cell(-5.0), "00:00:00");
    assert_eq!(cell(90_061.0), "01:01:01");
}
