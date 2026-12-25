use super::testing::*;
use super::*;
use crate::bits::testing::buf;
use crate::stream::{TsFrameRate, TsStreamType, TsVideoFormat};

#[test]
fn hdr10_unit_reproduces_the_expected_desc() {
    // A real UHD HDR10+Dolby Vision disc's base layer (PID 4113 < 4117,
    // no HDR10+ T.35 → "HDR10").
    let (mut s, tag) = hdr_unit(4113, &hdr_messages());
    s.set_video_format(TsVideoFormat::Videoformat2160p);
    s.set_frame_rate(TsFrameRate::Framerate23_976);
    s.aspect_ratio = crate::stream::TsAspectRatio::Aspect16_9;
    assert_eq!(tag.as_deref(), Some("I"));
    assert_eq!(s.codec_short_name(), "HEVC");
    assert_eq!(s.codec_name(), "MPEG-H HEVC Video");
    assert_eq!(
        s.description(),
        "2160p / 23.976 fps / 16:9 / Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits / HDR10 / \
         Limited Range / BT.2020 / PQ / BT.2020 non-constant / Mastering display color \
         primaries: Display P3 / Mastering display luminance: min: 0.0001 cd/m2, max: 1000 \
         cd/m2 / Maximum Content Light Level: 1033 cd/m2 / Maximum Frame-Average Light \
         Level: 311 cd/m2"
    );
}

#[test]
fn dolby_vision_unit_uses_the_pid_gated_label() {
    // The same disc's enhancement layer (PID 4117 >= 4117
    // → "Dolby Vision"; the enhancement layer carries no light-level SEI).
    let (mut s, _) = hdr_unit(
        4117,
        &[sei_message(
            137,
            &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1),
        )],
    );
    s.set_video_format(TsVideoFormat::Videoformat1080p);
    s.set_frame_rate(TsFrameRate::Framerate23_976);
    s.aspect_ratio = crate::stream::TsAspectRatio::Aspect16_9;
    assert_eq!(
        s.description(),
        "1080p / 23.976 fps / 16:9 / Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits / Dolby \
         Vision / Limited Range / BT.2020 / PQ / BT.2020 non-constant / Mastering display \
         color primaries: Display P3 / Mastering display luminance: min: 0.0001 cd/m2, max: \
         1000 cd/m2"
    );
}

#[test]
fn hdr10_plus_unit_uses_the_t35_gated_label() {
    // A real UHD HDR10+ disc sample (PID 4113,
    // ST 2094-40 T.35 present → "HDR10+").
    let (mut s, _) = hdr_unit(4113, &hdr_messages_hdr10_plus());
    s.set_video_format(TsVideoFormat::Videoformat2160p);
    s.set_frame_rate(TsFrameRate::Framerate23_976);
    s.aspect_ratio = crate::stream::TsAspectRatio::Aspect16_9;
    assert_eq!(
        s.description(),
        "2160p / 23.976 fps / 16:9 / Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits / HDR10+ / \
         Limited Range / BT.2020 / PQ / BT.2020 non-constant / Mastering display color \
         primaries: Display P3 / Mastering display luminance: min: 0.0010 cd/m2, max: 1000 \
         cd/m2 / Maximum Content Light Level: 969 cd/m2 / Maximum Frame-Average Light \
         Level: 230 cd/m2"
    );
}

#[test]
fn no_start_codes_leaves_the_stream_uninitialized() {
    let (s, tag) = run(4113, &[]);
    assert!(s.encoding_profile.is_none());
    assert!(!s.base.is_initialized);
    assert_eq!(tag, None);
    // Every scan sets `is_vbr` at the end, start codes or not.
    assert!(s.base.is_vbr);
}

#[test]
fn bt2020_constant_matrix_still_gates_hdr() {
    // matrix_coefficients = 10 (BT.2020 constant) takes the second arm of the
    // HDR gate's `matrix == 9 || matrix == 10` and labels HDR10 all the same.
    let cfg = SpsConfig {
        vui: VuiConfig {
            matrix_coefficients: 10,
            ..VuiConfig::default()
        },
        ..SpsConfig::default()
    };
    let (s, _) = run(
        4113,
        &[
            vps(0),
            sps(&cfg),
            pps(0, 0, false, 0),
            sei_nal(&[sei_message(
                137,
                &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1),
            )]),
            slice(19, 0, 2),
        ],
    );
    let desc = s.description();
    assert!(desc.contains(" / HDR10 / "), "{desc}");
    assert!(desc.contains(" / BT.2020 constant"), "{desc}");
}

#[test]
fn four_byte_start_codes_are_recognized() {
    // The first NAL and the slice use four-byte start codes, exercising the
    // four-byte branch of both the main and SEI start-code scans.
    let (s, tag) = run(
        4113,
        &[
            nal4(32, &{
                let mut w = Writer::new();
                w.u(0, 4);
                w.byte(0x80);
                w
            }),
            sps(&SpsConfig::default()),
            pps(0, 0, false, 0),
            sei_nal(&[sei_message(
                137,
                &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1),
            )]),
            nal4(19, &{
                let mut w = Writer::new();
                w.bit(true); // first_slice_segment_in_pic_flag
                w.bit(false); // no_output_of_prior_pics_flag
                w.ue(0); // slice_pic_parameter_set_id
                w.ue(2); // slice_type = I
                w.byte(0x80);
                w
            }),
        ],
    );
    assert_eq!(tag.as_deref(), Some("I"));
    let desc = s.description();
    assert!(desc.contains("HDR10"), "{desc}");
}

/// Runs `[vps, sps, pps(dependent), …slices]` and returns the last tag.
fn slice_unit(pps_dependent: bool, slices: &[Vec<u8>]) -> Option<String> {
    let mut nals = vec![
        vps(0),
        sps(&SpsConfig::default()),
        pps(0, 0, pps_dependent, 0),
    ];
    nals.extend_from_slice(slices);
    run(4113, &nals).1
}

#[test]
fn slice_type_maps_to_the_picture_tag() {
    assert_eq!(slice_unit(false, &[slice(19, 0, 0)]), Some("P".to_owned()));
    assert_eq!(slice_unit(false, &[slice(19, 0, 1)]), Some("B".to_owned()));
    assert_eq!(slice_unit(false, &[slice(19, 0, 2)]), Some("I".to_owned()));
    // slice_type > 2 → no tag.
    assert_eq!(slice_unit(false, &[slice(19, 0, 3)]), None);
}

#[test]
fn non_irap_slice_skips_the_no_output_flag() {
    // nal_unit_type in 0..=9 (here 1, TRAIL_R) does not read
    // no_output_of_prior_pics_flag.
    assert_eq!(slice_unit(false, &[slice(1, 0, 2)]), Some("I".to_owned()));
}

#[test]
fn num_extra_slice_header_bits_are_skipped() {
    // The PPS declares 3 reserved slice-header bits; the slice must skip them
    // before slice_type, or the type would be misread.
    let unit = |dependent_pps_extra: u64| {
        let nals = vec![
            vps(0),
            sps(&SpsConfig::default()),
            pps(0, 0, false, dependent_pps_extra),
            slice_seg(19, true, 0, u32::try_from(dependent_pps_extra).unwrap(), 2),
        ];
        run(4113, &nals).1
    };
    assert_eq!(unit(3), Some("I".to_owned()));
}

#[test]
fn dependent_and_out_of_range_slices_yield_no_tag() {
    // first_slice = false with a dependent-enabled PPS reads the dependent flag.
    assert_eq!(slice_unit(true, &[slice_seg(19, false, 0, 0, 2)]), None);
    // first_slice = false with a non-dependent PPS returns immediately.
    assert_eq!(slice_unit(false, &[slice_seg(19, false, 0, 0, 2)]), None);
    // slice_pic_parameter_set_id past the registered PPS list → no tag.
    assert_eq!(slice_unit(false, &[slice(19, 7, 2)]), None);
}

#[test]
fn unknown_nal_types_and_unknown_sei_are_skipped() {
    // An access-unit delimiter (type 35) and an unknown SEI payload type are
    // both no-ops; the HDR SEI around them still applies.
    let (s, _) = run(
        4113,
        &[
            vps(0),
            sps(&SpsConfig::default()),
            pps(0, 0, false, 0),
            nal(35, &{
                let mut w = Writer::new();
                w.byte(0x80);
                w
            }),
            sei_nal(&[
                sei_message(100, &[1, 2, 3]), // unknown payload type → default skip
                sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
                sei_message(144, &light_level_payload(1033, 311)),
            ]),
            slice(19, 0, 2),
        ],
    );
    let desc = s.description();
    assert!(desc.contains(" / HDR10 / "), "{desc}");
    assert!(desc.contains("Maximum Content Light Level: 1033"));
}

#[test]
fn a_trailing_start_code_with_no_nal_body_ends_the_loop() {
    // A four-byte start code whose last byte is the final buffer byte is found,
    // but leaves the cursor at the end with no NAL header — the scan stops.
    // Must not panic or hang.
    let data = [0xFF, 0xFF, 0x00, 0x00, 0x00, 0x01];
    let mut b = buf(&data);
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::HevcVideo;
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    assert!(!s.base.is_initialized);
}

#[test]
fn post_init_skips_parameter_sets_but_still_collects_hdr_sei() {
    // First scan initialises with no HDR SEI (just the colour line). The second
    // access unit's VPS/SPS/PPS hit the post-init early returns — so the SPS's
    // different profile is ignored — but its HDR SEIs are still collected and
    // fold into the format info (the sparse-metadata case).
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::HevcVideo;
    s.base.pid = Pid::new(4113);
    let mut b1 = buffer_of(&[
        vps(0),
        sps(&SpsConfig::default()),
        pps(0, 0, false, 0),
        slice(19, 0, 2),
    ]);
    scan(&mut s, &mut b1, &mut None);
    assert!(s.base.is_initialized);
    assert_eq!(
        s.encoding_profile.as_deref(),
        Some("Main 10 @ Level 5.1 @ High")
    );
    let desc_before = s.description();
    assert!(
        !desc_before.contains("HDR10"),
        "no HDR label yet: {desc_before}"
    );

    let mut b2 = buffer_of(&[
        vps(0),
        sps(&SpsConfig {
            profile_idc: 1,
            ..SpsConfig::default()
        }),
        pps(0, 0, false, 0),
        sei_nal(&hdr_messages_hdr10_plus()),
        slice(19, 0, 0),
    ]);
    let mut tag = None;
    scan(&mut s, &mut b2, &mut tag);
    // The slice tag updates; the post-init SPS is ignored (profile unchanged);
    // the post-init HDR SEIs surface the label and the mastering / light lines.
    assert_eq!(tag.as_deref(), Some("P"));
    assert_eq!(
        s.encoding_profile.as_deref(),
        Some("Main 10 @ Level 5.1 @ High")
    );
    let desc = s.description();
    assert!(desc.contains("HDR10+"), "{desc}");
    assert!(
        desc.contains("Mastering display color primaries: Display P3"),
        "{desc}"
    );
    assert!(
        desc.contains("Maximum Content Light Level: 969 cd/m2"),
        "{desc}"
    );
}

#[test]
fn a_repeated_post_init_hdr_sei_is_not_duplicated() {
    // The same mastering SEI arriving on two access units must leave exactly one
    // mastering fragment — the reassembly clears before rebuilding, so it never
    // grows with every occurrence.
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::HevcVideo;
    s.base.pid = Pid::new(4113);
    let unit = || {
        vec![
            vps(0),
            sps(&SpsConfig::default()),
            pps(0, 0, false, 0),
            sei_nal(&[sei_message(
                137,
                &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1),
            )]),
            slice(19, 0, 2),
        ]
    };
    let mut b1 = buffer_of(&unit());
    scan(&mut s, &mut b1, &mut None);
    let mut b2 = buffer_of(&unit());
    scan(&mut s, &mut b2, &mut None);
    let desc = s.description();
    assert_eq!(
        desc.matches("Mastering display color primaries").count(),
        1,
        "mastering fragment must appear once: {desc}"
    );
    assert_eq!(
        desc.matches("4:2:0").count(),
        1,
        "no fragment duplicated: {desc}"
    );
}

#[test]
fn an_hdr10_plus_stream_without_a_mastering_display_is_labelled_hdr10_plus() {
    // A valid HDR10+ stream (ST 2094-40 T.35) that carries no static mastering
    // display SEI still earns the HDR10+ label — the label rides on the dynamic
    // metadata, not on a mastering SEI.
    let (s, _) = hdr_unit_with(4113, &[sei_message(4, &hdr10_plus_payload())]);
    let desc = s.description();
    assert!(desc.contains("HDR10+"), "{desc}");
    assert!(
        !desc.contains("Mastering display"),
        "no mastering line exists: {desc}"
    );
    assert!(desc.contains("10 bits / HDR10+ / Limited Range"), "{desc}");
}

/// Whether the walk goes on in a `len`-byte buffer from `pos` on.
fn should_continue(len: usize, pos: i64, is_initialized: bool, frame_type_read: bool) -> bool {
    let mut b = buf(&vec![0_u8; len]);
    b.seek(pos, SeekOrigin::Begin);
    has_nal_left(&b, is_initialized && frame_type_read)
}

#[test]
fn scan_should_continue_guards_position_and_init() {
    // Position strictly below length-3 with work left → keep scanning.
    assert!(should_continue(10, 0, false, false));
    // At exactly length-3 the `<` boundary stops (`<=` would not).
    assert!(!should_continue(10, 7, false, false));
    // An uninitialised stream keeps going even once a frame type is read.
    assert!(should_continue(10, 0, false, true));
    // An initialised stream stops as soon as a frame type is read (pins the
    // `!is_initialized` term — deleting the `!` would keep scanning).
    assert!(!should_continue(10, 0, true, true));
    // An initialised stream not yet frame-typed keeps scanning.
    assert!(should_continue(10, 0, true, false));
}

/// Runs [`find_start_code`] over `data` and returns `(found, position)`.
fn find_start(data: &[u8]) -> (bool, usize) {
    let mut b = buf(data);
    let found = find_start_code(&mut b, false);
    (found, b.position())
}

#[test]
fn find_start_code_locates_three_and_four_byte_codes() {
    // Three-byte `00 00 01` → cursor just past it.
    assert_eq!(
        find_start(&[0x00, 0x00, 0x01, 0xAA, 0xBB, 0xCC, 0xDD]),
        (true, 3)
    );
    // Four-byte `00 00 00 01` → cursor just past it.
    assert_eq!(
        find_start(&[0x00, 0x00, 0x00, 0x01, 0xAA, 0xBB, 0xCC, 0xDD]),
        (true, 4)
    );
    // A leading non-zero byte before a three-byte code.
    assert_eq!(
        find_start(&[0xFF, 0x00, 0x00, 0x01, 0xAA, 0xBB, 0xCC]),
        (true, 4)
    );
}

#[test]
fn find_start_code_rejects_near_miss_byte_patterns() {
    // None of these contains a real `00 00 01`; only a wrong byte comparison
    // in the four-byte probe (`00 00 00 01`) would spuriously match them.
    assert!(!find_start(&[0x00, 0x00, 0x00, 0x02, 0xFF, 0xFF, 0xFF, 0xFF]).0); // b3 != 1
    assert!(!find_start(&[0x00, 0x00, 0x02, 0x01, 0xFF, 0xFF, 0xFF, 0xFF]).0); // b2 != 0
    assert!(!find_start(&[0x00, 0x02, 0x00, 0x01, 0xFF, 0xFF, 0xFF, 0xFF]).0); // b1 != 0
}

/// Runs [`probe_start_code`] over `data`, returning `(result, position)`.
fn probe(data: &[u8]) -> (Option<usize>, usize) {
    let mut b = buf(data);
    let result = probe_start_code(&mut b);
    (result, b.position())
}

#[test]
fn probe_start_code_classifies_each_byte() {
    // The two real start codes, cursor left just past them.
    assert_eq!(probe(&[0x00, 0x00, 0x00, 0x01, 0xAA]), (Some(4), 4));
    assert_eq!(probe(&[0x00, 0x00, 0x01, 0xAA]), (Some(3), 3));
    // Each near-miss is one byte off the pattern; a wrong comparison in the
    // four- or three-byte probe would spuriously match it.
    assert_eq!(probe(&[0xFF, 0x00, 0x00, 0x01, 0xAA]).0, None); // 4-byte byte 0
    assert_eq!(probe(&[0x00, 0xFF, 0x00, 0x01, 0xAA]).0, None); // 4-byte byte 1
    assert_eq!(probe(&[0x00, 0x00, 0xFF, 0x01, 0xAA]).0, None); // 4-byte byte 2
    assert_eq!(probe(&[0x00, 0x00, 0x00, 0xFF, 0xAA]).0, None); // 4-byte byte 3
    assert_eq!(probe(&[0xFF, 0x00, 0x01, 0xAA]).0, None); // 3-byte byte 0
    assert_eq!(probe(&[0x00, 0xFF, 0x01, 0xAA]).0, None); // 3-byte byte 1
    assert_eq!(probe(&[0x00, 0x00, 0xFF, 0xAA]).0, None); // 3-byte byte 2
}
