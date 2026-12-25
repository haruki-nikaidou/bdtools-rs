use super::*;
use crate::bits::testing::buf;
use crate::codec::hevc::testing::*;

#[test]
fn an_undersized_sei_message_is_realigned_to_its_payload_size() {
    // A light-level message (four bytes read) whose declared payload size is
    // eight makes the dispatcher skip the four-byte remainder up to saved_pos so
    // the following mastering message stays aligned. (Light level avoids the
    // emulation-prevention bytes a zero-laden mastering payload would carry.)
    let light = [0x04, 0x09, 0x01, 0x37, 0x55, 0x66, 0x77, 0x88]; // MaxCLL 1033, MaxFALL 311
    let (s, _) = hdr_unit_with(
        4113,
        &[
            sei_message_raw(144, light.len(), &light),
            sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
        ],
    );
    // The mastering message is reached only because the dispatcher realigned
    // past the four extra light-level bytes.
    let desc = s.description();
    assert!(desc.contains("Maximum Content Light Level: 1033"), "{desc}");
    assert!(desc.contains("Display P3"), "{desc}");
}

#[test]
fn a_type4_sei_smaller_than_eight_bytes_realigns_backward_not_a_huge_skip() {
    // The type-4 (ITU-T T.35) handler reads a fixed 8-byte header, then
    // computes `payload_size - 8` in 32-bit math and signs the skip — so a
    // declared size < 8 wraps to a small *negative* (backward) reposition to the
    // message's end, NOT a ~2.1e9-iteration forward skip (which would hang). The
    // following light-level and mastering messages are reached only if that
    // realignment is correct, so their values appearing in `desc` proves it.
    let (s, _) = hdr_unit_with(
        4113,
        &[
            sei_message_raw(4, 2, &[0xB5, 0x00]), // declared size 2 (< 8) → underflow
            sei_message(144, &light_level_payload(1033, 311)),
            sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
        ],
    );
    let desc = s.description();
    assert!(desc.contains("Maximum Content Light Level: 1033"), "{desc}");
    assert!(desc.contains("Display P3"), "{desc}");
}

#[test]
fn multi_byte_sei_payload_type_is_summed() {
    // payload_type 260 is encoded as 0xFF 0x05 (the continuation loop); it is an
    // unknown type, so it is skipped and the mastering SEI still applies.
    let unknown = vec![0xFF, 0x05, 0x03, 0x11, 0x22, 0x33];
    let (s, _) = hdr_unit_with(
        4113,
        &[
            unknown,
            sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
        ],
    );
    let desc = s.description();
    assert!(desc.contains("Display P3"), "{desc}");
}

#[test]
fn an_oversized_sei_payload_size_aborts_the_element() {
    // A declared payload size past the buffer end makes saved_pos exceed the
    // buffer length, so the SEI parse returns before reading anything.
    let nals = vec![
        vps(0),
        sps(&SpsConfig::default()),
        pps(0, 0, false, 0),
        sei_nal(&[sei_message_raw(137, 4096, &[0x00; 4])]),
        slice(19, 0, 2),
    ];
    let (s, _) = run(4113, &nals);
    // No mastering data was read → no HDR label.
    let desc = s.description();
    assert!(!desc.contains("HDR10"), "{desc}");
}

#[test]
fn an_sei_at_the_buffer_end_terminates_the_scan() {
    // With no trailing start code, the boundary scan runs to the buffer end.
    let (s, _) = run(
        4113,
        &[
            vps(0),
            sps(&SpsConfig::default()),
            sei_nal(&[sei_message(
                137,
                &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1),
            )]),
        ],
    );
    let desc = s.description();
    assert!(desc.contains("Display P3"), "{desc}");
}

/// The `desc` of an HDR unit whose only SEI is a mastering message with the
/// given coordinates / luminance.
fn mastering_desc(coords: [u16; 8], max_lum: u32, min_lum: u32) -> String {
    hdr_unit_with(
        4113,
        &[sei_message(
            137,
            &mastering_payload(coords, max_lum, min_lum),
        )],
    )
    .0
    .description()
}

#[test]
fn mastering_display_matches_each_known_colour_volume() {
    let primaries = |coords: [u16; 8]| {
        let d = mastering_desc(coords, 10_000_000, 1);
        d.split("Mastering display color primaries: ")
            .nth(1)
            .and_then(|s| s.split(" / ").next())
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        primaries([15000, 30000, 7500, 3000, 32000, 16500, 15635, 16450]),
        "BT.709"
    );
    assert_eq!(
        primaries([8500, 39850, 6550, 2300, 35400, 14600, 15635, 16450]),
        "BT.2020"
    );
    assert_eq!(
        primaries([13250, 34500, 7500, 3000, 34000, 16000, 15700, 17550]),
        "DCI P3"
    );
}

#[test]
fn unrecognized_primaries_format_as_raw_coordinates() {
    // Wire G, B, R remaps to R = wire[2], G = wire[0], B = wire[1]; these
    // coordinates match no known colour volume → the raw chromaticity string.
    let desc = mastering_desc(
        [1000, 2000, 3000, 4000, 5000, 6000, 7000, 8000],
        10_000_000,
        1,
    );
    assert!(
        desc.contains(
            "Mastering display color primaries: R: x=0.100000 y=0.120000, G: x=0.020000 \
             y=0.040000, B: x=0.060000 y=0.080000, White point: x=0.140000 y=0.160000"
        ),
        "{desc}"
    );
}

#[test]
fn a_max_value_primary_is_invalid_and_formats_raw() {
    // A 0xFFFF coordinate marks the data invalid → the raw format is used.
    let desc = mastering_desc(
        [13250, 34500, 7500, 3000, 34000, 16000, 15635, 0xFFFF],
        10_000_000,
        1,
    );
    assert!(
        desc.contains("White point: x=0.312700 y=1.310700"),
        "{desc}"
    );
}

#[test]
fn mastering_luminance_uses_fractional_max_above_the_int_range() {
    // A max luminance above i32::MAX fails the low-32-bit whole-number
    // reinterpretation test → four fractional digits.
    let desc = mastering_desc(DISPLAY_P3_COORDS, 0x8000_0000, 1);
    assert!(desc.contains("max: 214748.3648 cd/m2"), "{desc}");
}

#[test]
fn hdr10_plus_registration_requires_the_prefix_and_a_window_in_range() {
    // The ST 2094-40 registration is identified by the country / provider /
    // oriented / application-id prefix alone; application_version is
    // unrestricted and num_windows must be 1..3 (matching FFmpeg). Each case
    // has a present mastering display + the 10-bit BT.2020 PQ gate, so the
    // label is HDR10, or HDR10+ with a valid T.35 (PID 4113).
    let label = |t35: Vec<u8>| {
        let (s, _) = hdr_unit_with(
            4113,
            &[
                sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
                sei_message(4, &t35),
            ],
        );
        if s.description().contains("HDR10+") {
            "HDR10+"
        } else {
            "HDR10"
        }
    };
    // Canonical prefix; version 0/1/2 and num_windows 1/2/3 all → HDR10+
    // (version is ignored, the window count is in range).
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0x40]),
        "HDR10+"
    ); // v0, 1 win
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x01, 0x40]),
        "HDR10+"
    ); // version 1
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x02, 0x40]),
        "HDR10+"
    ); // version 2
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0x80]),
        "HDR10+"
    ); // 2 windows
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0xC0]),
        "HDR10+"
    ); // 3 windows
    // Each prefix field is still required, and num_windows 0 is rejected.
    assert_eq!(
        label(vec![0xB6, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0x40]),
        "HDR10"
    ); // country
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3D, 0x00, 0x01, 0x04, 0x00, 0x40]),
        "HDR10"
    ); // provider
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x02, 0x04, 0x00, 0x40]),
        "HDR10"
    ); // oriented
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x05, 0x00, 0x40]),
        "HDR10"
    ); // app id
    assert_eq!(
        label(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0x00]),
        "HDR10"
    ); // 0 windows
}

#[test]
fn a_colour_volume_needs_every_coordinate_in_place() {
    let display_p3 = COLOUR_VOLUMES[3].1;
    assert!(is_same_volume(
        &[13250, 34500, 7500, 3000, 34000, 16000, 15635, 16450],
        &display_p3
    ));
    // The same coordinates in the order blue, red, green.
    assert!(!is_same_volume(
        &[7500, 3000, 34000, 16000, 13250, 34500, 15635, 16450],
        &display_p3
    ));
    assert!(!is_same_volume(&[0; 8], &display_p3));
}

#[test]
fn primary_and_white_point_tolerances_are_half_open() {
    for (actual, expected) in [(74, false), (75, true), (124, true), (125, false)] {
        assert_eq!(is_close(0, actual, 100), expected, "primary {actual}");
    }
    for (actual, expected) in [(97, false), (98, true), (102, true), (103, false)] {
        assert_eq!(is_close(6, actual, 100), expected, "white point {actual}");
    }
}

#[test]
fn an_sei_message_ending_exactly_at_the_buffer_end_is_parsed() {
    // A 24-byte mastering payload with no zero byte → no emulation, so the
    // message ends exactly at the buffer end (saved_pos == length); the
    // `>` guard parses it (`>=` would wrongly reject it).
    let coords = [
        0x1111, 0x2222, 0x3333, 0x4444, 0x5555, 0x6666, 0x7777, 0x8888,
    ];
    let payload = mastering_payload(coords, 0x1122_3344, 0x5566_7788);
    let mut data = vec![137_u8, 24];
    data.extend_from_slice(&payload);
    assert_eq!(data.len(), 26);
    let mut hdr = HdrMetadata::default();
    read_sei(&mut buf(&data), &mut hdr);
    assert!(hdr.mastering_display.is_some());
}

#[test]
fn zero_max_content_light_level_omits_the_light_level_lines() {
    // A light-level SEI with MaxCLL = 0 sets light_level_available, but the gate
    // also requires MaxCLL > 0 — so the light-level lines are omitted.
    let (s, _) = hdr_unit_with(
        4113,
        &[
            sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
            sei_message(144, &light_level_payload(0, 0)),
        ],
    );
    let desc = s.description();
    assert!(!desc.contains("Maximum Content Light Level"), "{desc}");
    assert!(desc.contains("Display P3"), "{desc}"); // mastering still present
}
