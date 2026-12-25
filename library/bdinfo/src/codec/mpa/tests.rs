use super::*;
use crate::bits::testing::{buf, pack};
use crate::stream::TsStreamType;

/// The MPEG-audio frame header field sequence (sync, then version/layer/…/
/// emphasis), padded.
fn mpa_frame(version: u64, layer: u64, bitrate: u64, sr: u64, chan: u64) -> Vec<u8> {
    pack(&[
        (0x7FF, 11),  // sync word (<< 5 == 0xFFE0)
        (version, 2), // audioVersionID
        (layer, 2),   // layerIndex
        (0, 1),       // protected bit
        (bitrate, 4), // bitrateIndex
        (sr, 2),      // samplingRateIndex
        (0, 1),       // padding
        (0, 1),       // private bit
        (chan, 2),    // channelMode
        (0, 2),       // mode extension
        (0, 1),       // copyright
        (0, 1),       // original
        (0, 2),       // emphasis
        (0, 13),      // padding tail (non-byte-aligned: exercises the partial byte)
    ])
}

/// Runs [`scan`] over an MPA frame and returns the mutated stream.
fn run(
    stream_type: TsStreamType,
    version: u64,
    layer: u64,
    bitrate: u64,
    sr: u64,
    chan: u64,
) -> TsAudioStream {
    let mut s = TsAudioStream::default();
    s.base.stream_type = stream_type;
    let mut b = buf(&mpa_frame(version, layer, bitrate, sr, chan));
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    assert_eq!(tag, None, "MPA never sets the tag");
    s
}

#[test]
fn decodes_mpeg1_layer3_stereo() {
    // version 3 (MPEG 1), layer 1 (Layer III), bitrate index 9 (128 kbps),
    // sample index 1 (48 kHz), channel mode 0 (Stereo).
    let s = run(TsStreamType::Mpeg1Audio, 3, 1, 9, 1, 0);
    assert_eq!(s.base.bit_rate, 128_000);
    assert_eq!(s.sample_rate, 48_000);
    assert_eq!(s.channel_count, 2);
    assert_eq!(s.lfe, 0);
    assert_eq!(s.audio_mode, TsAudioMode::Stereo);
    assert_eq!(s.ext_data.as_deref(), Some("MPEG 1 Layer III"));
    assert!(!s.base.is_vbr);
    assert!(s.base.is_initialized);
    assert_eq!(s.codec_short_name(), "MP1");
    assert_eq!(s.codec_name(), "MPEG 1 Layer III");
    assert_eq!(s.description(), "2.0 / 48 kHz /   128 kbps");
}

#[test]
fn version_and_layer_select_rates_and_labels() {
    // MPEG 2.5, Layer I, bitrate index 1 (32 kbps), sample index 0 (11025 Hz).
    let s = run(TsStreamType::Mpeg2Audio, 0, 3, 1, 0, 3);
    assert_eq!(s.base.bit_rate, 32_000);
    assert_eq!(s.sample_rate, 11_025);
    assert_eq!(s.ext_data.as_deref(), Some("MPEG 2.5 Layer I"));
    assert_eq!(s.codec_short_name(), "MP2");
    // MPEG 2, Layer II, bitrate index 14 (160 kbps for V2 LII), sample 2 (16 kHz).
    let s = run(TsStreamType::Mpeg2Audio, 2, 2, 14, 2, 0);
    assert_eq!(s.base.bit_rate, 160_000);
    assert_eq!(s.sample_rate, 16_000);
    assert_eq!(s.ext_data.as_deref(), Some("MPEG 2 Layer II"));
    // Reserved version 1 → zero rate / labels "Unknown MPEG Unknown Layer".
    let s = run(TsStreamType::Mpeg1Audio, 1, 0, 5, 1, 0);
    assert_eq!(s.base.bit_rate, 0);
    assert_eq!(s.sample_rate, 0);
    assert_eq!(s.ext_data.as_deref(), Some("Unknown MPEG Unknown Layer"));
}

#[test]
fn channel_mode_maps_count_mode_and_description_tags() {
    // (channel mode, expected count, expected mode, expected desc tail).
    let cases = [
        (
            0_u64,
            2_i32,
            TsAudioMode::Stereo,
            "2.0 / 48 kHz /   128 kbps",
        ),
        (
            1,
            2,
            TsAudioMode::JointStereo,
            "2.0 / 48 kHz /   128 kbps / Joint Stereo",
        ),
        (
            2,
            2,
            TsAudioMode::DualMono,
            "2.0 / 48 kHz /   128 kbps / Dual Mono",
        ),
        (3, 1, TsAudioMode::Mono, "1.0 / 48 kHz /   128 kbps"),
    ];
    for (chan, count, mode, desc) in cases {
        let s = run(TsStreamType::Mpeg1Audio, 3, 1, 9, 1, chan);
        assert_eq!(s.channel_count, count, "channel mode {chan}");
        assert_eq!(s.lfe, 0, "channel mode {chan}");
        assert_eq!(s.audio_mode, mode, "channel mode {chan}");
        assert_eq!(s.description(), desc, "channel mode {chan}");
    }
}

#[test]
fn rejects_bad_sync_and_initialized_streams() {
    // Wrong sync word (top 11 bits not all set) → untouched.
    let mut s = TsAudioStream::default();
    s.base.stream_type = TsStreamType::Mpeg1Audio;
    let mut b = buf(&pack(&[(0x7FE, 11), (0, 21)])); // 0x7FE << 5 ≠ 0xFFE0
    scan(&mut s, &mut b, &mut None);
    assert!(!s.base.is_initialized);
    assert_eq!(s.ext_data, None);

    // An already-initialized stream returns immediately without parsing.
    let mut s = TsAudioStream::default();
    s.base.stream_type = TsStreamType::Mpeg1Audio;
    s.base.is_initialized = true;
    let mut b = buf(&mpa_frame(3, 1, 9, 1, 0));
    scan(&mut s, &mut b, &mut None);
    assert_eq!(s.channel_count, 0); // never parsed
    assert_eq!(s.ext_data, None);
}
