use super::*;
use crate::bits::testing::buf;
use crate::stream::{TsAspectRatio, TsFrameRate, TsStreamType, TsVideoFormat};

/// A fresh VC-1 video stream.
fn stream() -> TsVideoStream {
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::Vc1Video;
    s
}

/// Runs [`scan`] over `data` and returns `(stream, tag)`.
fn run(data: &[u8]) -> (TsVideoStream, Option<String>) {
    let mut s = stream();
    let mut b = buf(data);
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    (s, tag)
}

/// A sequence header (`00 00 01 0F`). `profile_byte` is read at countdown step 5
/// (its top two bits select Advanced/Main, bits 3..=5 the level); `case0_byte`
/// is read at step 0 (bit 6 sets interlaced). The `0x00` filler in between never
/// re-forms a start code over the rolling window.
fn sequence_header(profile_byte: u8, case0_byte: u8) -> Vec<u8> {
    vec![
        0x00,
        0x00,
        0x01,
        0x0F,
        profile_byte,
        0x00,
        0x00,
        0x00,
        0x00,
        case0_byte,
    ]
}

/// A frame header (`00 00 01 0D`) whose first picture byte is `a` (the rest
/// zero), so the rolling window at decode time is `a << 24`.
fn frame_header(a: u8) -> Vec<u8> {
    vec![0x00, 0x00, 0x01, 0x0D, a, 0x00, 0x00, 0x00]
}

#[test]
fn sequence_header_advanced_profile_sets_encoding_profile() {
    // 0xD8 → top bits 11 (Advanced), bits 3..=5 = 011 (level 3).
    let (s, _) = run(&sequence_header(0xD8, 0x00));
    assert_eq!(s.encoding_profile.as_deref(), Some("Advanced Profile 3"));
    assert!(s.base.is_vbr);
    assert!(s.base.is_initialized);
}

#[test]
fn sequence_header_main_profile_and_level_extraction() {
    // Top bits != 11 → Main Profile; bits 3..=5 give the level.
    let (s, _) = run(&sequence_header(0x18, 0x00)); // 00 → Main, level 3
    assert_eq!(s.encoding_profile.as_deref(), Some("Main Profile 3"));
    let (s, _) = run(&sequence_header(0x48, 0x00)); // 01 → Main, level 1
    assert_eq!(s.encoding_profile.as_deref(), Some("Main Profile 1"));
    let (s, _) = run(&sequence_header(0xC8, 0x00)); // 11 → Advanced, level 1
    assert_eq!(s.encoding_profile.as_deref(), Some("Advanced Profile 1"));
}

#[test]
fn sequence_header_with_clpi_metadata_matches_the_expected_vc1_desc() {
    // encoding_profile from the codec; resolution/rate/aspect from CLPI
    // reproduce the desc of a real VC-1 disc sample (PID 4113).
    let mut s = stream();
    s.set_video_format(TsVideoFormat::Videoformat1080p);
    s.set_frame_rate(TsFrameRate::Framerate23_976);
    s.aspect_ratio = TsAspectRatio::Aspect16_9;
    let mut b = buf(&sequence_header(0xD8, 0x00));
    scan(&mut s, &mut b, &mut None);
    assert_eq!(
        s.description(),
        "1080p / 23.976 fps / 16:9 / Advanced Profile 3"
    );
    assert_eq!(s.codec_short_name(), "VC-1");
    assert_eq!(s.codec_name(), "VC-1 Video");
}

#[test]
fn progressive_frame_header_picture_types() {
    // Progressive: picture_type nibble = the top nibble of the first byte.
    // 0..=7 → P, 8..=11 → B, 12..=13 → I, 14 → BI, 15 → cleared.
    assert_eq!(run(&frame_header(0x00)).1.as_deref(), Some("P")); // nibble 0
    assert_eq!(run(&frame_header(0x80)).1.as_deref(), Some("B")); // nibble 8
    assert_eq!(run(&frame_header(0xC0)).1.as_deref(), Some("I")); // nibble 12
    assert_eq!(run(&frame_header(0xE0)).1.as_deref(), Some("BI")); // nibble 14
    assert_eq!(run(&frame_header(0xF0)).1, None); // nibble 15 → tag cleared
}

#[test]
fn interlaced_frame_header_uses_the_interlaced_picture_bits() {
    // A sequence header with case0 bit 6 set makes the stream interlaced (and
    // initialised). A first picture byte of 0x40 decodes to B under the
    // interlaced bit-31-clear path but would be P under the progressive path —
    // proving the interlaced branch is taken.
    let mut data = sequence_header(0xD8, 0x40);
    data.extend_from_slice(&frame_header(0x40));
    let (s, tag) = run(&data);
    assert!(s.base.is_initialized);
    assert_eq!(tag.as_deref(), Some("B"));

    // Bit 31 set (first byte >= 0x80) takes the other interlaced sub-branch:
    // 0x80 → P interlaced (would be B progressive).
    let mut data = sequence_header(0xD8, 0x40);
    data.extend_from_slice(&frame_header(0x80));
    assert_eq!(run(&data).1.as_deref(), Some("P"));
}

#[test]
fn interlaced_field_frame_header_uses_the_fixed_fptype() {
    // FCM = "11" (ILACE_FIELD): the top two picture bits are 11, so the 3-bit
    // FPTYPE at bits 29..=27 maps to the field pair's representative type per
    // SMPTE 421M §9.1.1.5 — NOT the unary code the other modes use. The first
    // picture byte's bits 7,6 are the FCM "11"; bits 5,4,3 are the FPTYPE.
    let field_tag = |a: u8| {
        let mut data = sequence_header(0xD8, 0x40); // interlaced + initialised
        data.extend_from_slice(&frame_header(a));
        run(&data).1
    };
    // FPTYPE 000 (I/I) and 001 (I/P) → I; 010 (P/I) and 011 (P/P) → P.
    assert_eq!(field_tag(0xC0).as_deref(), Some("I")); // 1100_0000 → fptype 000
    assert_eq!(field_tag(0xC8).as_deref(), Some("I")); // 1100_1000 → fptype 001
    assert_eq!(field_tag(0xD0).as_deref(), Some("P")); // 1101_0000 → fptype 010
    assert_eq!(field_tag(0xD8).as_deref(), Some("P")); // 1101_1000 → fptype 011
    // FPTYPE 100 (B/B) and 101 (B/BI) → B; 110 (BI/B) and 111 (BI/BI) → BI.
    assert_eq!(field_tag(0xE0).as_deref(), Some("B")); // 1110_0000 → fptype 100
    assert_eq!(field_tag(0xE8).as_deref(), Some("B")); // 1110_1000 → fptype 101
    assert_eq!(field_tag(0xF0).as_deref(), Some("BI")); // 1111_0000 → fptype 110
    assert_eq!(field_tag(0xF8).as_deref(), Some("BI")); // 1111_1000 → fptype 111
    // The same 0xE0/0xF0 bytes decode differently off the field path: progressive
    // 0xE0 → BI and 0xF0 → cleared, proving the FPTYPE branch is the one taken.
    assert_eq!(run(&frame_header(0xE0)).1.as_deref(), Some("BI"));
    assert_eq!(run(&frame_header(0xF0)).1, None);
}

#[test]
fn progressive_after_a_non_interlaced_sequence_header_returns() {
    // case0 bit 6 clear → not interlaced; the header initialises, then the frame
    // header sets the tag and returns. 0x40 → P progressively (proving the
    // interlaced branch was NOT taken, which would give B).
    let mut data = sequence_header(0xD8, 0x00);
    data.extend_from_slice(&frame_header(0x40));
    let (s, tag) = run(&data);
    assert!(s.base.is_initialized);
    assert_eq!(tag.as_deref(), Some("P"));
}

#[test]
fn a_frame_header_before_initialization_sets_the_tag_without_returning() {
    // No sequence header → not initialised: the frame header sets the tag but
    // the loop does not return, so a following sequence header still runs.
    let mut data = frame_header(0x00); // P
    data.extend_from_slice(&sequence_header(0xD8, 0x00));
    let (s, tag) = run(&data);
    assert_eq!(tag.as_deref(), Some("P"));
    assert_eq!(s.encoding_profile.as_deref(), Some("Advanced Profile 3"));
}

#[test]
fn no_start_codes_leaves_the_stream_untouched() {
    let (s, tag) = run(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    assert!(!s.base.is_initialized);
    assert!(s.encoding_profile.is_none());
    assert_eq!(tag, None);
}
