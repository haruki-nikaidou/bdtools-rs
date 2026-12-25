use super::*;
use crate::playlist::chapters::seconds_to_ticks;

#[test]
fn numbers_are_grouped_by_thousands() {
    assert_eq!(group(0), "0");
    assert_eq!(group(7), "7");
    assert_eq!(group(1_000), "1,000");
    assert_eq!(group(1_234_567), "1,234,567");
    assert_eq!(group(u128::from(u64::MAX)), "18,446,744,073,709,551,615");
    assert_eq!(group_signed(-1_234), "-1,234");
}

#[test]
fn rates_round_ties_to_even() {
    assert_eq!(kbps(2_500.0), 2);
    assert_eq!(kbps(3_500.0), 4);
    assert_eq!(mbps(6_370_000.0), "6.37");
    assert_eq!(mbps(-10_000.0), "0.00");
}

#[test]
fn decimals_round_ties_to_even_and_guard_odd_values() {
    assert_eq!(fixed(19.125, 2), "19.12");
    assert_eq!(fixed(19.135, 2), "19.14");
    assert_eq!(fixed(0.0, 2), "0.00");
    assert_eq!(fixed(-1.0, 3), "0.000");
    assert_eq!(fixed(f64::NAN, 3), "0.000");
}

#[test]
fn time_spellings_truncate_wrap_and_clamp() {
    // 26 h 3 min 24.5678999 s
    let ticks = 938_045_678_999;
    assert_eq!(time_h(ticks), "2:03:24.567");
    assert_eq!(time_hh(ticks), "02:03:24.567");
    assert_eq!(time_hh_short(ticks), "02:03:24");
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
