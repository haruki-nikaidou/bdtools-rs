use super::testing::{recording_display, recording_plain_display};
use super::*;

const TEN_SECONDS: Duration = Duration::from_secs(10);

fn progress(done: u64, total: u64) -> ScanProgress<'static> {
    ScanProgress {
        file: "00011.M2TS",
        done,
        total,
    }
}

/// Moves everything that has happened `seconds` into the past.
fn let_pass(display: &mut ProgressDisplay, seconds: u64) {
    let past = Instant::now()
        .checked_sub(Duration::from_secs(seconds))
        .expect("the clock goes back that far");
    display.start = past;
    display.drawn = Some(past);
    if let Some(last) = &mut display.last {
        last.at = past;
    }
}

#[test]
fn the_plain_line_has_percent_file_and_times() {
    let line = |done, total, elapsed| plain_line(&progress(done, total), elapsed, LEAD_SCANNING);
    assert_eq!(
        line(50, 200, TEN_SECONDS),
        "Scanning  25% - 00011.M2TS | Elapsed: 00:00:10 | Remaining: 00:00:30"
    );
    assert_eq!(
        line(50, 200, Duration::from_millis(500)),
        "Scanning  25% - 00011.M2TS | Elapsed: 00:00:00 | Remaining: 00:00:01"
    );
    // As wide as with an estimate.
    assert_eq!(
        line(0, 200, TEN_SECONDS),
        "Scanning   0% - 00011.M2TS | Elapsed: 00:00:10 | Remaining: --:--:--"
    );
    assert!(line(0, 0, Duration::ZERO).starts_with("Scanning 100% - 00011.M2TS"));
    assert_eq!(
        plain_line(&progress(50, 200), TEN_SECONDS, LEAD_STALLED),
        "Still scanning  25% - 00011.M2TS | Elapsed: 00:00:10 | Remaining: 00:00:30"
    );
}

#[test]
fn the_bar_takes_the_room_beside_the_details() {
    let line = |done, columns, lead| bar_line(&progress(done, 200), TEN_SECONDS, columns, lead);
    let cells = |line: &str| (line.matches('█').count(), line.matches('░').count());

    let wide = line(50, 120, LEAD_SCANNING);
    assert_eq!(cells(&wide), (6, 18));
    assert!(wide.starts_with("Scanning [\x1b["), "{wide:?}");
    assert!(
        wide.ends_with("]  25% - 00011.M2TS | Elapsed: 00:00:10 | Remaining: 00:00:30"),
        "{wide:?}"
    );
    assert_eq!(cells(&line(200, 120, LEAD_SCANNING)), (24, 0));
    assert_eq!(cells(&line(0, 120, LEAD_SCANNING)), (0, 24));
    // 80 columns leave exactly the smallest bar, and none for the longer lead.
    assert_eq!(cells(&line(50, 80, LEAD_SCANNING)), (2, 6));
    assert_eq!(cells(&line(50, 79, LEAD_SCANNING)), (0, 0));
    assert_eq!(cells(&line(50, 80, LEAD_STALLED)), (0, 0));

    let stalled = line(50, 120, LEAD_STALLED);
    assert!(stalled.starts_with("Still scanning ["), "{stalled:?}");
    assert_eq!(cells(&stalled), (6, 18));
}

#[test]
fn a_narrow_terminal_cuts_the_plain_line_off() {
    let line = |done, columns, lead| bar_line(&progress(done, 200), TEN_SECONDS, columns, lead);
    assert_eq!(line(50, 20, LEAD_SCANNING), "Scanning  25% - 000");
    assert_eq!(line(0, 20, LEAD_SCANNING), "Scanning   0% - 000");
    assert_eq!(line(50, 20, LEAD_STALLED), "Still scanning  25%");
    assert_eq!(line(50, 0, LEAD_SCANNING), "");
}

#[test]
fn a_read_is_stuck_after_five_seconds() {
    assert_eq!(lead_after(Duration::from_millis(4_999)), "Scanning");
    assert_eq!(lead_after(Duration::from_secs(5)), "Still scanning");
}

#[test]
fn events_are_throttled_except_for_the_last() {
    let (mut display, painted) = recording_display();
    display.observe(&progress(10, 100));
    assert!(
        painted
            .last()
            .starts_with("\x1b[?25l\x1b[1G\x1b[KScanning ["),
        "{:?}",
        painted.last()
    );
    display.observe(&progress(11, 100));
    assert_eq!(painted.len(), 1);
    display.observe(&progress(100, 100));
    assert_eq!(painted.len(), 2);

    display.clear();
    assert_eq!(painted.last(), "\x1b[1G\x1b[K\x1b[?25h");
    display.clear();
    assert_eq!(painted.len(), 3, "there is nothing left to clear");
}

#[test]
fn plain_lines_are_padded_to_the_longest() {
    let (mut display, painted) = recording_plain_display();
    display.observe(&progress(100, 100));
    let line = painted.last();
    assert!(line.starts_with("\rScanning 100% - 00011.M2TS"), "{line:?}");
    let width = line.chars().count() - 1;
    display.notice("Cancelling...");
    assert_eq!(painted.last(), format!("\r{:<width$}", "Cancelling..."));
    display.clear();
    assert_eq!(painted.last(), format!("\r{:width$}\r", ""));
}

#[test]
fn the_clock_goes_on_without_events() {
    let (mut display, painted) = recording_display();
    display.tick();
    assert_eq!(painted.len(), 0, "there is no file to name yet");
    display.observe(&progress(50, 200));
    display.tick();
    assert_eq!(painted.len(), 1, "the paint is less than a second old");

    let_pass(&mut display, 1);
    display.tick();
    let line = painted.last();
    assert!(line.contains("KScanning ["), "{line:?}");
    assert!(
        line.contains(" 25% - 00011.M2TS | Elapsed: 00:00:01"),
        "{line:?}"
    );

    let_pass(&mut display, 40);
    display.tick();
    let line = painted.last();
    assert!(line.contains("KStill scanning ["), "{line:?}");
    assert!(
        line.contains(" 25% - 00011.M2TS | Elapsed: 00:00:40"),
        "{line:?}"
    );
    assert_eq!(painted.len(), 3);
}

#[test]
fn a_tick_leaves_notices_empty_lines_and_plain_lines_alone() {
    let (mut display, painted) = recording_display();
    display.observe(&progress(50, 200));
    display.notice("Cancelling...");
    let_pass(&mut display, 40);
    display.tick();
    assert_eq!(painted.last(), "\x1b[1G\x1b[KCancelling...");
    display.clear();
    let_pass(&mut display, 40);
    display.tick();
    assert_eq!(painted.len(), 3);

    let (mut plain, painted) = recording_plain_display();
    plain.observe(&progress(50, 200));
    let_pass(&mut plain, 40);
    plain.tick();
    assert_eq!(painted.len(), 1);
}

#[test]
fn the_ticker_paints_until_it_is_stopped() {
    let (mut display, painted) = recording_display();
    display.observe(&progress(50, 200));
    let_pass(&mut display, 40);
    let display = Arc::new(Mutex::new(display));
    let ticker = StallTicker::start(&display);
    let start = Instant::now();
    while painted.len() < 2 {
        assert!(start.elapsed() < TEN_SECONDS, "the ticker does not paint");
        std::thread::sleep(Duration::from_millis(10));
    }
    ticker.stop();
    assert!(painted.last().contains("KStill scanning ["));

    // Due again, but nobody is left to paint.
    let_pass(&mut locked(&display), 80);
    let paints = painted.len();
    std::thread::sleep(TICK_POLL * 2);
    assert_eq!(painted.len(), paints);
}
