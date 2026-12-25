use super::*;
use crate::bits::testing::{buf, pack};
use crate::stream::TsStreamType;

/// A fresh DTS audio stream.
fn stream() -> TsAudioStream {
    let mut s = TsAudioStream::default();
    s.base.stream_type = TsStreamType::DtsAudio;
    s
}

/// One DTS core frame: the `0x7FFE8001` sync followed by the header fields up to
/// the channel-count base, plus zero tail padding. `crc_present` 0 keeps the
/// 16-bit CRC field absent.
#[expect(clippy::too_many_arguments, reason = "one per header field")]
fn dts_frame(
    crc_present: u64,
    frame_size: u64,
    sample_rate_code: u64,
    bit_rate_code: u64,
    ext_coding: u64,
    lfe: u64,
    source_pcm_res: u64,
    dialog_norm: u64,
    total_ch_base: u64,
) -> Vec<u8> {
    let mut f: Vec<(u64, u32)> = vec![
        (0x7FFE_8001, 32),
        (0, 6),
        (crc_present, 1),
        (0, 7),
        (frame_size, 14),
        (0, 6),
        (sample_rate_code, 4),
        (bit_rate_code, 5),
        (0, 8),
        (ext_coding, 1),
        (0, 1),
        (lfe, 2),
        (0, 1),
    ];
    if crc_present == 1 {
        f.push((0, 16));
    }
    f.push((0, 7));
    f.push((source_pcm_res, 3));
    f.push((0, 2));
    f.push((dialog_norm, 4));
    f.push((0, 4));
    f.push((total_ch_base, 3));
    f.push((0, 64));
    pack(&f)
}

/// Runs [`scan`] over the bytes and returns the mutated stream.
fn run(bytes: &[u8], bitrate: i64) -> TsAudioStream {
    let mut s = stream();
    let mut b = buf(bytes);
    let mut tag = None;
    scan(&mut s, &mut b, bitrate, &mut tag);
    assert_eq!(tag, None, "the DTS core never sets the tag");
    s
}

#[test]
fn core_5_1_48k_1536_kbps_matches_the_embedded_core_line() {
    // The DTS core line embedded in every DTS-HD MA `desc` (the 16-bit variant
    // from a real disc sample): 5.1 / 48 kHz / 1536 kbps. Code 24 is the
    // spec/FFmpeg rate (ETSI TS 102 114); BDInfo historically printed 1509.
    // sample_rate 13 → 48 kHz, bit_rate 24 → 1536000, pcmr 0 → 16-bit (not -ES),
    // total_ch_base 4 (+1) → 5 channels, lfe on.
    let s = run(&dts_frame(0, 100, 13, 24, 0, 1, 0, 0, 4), 0);
    assert_eq!(s.sample_rate, 48_000);
    assert_eq!(s.channel_count, 5);
    assert_eq!(s.lfe, 1);
    assert_eq!(s.bit_depth, 16);
    assert_eq!(s.dial_norm, 0);
    assert_eq!(s.base.bit_rate, 1_536_000);
    assert_eq!(s.audio_mode, TsAudioMode::Unknown);
    assert!(s.base.is_initialized);
    assert!(!s.base.is_vbr);
    assert_eq!(s.codec_short_name(), "DTS");
    assert_eq!(s.codec_name(), "DTS Audio");
    assert_eq!(s.description(), "5.1 / 48 kHz /  1536 kbps / 16-bit");
}

#[test]
fn core_24bit_es_and_dialnorm() {
    // pcmr 5 → 24-bit and odd → DTS-ES `Extended`; pcmr 5 is bit-depth 24.
    // dialog_norm 6 → DN -6. sample_rate 13 → 48 kHz, total_ch_base 1 (+1) → 2.
    let s = run(&dts_frame(0, 100, 13, 24, 0, 0, 5, 6, 1), 0);
    assert_eq!(s.bit_depth, 24);
    assert_eq!(s.audio_mode, TsAudioMode::Extended);
    assert_eq!(s.lfe, 0);
    assert_eq!(s.channel_count, 2);
    assert_eq!(s.dial_norm, -6);
    assert_eq!(s.codec_short_name(), "DTS-ES");
    assert_eq!(s.codec_name(), "DTS-ES Audio");
    // The `-ES` channel suffix and the DN tag both render.
    assert_eq!(
        s.description(),
        "2.0-ES / 48 kHz /  1536 kbps / 24-bit / DN -6dB"
    );
}

#[test]
fn core_24bit_non_es_uses_even_pcmr() {
    // pcmr 6 → 24-bit but even → not Extended (the 24-bit DTS core seen on
    // real discs). ext_coding 1 adds one to the channel total.
    let s = run(&dts_frame(0, 100, 13, 24, 1, 1, 6, 0, 3), 0);
    assert_eq!(s.bit_depth, 24);
    assert_eq!(s.audio_mode, TsAudioMode::Unknown);
    // total = 3 + 1 + ext_coding(1) = 5.
    assert_eq!(s.channel_count, 5);
    assert_eq!(s.description(), "5.1 / 48 kHz /  1536 kbps / 24-bit");
}

#[test]
fn crc_present_skips_the_extra_field() {
    // crc_present 1 → the 16-bit CRC field is consumed; the header still aligns
    // and the same fields decode (5.1 / 48 kHz / 1536 kbps / 16-bit).
    let s = run(&dts_frame(1, 100, 13, 24, 0, 1, 0, 0, 4), 0);
    assert_eq!(s.sample_rate, 48_000);
    assert_eq!(s.channel_count, 5);
    assert_eq!(s.bit_depth, 16);
    assert_eq!(s.base.bit_rate, 1_536_000);
}

#[test]
fn sample_rate_codes() {
    let rate = |code| run(&dts_frame(0, 100, code, 24, 0, 0, 0, 0, 1), 0).sample_rate;
    assert_eq!(rate(1), 8_000);
    assert_eq!(rate(8), 44_100);
    assert_eq!(rate(13), 48_000);
    assert_eq!(rate(15), 192_000);
    // A reserved code (4) yields 0.
    assert_eq!(rate(4), 0);
}

#[test]
fn lfe_field_is_clamped_to_zero_or_one() {
    // Any nonzero `lfe` field → LFE 1; zero → LFE 0.
    assert_eq!(run(&dts_frame(0, 100, 13, 24, 0, 0, 0, 0, 1), 0).lfe, 0);
    assert_eq!(run(&dts_frame(0, 100, 13, 24, 0, 1, 0, 0, 1), 0).lfe, 1);
    assert_eq!(run(&dts_frame(0, 100, 13, 24, 0, 3, 0, 0, 1), 0).lfe, 1);
}

#[test]
fn frame_size_boundary_at_95() {
    // < 95 → early return (untouched); >= 95 → parsed.
    let small = run(&dts_frame(0, 94, 13, 24, 0, 1, 0, 0, 4), 0);
    assert!(!small.base.is_initialized);
    assert_eq!(small.channel_count, 0);
    let boundary = run(&dts_frame(0, 95, 13, 24, 0, 1, 0, 0, 4), 0);
    assert!(boundary.base.is_initialized);
    assert_eq!(boundary.channel_count, 5);
    let big = run(&dts_frame(0, 16_383, 13, 24, 0, 1, 0, 0, 4), 0);
    assert!(big.base.is_initialized);
}

#[test]
fn source_pcm_res_out_of_range_returns() {
    // pcmr 7 is past the 7-entry bit-depth table → early return (untouched).
    let s = run(&dts_frame(0, 100, 13, 24, 0, 1, 7, 0, 4), 0);
    assert!(!s.base.is_initialized);
    assert_eq!(s.bit_depth, 0);
    assert_eq!(s.channel_count, 0);
    // pcmr 6 (the largest in-range code) parses normally.
    let ok = run(&dts_frame(0, 100, 13, 24, 0, 1, 6, 0, 4), 0);
    assert!(ok.base.is_initialized);
    assert_eq!(ok.bit_depth, 24);
}

#[test]
fn bit_rate_open_marker_uses_the_measured_rate() {
    // rate code 29 → marker 1 (open). With a measured bitrate it is adopted and
    // the stream initializes CBR; without one the rate stays 0 and the stream is
    // left uninitialized.
    let with = run(&dts_frame(0, 100, 13, 29, 0, 1, 0, 0, 4), 768_000);
    assert_eq!(with.base.bit_rate, 768_000);
    assert!(with.base.is_initialized);
    assert!(!with.base.is_vbr);

    let without = run(&dts_frame(0, 100, 13, 29, 0, 1, 0, 0, 4), 0);
    assert_eq!(without.base.bit_rate, 0);
    assert!(!without.base.is_initialized);
}

#[test]
fn bit_rate_variable_and_lossless_markers_are_vbr() {
    // rate codes 30 / 31 → markers 2 / 3 (variable / lossless) → VBR, init.
    for code in [30_u64, 31] {
        let s = run(&dts_frame(0, 100, 13, code, 0, 1, 0, 0, 4), 0);
        assert!(s.base.is_vbr, "rate code {code} is VBR");
        assert!(s.base.is_initialized);
    }
}

#[test]
fn bit_rate_fixed_rate_is_cbr() {
    // A fixed nominal rate (code 14 → 640000) → CBR, init.
    let s = run(&dts_frame(0, 100, 13, 14, 0, 1, 0, 0, 4), 0);
    assert_eq!(s.base.bit_rate, 640_000);
    assert!(!s.base.is_vbr);
    assert!(s.base.is_initialized);
}

#[test]
fn rejects_missing_sync_and_already_initialized() {
    // No DTS sync anywhere → untouched.
    let s = run(&[0x00, 0x11, 0x22, 0x33, 0x44, 0x55], 0);
    assert!(!s.base.is_initialized);
    assert_eq!(s.channel_count, 0);

    // An already-initialized stream returns immediately.
    let mut s = stream();
    s.base.is_initialized = true;
    let mut b = buf(&dts_frame(0, 100, 13, 24, 0, 1, 0, 0, 4));
    scan(&mut s, &mut b, 0, &mut None);
    assert_eq!(s.channel_count, 0);
}
