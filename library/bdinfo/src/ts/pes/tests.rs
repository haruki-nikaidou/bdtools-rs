use super::super::packets::{
    packet, packet_raw, pes_dts, pes_dts_padded, pes_none, pes_pts, pes_pts_padded,
    pes_with_length, tables,
};
use super::super::testing::{
    AC3, AUDIO_PID, AVC, AVC_PARAMETERS, MVC, PGS, TEXT, VIDEO_PID, empty_playlist, probe,
    probe_full, probe_in_chunks, probe_units, stream_file, video_playlist,
};
use super::*;

const VIDEO: &[(u8, u16)] = &[(AVC, VIDEO_PID)];
const AUDIO: &[(u8, u16)] = &[(AC3, AUDIO_PID)];

#[test]
fn every_kind_of_stream_has_its_stream_ids() {
    for (coding_type, stream_ids) in [
        (AVC, [0xFD, 0xE0].as_slice()),
        (AC3, &[0xBD, 0xC0, 0xFA, 0xFD]),
        (TEXT, &[0xFA, 0xFD, 0xBD, 0xE0]),
    ] {
        for &stream_id in stream_ids {
            let unit = pes_pts(stream_id, 90_000, &[0xAB; 10]);
            let probe = probe_units(
                &[(coding_type, 0x1234)],
                &[(0x1234, unit)],
                &mut empty_playlist(),
            );
            let transferred: Vec<usize> = probe.units.iter().map(|unit| unit.transferred).collect();
            assert_eq!(transferred, [10], "type {coding_type:#X} id {stream_id:#X}");
        }
    }
    assert!(!is_start_code(StreamKind::Video, 0x1BD));
    assert!(!is_start_code(StreamKind::Audio, 0x1E0));
    assert!(!is_start_code(StreamKind::Text, 0x1C0));
    assert!(!is_start_code(StreamKind::Video, 0x100_01E0));
}

#[test]
fn the_content_starts_behind_the_header() {
    let data = [0xAB; 10];
    for (case, unit) in [
        ("no times", pes_none(0xE0, 0, &data)),
        ("no times but stuffing", pes_none(0xE0, 7, &data)),
        ("a time", pes_pts(0xE0, 90_000, &data)),
        (
            "a time and stuffing",
            pes_pts_padded(0xE0, 90_000, 7, &data),
        ),
        ("two times", pes_dts(0xE0, 90_000, 90_000, &data)),
        (
            "two times and stuffing",
            pes_dts_padded(0xE0, 90_000, 90_000, 2, &data),
        ),
    ] {
        let probe = probe_units(VIDEO, &[(VIDEO_PID, unit)], &mut empty_playlist());
        assert_eq!(probe.stored(), [(VIDEO_PID, 10)], "{case}");
        assert_eq!(probe.transferred(VIDEO_PID), 10, "{case}");
    }
}

#[test]
fn padding_does_not_open_a_closed_unit() {
    // Enough of it for an 8-bit counter to wrap.
    let mut content = stream_file(VIDEO, &[(VIDEO_PID, pes_pts(0xE0, 90_000, &[0xAB; 10]))]);
    content.extend(packet(VIDEO_PID, false, &[0xFF; 184]));
    content.extend(packet(VIDEO_PID, false, &[0xFF; 184]));
    let probe = probe_full(&content);
    assert_eq!(probe.stored(), [(VIDEO_PID, 10)]);
    assert_eq!(probe.transferred(VIDEO_PID), 10);
}

#[test]
fn a_unit_without_length_ends_where_the_next_one_starts() {
    let units = [
        (VIDEO_PID, pes_with_length(0xE0, 90_000, &[1, 2, 3, 4], 0)),
        (VIDEO_PID, pes_with_length(0xE0, 180_000, &[5, 6, 7, 8], 0)),
    ];
    let probe = probe_units(VIDEO, &units, &mut empty_playlist());
    // The padding of the packet cannot be told from content: 184 - 14 bytes.
    assert_eq!(probe.stored(), [(VIDEO_PID, 170)]);
}

#[test]
fn a_unit_may_span_packets_and_chunks() {
    let data: Vec<u8> = (0..300).map(|index| index as u8).collect();
    let last = (VIDEO_PID, pes_pts(0xE0, 180_000, &[0xEE; 8]));
    let bounded = [(VIDEO_PID, pes_pts(0xE0, 90_000, &data)), last.clone()];
    let unbounded = [(VIDEO_PID, pes_with_length(0xE0, 90_000, &data, 0)), last];
    for (units, expected) in [
        (bounded, vec![(VIDEO_PID, 300), (VIDEO_PID, 8)]),
        // 54 bytes of padding, and the last unit has no end: that the length is
        // unknown is only forgotten at an adaptation field.
        (unbounded, vec![(VIDEO_PID, 354)]),
    ] {
        let content = stream_file(VIDEO, &units);
        for chunk_size in [content.len(), 100, 191, 192] {
            let playlist = &mut empty_playlist();
            let probe = probe_in_chunks(&content, playlist, ScanPass::Full, chunk_size);
            assert_eq!(probe.stored(), expected, "chunks of {chunk_size}");
        }
    }
}

#[test]
fn an_adaptation_field_ends_the_unknown_length() {
    let mut content = tables(VIDEO);
    content.extend(packet(
        VIDEO_PID,
        true,
        &pes_with_length(0xE0, 90_000, &[1; 8], 0),
    ));
    assert!(probe_full(&content).states[&VIDEO_PID].is_unbounded);
    content.extend(packet_raw(VIDEO_PID, false, 3, &[2, 0, 0]));
    let probe = probe_full(&content);
    assert!(!probe.states[&VIDEO_PID].is_unbounded);
    // What had begun goes on to the start of the next unit.
    content.extend(packet(VIDEO_PID, true, &pes_pts(0xE0, 180_000, &[2; 8])));
    let probe = probe_full(&content);
    assert_eq!(probe.stored(), [(VIDEO_PID, 170 + 181), (VIDEO_PID, 8)]);
}

#[test]
fn a_file_may_end_inside_a_unit() {
    // DTS-HD MA with the stream id 0xFD. 600 bytes are announced, 8 of them for the
    // rest of the header.
    let data = [[0x5A; 170].as_slice(), &[0xBB; 184], &[0xCC; 184]].concat();
    let unit = pes_with_length(0xFD, 90_000, &data, 600);
    let probe = probe_units(
        &[(0x86, AUDIO_PID)],
        &[(AUDIO_PID, unit)],
        &mut empty_playlist(),
    );
    assert_eq!(
        probe.stream_type(AUDIO_PID),
        Some(TsStreamType::DtsHdMasterAudio)
    );
    assert!(probe.units.is_empty());
    assert_eq!(probe.transferred(AUDIO_PID), 538);
}

#[test]
fn an_adaptation_field_is_no_content() {
    let unit = pes_pts(0xE0, 90_000, &[0xAB; 10]);
    // The field looks like the start of a unit.
    let field = [4, 0x00, 0x00, 0x01, 0xE0].as_slice();
    let mut same_packet = tables(VIDEO);
    same_packet.extend(packet_raw(VIDEO_PID, true, 3, &[field, &unit].concat()));

    let mut own_packet = tables(VIDEO);
    own_packet.extend(packet_raw(
        VIDEO_PID,
        false,
        2,
        &[183, 0x00, 0x00, 0x01, 0xE0],
    ));
    own_packet.extend(packet(VIDEO_PID, true, &unit));

    // More than fits in the packet must not be taken from the next one.
    let mut too_long = tables(VIDEO);
    too_long.extend(packet_raw(VIDEO_PID, false, 2, &[0xFF]));
    too_long.extend(packet(VIDEO_PID, true, &unit));

    for content in [same_packet, own_packet, too_long] {
        let probe = probe_full(&content);
        assert_eq!(probe.stored(), [(VIDEO_PID, 10)]);
        assert_eq!(probe.transferred(VIDEO_PID), 10);
    }
}

#[test]
fn scrambled_packets_and_unknown_pids_are_only_counted() {
    let unit = pes_pts(0xC0, 90_000, &[0xAB; 10]);
    let mut scrambled = packet(AUDIO_PID, true, &unit);
    scrambled[7] |= 0x80;
    for (pid, packet) in [
        (AUDIO_PID, scrambled),
        (0x1300, packet(0x1300, true, &unit)),
    ] {
        let content = [tables(AUDIO), packet].concat();
        let probe = probe_full(&content);
        assert_eq!(probe.states[&pid].window_packets, 1);
        assert_eq!(probe.states[&pid].window_bytes, 0);
        assert!(probe.units.is_empty());
        assert_eq!(probe.file.stream_order, [AUDIO_PID]);
        assert_eq!(probe.file.size, content.len() as u64);
    }
}

/// Bits in all positions of the five bytes.
const TIMES: [u64; 3] = [0x6AAA_AAAA, 0x5555_5555, 0x4CCC_CCCC];

#[test]
fn times_are_decoded_exactly() {
    let last = pes_dts(0xE0, 0x6AAA_AAAA, 0x1555_5555, &[0; 30]);
    let probe = probe_units(VIDEO, &[(VIDEO_PID, last)], &mut empty_playlist());
    assert_eq!(probe.states[&VIDEO_PID].latest_pts, 0x6AAA_AAAA);
    assert_eq!(probe.states[&VIDEO_PID].previous_time, 0x1555_5555);

    let pts_only = TIMES.map(|time| (VIDEO_PID, pes_pts(0xE0, time, &[0; 30])));
    let both = TIMES.map(|time| (VIDEO_PID, pes_dts(0xE0, time, time, &[0; 30])));
    for (units, length) in [
        (pts_only, 0.0),
        (both, (TIMES[1] - TIMES[2]) as f64 / 90_000.0),
    ] {
        let probe = probe_units(VIDEO, &units, &mut video_playlist());
        let frames = &probe.file.stream_diagnostics[&VIDEO_PID];
        let markers: Vec<f64> = frames.iter().map(|frame| frame.marker).collect();
        assert_eq!(
            markers,
            [TIMES[1] as f64 / 90_000.0, TIMES[2] as f64 / 90_000.0]
        );
        assert_eq!(probe.file.length, length);
    }
}

#[test]
fn times_have_33_bits() {
    let times = [90_000, 180_000, (1 << 32) + 180_000];
    let units = times.map(|time| (VIDEO_PID, pes_dts(0xE0, time, time, &[0xAA; 100])));
    let probe = probe_units(VIDEO, &units, &mut video_playlist());
    assert_eq!(probe.file.length, 4_294_967_296.0 / 90_000.0);
}

/// The bit rates handed to the scanner for audio units of (time, size).
fn audio_rates(units: &[(u64, usize)]) -> Vec<i64> {
    let units: Vec<(u16, Vec<u8>)> = units
        .iter()
        .map(|&(time, size)| (AUDIO_PID, pes_pts(0xC0, time, &vec![0; size])))
        .collect();
    probe_units(AUDIO, &units, &mut empty_playlist()).bit_rates()
}

#[test]
fn the_bit_rate_of_audio_follows_from_size_and_interval() {
    assert_eq!(
        audio_rates(&[(90_000, 100), (180_000, 100), (270_000, 50), (360_000, 25)]),
        [0, 800, 400, 200]
    );
    assert_eq!(
        audio_rates(&[(90_000, 100), (135_000, 100), (180_000, 100)]),
        [0, 1600, 1600]
    );
}

#[test]
fn a_time_that_goes_back_keeps_the_last_interval() {
    // The fourth unit is 1 s behind the second one, not 1.5 s behind the third.
    let units = [
        (90_000, 50),
        (180_000, 50),
        (135_000, 100),
        (270_000, 50),
        (270_000, 50),
    ];
    assert_eq!(audio_rates(&units), [0, 400, 800, 400, 400]);
}

#[test]
fn video_has_no_bit_rate_for_the_scanner() {
    let units = [90_000, 180_000].map(|time| (VIDEO_PID, pes_dts(0xE0, time, time, &[0; 100])));
    let probe = probe_units(VIDEO, &units, &mut video_playlist());
    assert_eq!(probe.bit_rates(), [0, 0]);
}

/// A 5.1 sync frame.
const AC3_FRAME: [u8; 11] = [
    0x0B, 0x77, 0x00, 0x00, 0x24, 0x40, 0xE1, 0xF8, 0x00, 0x00, 0x00,
];

#[test]
fn initialized_audio_is_counted_but_not_stored() {
    let units = [90_000, 93_600].map(|time| (AUDIO_PID, pes_pts(0xC0, time, &AC3_FRAME)));
    let probe = probe_units(AUDIO, &units, &mut empty_playlist());
    assert!(probe.file.streams[&AUDIO_PID].base().is_initialized);
    assert_eq!(probe.stored(), [(AUDIO_PID, 11), (AUDIO_PID, 0)]);
    assert_eq!(probe.transferred(AUDIO_PID), 22);
}

#[test]
fn text_is_counted_but_not_stored() {
    let units = [90_000, 180_000].map(|time| (0x1A00, pes_pts(0xE5, time, &[3; 30])));
    let probe = probe_units(&[(TEXT, 0x1A00)], &units, &mut empty_playlist());
    assert!(probe.file.streams[&0x1A00].base().is_initialized);
    assert_eq!(probe.stored(), [(0x1A00, 0), (0x1A00, 0)]);
    assert_eq!(probe.transferred(0x1A00), 60);
}

#[test]
fn initialized_graphics_are_still_stored() {
    // The audio stream keeps the quick pass going.
    let content = stream_file(
        &[(PGS, 0x1200), (AC3, AUDIO_PID)],
        &[
            (0x1200, pes_pts(0xBD, 90_000, &[0xAB; 10])),
            (0x1200, pes_pts(0xBD, 180_000, &[0xCD; 12])),
        ],
    );
    let probe = probe(&content, &mut empty_playlist(), ScanPass::Quick);
    assert!(probe.file.streams[&0x1200].base().is_initialized);
    assert_eq!(probe.stored(), [(0x1200, 10), (0x1200, 12)]);
}

#[test]
fn the_quick_pass_ends_with_the_unit_that_describes_the_last_stream() {
    let rest = (VIDEO_PID, pes_dts(0xE0, 180_000, 180_000, &[0; 40]));
    let bounded = pes_dts(0xE0, 90_000, 90_000, &AVC_PARAMETERS);
    let unbounded = pes_with_length(0xE0, 90_000, &AVC_PARAMETERS, 0);
    for unit in [bounded, unbounded] {
        let content = stream_file(VIDEO, &[(VIDEO_PID, unit), rest.clone(), rest.clone()]);
        let probe = probe(&content, &mut empty_playlist(), ScanPass::Quick);
        assert!(probe.file.streams[&VIDEO_PID].base().is_initialized);
        assert_eq!(probe.units.len(), 1);
        // The chunk in which it ends is not counted.
        assert_eq!(probe.file.size, 0);
    }
}

#[test]
fn the_quick_pass_waits_for_every_stream() {
    let content = stream_file(
        &[(AC3, AUDIO_PID), (AC3, 0x1101)],
        &[
            (AUDIO_PID, pes_pts(0xC0, 90_000, &[0xAA; 10])),
            (AUDIO_PID, pes_with_length(0xC0, 180_000, &[0xAB; 10], 0)),
            (AUDIO_PID, pes_pts(0xC0, 270_000, &[0xAC; 10])),
            (0x1101, pes_pts(0xC0, 90_000, &[0xBB; 10])),
        ],
    );
    let probe = probe(&content, &mut empty_playlist(), ScanPass::Quick);
    assert_eq!(probe.transferred(0x1101), 10);
    assert_eq!(probe.file.size, content.len() as u64);
}

#[test]
fn the_quick_pass_waits_for_the_base_view_of_a_dependent_one() {
    let dependent = (0x1012, pes_dts(0xE0, 90_000, 90_000, &[0; 30]));
    let content = stream_file(&[(MVC, 0x1012)], &[dependent.clone(), dependent.clone()]);
    let alone = probe(&content, &mut empty_playlist(), ScanPass::Quick);
    assert_eq!(alone.stream_type(0x1012), Some(TsStreamType::MvcVideo));
    assert_eq!(alone.file.size, content.len() as u64);

    let base = (VIDEO_PID, pes_dts(0xE0, 90_000, 90_000, &AVC_PARAMETERS));
    let streams = [(AVC, VIDEO_PID), (MVC, 0x1012)];
    let content = stream_file(&streams, &[dependent, base]);
    let both = probe(&content, &mut empty_playlist(), ScanPass::Quick);
    assert_eq!(both.units.len(), 2);
    assert_eq!(both.file.size, 0);
}
