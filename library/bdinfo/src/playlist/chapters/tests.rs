use super::*;

fn d(bytes: u64, marker: f64, interval: f64, tagged: bool) -> TsStreamDiagnostics {
    TsStreamDiagnostics {
        bytes,
        packets: 1,
        marker,
        interval,
        tag: tagged.then(|| "I".to_owned()),
    }
}

fn clip(time_in: f64, relative_time_in: f64, diags: &[TsStreamDiagnostics]) -> ChapterClip<'_> {
    ChapterClip {
        angle_index: 0,
        time_in,
        relative_time_in,
        diagnostics: Some(diags),
    }
}

#[test]
fn ticks_truncate_toward_zero_and_saturate() {
    assert_eq!(seconds_to_ticks(1.5), 15_000_000);
    assert_eq!(seconds_to_ticks(1.999_999_99), 19_999_999);
    assert_eq!(seconds_to_ticks(-1.5), -15_000_000);
    assert_eq!(seconds_to_ticks(0.0), 0);
    assert_eq!(seconds_to_ticks(f64::NAN), 0);
    assert_eq!(seconds_to_ticks(f64::INFINITY), i64::MAX);
}

#[test]
fn a_single_chapter_aggregates_rates_frames_and_window_peaks() {
    let diags = [
        d(1000, 1.0, 1.0, true),
        d(2000, 2.0, 1.0, true),
        d(500, 3.0, 1.0, false),
    ];
    let rows = walk_chapters(&[0.0], 4.0, &[clip(0.0, 0.0, &diags)]);
    assert_eq!(
        rows,
        [ChapterSummary {
            time_in: 0.0,
            length: 4.0,
            avg_rate: 7000.0, // 3500 bytes × 8 / 4 s
            // The window at the second frame starts at 0 and does not count.
            max_1sec_rate: 10_000.0,
            max_1sec_time: 1.0,
            max_5sec_rate: 0.0,
            max_5sec_time: 0.0,
            max_10sec_rate: 0.0,
            max_10sec_time: 0.0,
            avg_frame_size: 1750.0, // 3500 bytes over the two tagged frames
            max_frame_size: 2000.0,
            max_frame_time: 2.0,
        }]
    );
}

#[test]
fn an_equal_window_rate_keeps_the_first_peak() {
    // At the second frame the window is exactly 1 s long, which is not past its
    // span; the third and the fourth frame give the same rate.
    let diags = [
        d(1000, 1.0, 0.5, true),
        d(1000, 1.5, 0.5, true),
        d(1000, 2.0, 0.5, true),
        d(1000, 2.5, 0.5, true),
    ];
    let rows = walk_chapters(&[0.0], 3.0, &[clip(0.0, 0.0, &diags)]);
    assert_eq!(rows[0].max_1sec_rate, 16_000.0);
    assert_eq!(rows[0].max_1sec_time, 0.5);
}

#[test]
fn chapter_boundaries_reset_the_accumulators_but_not_the_position() {
    let diags = [
        d(1000, 1.0, 1.0, true),
        d(4000, 2.0, 1.0, true),
        d(1000, 3.0, 1.0, true),
        d(1000, 4.0, 1.0, true),
    ];
    let rows = walk_chapters(&[0.0, 2.0], 4.0, &[clip(0.0, 0.0, &diags)]);
    assert_eq!(rows.len(), 2);
    // The frame exactly on the boundary belongs to the first chapter.
    assert_eq!(rows[0].avg_rate, 20_000.0);
    assert_eq!(rows[0].max_frame_size, 4000.0);
    assert_eq!(rows[0].max_frame_time, 2.0);
    assert_eq!(rows[0].length, 2.0);
    assert_eq!(rows[1].time_in, 2.0);
    assert_eq!(rows[1].avg_rate, 8000.0);
    assert_eq!(rows[1].avg_frame_size, 1000.0);
    assert_eq!(rows[1].max_frame_size, 1000.0);
    assert_eq!(rows[1].max_frame_time, 3.0);
    assert_eq!(rows[1].max_1sec_rate, 8000.0);
    assert_eq!(rows[1].max_1sec_time, 2.0);
}

#[test]
fn frames_before_the_clip_in_time_are_consumed_but_ignored() {
    // The second frame is exactly at the in-time and counts.
    let diags = [
        d(7000, 5.0, 1.0, true),
        d(1000, 10.0, 1.0, true),
        d(1000, 11.0, 1.0, true),
    ];
    let rows = walk_chapters(&[0.0], 2.0, &[clip(10.0, 0.0, &diags)]);
    assert_eq!(rows[0].avg_rate, 8000.0);
    assert_eq!(rows[0].avg_frame_size, 1000.0);
}

#[test]
fn the_playlist_position_offsets_the_clip_relative_start() {
    let first = [d(1000, 1.0, 1.0, true)];
    let second = [d(4000, 101.0, 1.0, true)];
    let clips = [clip(0.0, 0.0, &first), clip(100.0, 2.0, &second)];
    let rows = walk_chapters(&[0.0], 4.0, &clips);
    assert_eq!(rows[0].max_frame_size, 4000.0);
    assert_eq!(rows[0].max_frame_time, 3.0); // 101 − 100 + 2
}

#[test]
fn a_zero_length_chapter_keeps_a_zero_average_rate() {
    let diags = [d(1000, 1.0, 1.0, true)];
    let rows = walk_chapters(&[0.0, 0.0], 2.0, &[clip(0.0, 0.0, &diags)]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].length, 0.0);
    assert_eq!(rows[0].avg_rate, 0.0);
    assert_eq!(rows[1].avg_rate, 4000.0);
}

#[test]
fn angle_clips_and_undemuxed_clips_are_skipped_whole() {
    let angle_diags = [d(9000, 0.5, 0.5, true)];
    let main_diags = [d(1000, 0.5, 0.5, true), d(1000, 1.5, 1.0, true)];
    let clips = [
        ChapterClip {
            angle_index: 1,
            ..clip(0.0, 0.0, &angle_diags)
        },
        ChapterClip {
            diagnostics: None,
            ..clip(0.0, 0.0, &[])
        },
        clip(0.0, 0.0, &main_diags),
    ];
    let rows = walk_chapters(&[0.0], 2.0, &clips);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].avg_rate, 8000.0);
}

#[test]
fn no_chapters_yield_no_rows_and_no_clips_yield_zero_rows() {
    assert_eq!(walk_chapters(&[], 10.0, &[clip(0.0, 0.0, &[])]), []);
    assert_eq!(
        walk_chapters(&[0.0, 4.0], 10.0, &[]),
        [
            ChapterSummary {
                time_in: 0.0,
                length: 4.0,
                ..ChapterSummary::default()
            },
            ChapterSummary {
                time_in: 4.0,
                length: 6.0,
                ..ChapterSummary::default()
            },
        ]
    );
}

#[test]
fn a_non_finite_chapter_end_closes_the_chapter_instead_of_spinning() {
    let diags = [d(1000, 1.0, 1.0, true)];
    let rows = walk_chapters(&[0.0], f64::NAN, &[clip(0.0, 0.0, &diags)]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].length.is_nan());
    assert_eq!(rows[0].avg_rate, 0.0);
}
