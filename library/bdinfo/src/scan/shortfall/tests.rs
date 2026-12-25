use super::*;
use crate::scan::{ClipStreamTally, fixtures};
use crate::stream::{Pid, TsStreamType};

/// A clip of which `measured` seconds were read.
fn measured_clip(name: &str, declared: f64, measured: f64) -> ClipSummary {
    ClipSummary {
        streams: vec![ClipStreamTally {
            pid: Pid::new(0x1011),
            stream_type: TsStreamType::AvcVideo,
            codec_short_name: "AVC".to_owned(),
            payload_bytes: 1024,
            packet_count: 8,
        }],
        ..empty_clip(name, declared, measured)
    }
}

/// A clip whose file was read but has no streams.
fn empty_clip(name: &str, declared: f64, measured: f64) -> ClipSummary {
    ClipSummary {
        measured: true,
        packet_seconds: measured,
        ..fixtures::clip(name, declared)
    }
}

fn playlist(clips: Vec<ClipSummary>) -> PlaylistSummary {
    fixtures::playlist("00000.MPLS", 100.0, clips)
}

/// File, declared and measured seconds of each short file.
fn reported(playlists: &[PlaylistSummary]) -> Vec<(String, f64, f64)> {
    short_stream_files(playlists)
        .into_iter()
        .map(|short| (short.file, short.declared_seconds, short.measured_seconds))
        .collect()
}

fn is_reported(clip: ClipSummary) -> bool {
    !reported(&[playlist(vec![clip])]).is_empty()
}

#[test]
fn a_file_measured_to_its_declared_span_is_not_reported() {
    assert!(!is_reported(measured_clip("00000.M2TS", 100.0, 100.0)));
    assert!(!is_reported(measured_clip("00000.M2TS", 100.0, 100.5)));
}

#[test]
fn a_file_the_demux_ran_out_of_is_reported_with_both_spans() {
    let clips = vec![measured_clip("00011.M2TS", 1640.0, 820.0)];
    assert_eq!(
        reported(&[playlist(clips)]),
        [("00011.M2TS".to_owned(), 1640.0, 820.0)]
    );
}

#[test]
fn both_thresholds_have_to_be_passed() {
    assert!(!is_reported(measured_clip("00000.M2TS", 100.0, 99.5)));
    // 2% of 1000 s are 20 s.
    assert!(!is_reported(measured_clip("00000.M2TS", 1000.0, 985.0)));
    assert!(!is_reported(measured_clip("00000.M2TS", 1000.0, 980.0)));
    assert!(is_reported(measured_clip("00000.M2TS", 1000.0, 979.0)));
    // 2% of 10 s are less than the tolerated second.
    assert!(!is_reported(measured_clip("00000.M2TS", 10.0, 9.1)));
    assert!(is_reported(measured_clip("00000.M2TS", 10.0, 8.9)));
}

#[test]
fn an_unmeasured_clip_is_never_reported() {
    assert!(!is_reported(fixtures::clip("00000.M2TS", 1640.0)));
}

#[test]
fn a_file_that_demuxed_to_nothing_is_reported_as_the_whole_span_missing() {
    let clips = vec![empty_clip("00000.M2TS", 1640.0, 0.0)];
    assert_eq!(
        reported(&[playlist(clips)]),
        [("00000.M2TS".to_owned(), 1640.0, 0.0)]
    );
}

#[test]
fn a_zero_length_clip_is_never_reported() {
    assert!(!is_reported(measured_clip("00000.M2TS", 0.0, 0.0)));
}

#[test]
fn a_file_played_by_several_playlists_reports_its_worst_window() {
    let two = |first: &ClipSummary, second: &ClipSummary| {
        reported(&[
            playlist(vec![first.clone()]),
            playlist(vec![second.clone()]),
        ])
    };
    let big = measured_clip("00011.M2TS", 1640.0, 820.0);
    let small = measured_clip("00011.M2TS", 100.0, 40.0);
    let worst = [("00011.M2TS".to_owned(), 1640.0, 820.0)];
    assert_eq!(two(&big, &small), worst);
    assert_eq!(two(&small, &big), worst);

    // Both miss 60 s.
    let early = measured_clip("00011.M2TS", 100.0, 40.0);
    let late = measured_clip("00011.M2TS", 200.0, 140.0);
    assert_eq!(two(&early, &late), [("00011.M2TS".to_owned(), 100.0, 40.0)]);
}

#[test]
fn the_files_come_back_once_each_sorted_by_name() {
    let clips = vec![
        measured_clip("00033.M2TS", 100.0, 10.0),
        measured_clip("00011.M2TS", 100.0, 20.0),
        measured_clip("00033.M2TS", 100.0, 30.0),
    ];
    let names: Vec<String> = reported(&[playlist(clips)])
        .into_iter()
        .map(|(file, _, _)| file)
        .collect();
    assert_eq!(names, ["00011.M2TS", "00033.M2TS"]);
}

#[test]
fn the_notice_spells_the_sentence_every_surface_raises() {
    let clips = vec![measured_clip("00011.M2TS", 1640.0, 500.0)];
    let short = short_stream_files(&[playlist(clips)]);
    assert_eq!(
        short[0].notice(),
        "00011.M2TS is shorter than declared: measured 500.0 s of 1640.0 s (1140.0 s missing)"
    );
}

#[test]
fn the_missing_span_is_the_difference_of_the_two() {
    let clips = vec![measured_clip("00000.M2TS", 100.0, 40.0)];
    let short = short_stream_files(&[playlist(clips)]);
    assert_eq!(short[0].missing_seconds(), 60.0);
}
