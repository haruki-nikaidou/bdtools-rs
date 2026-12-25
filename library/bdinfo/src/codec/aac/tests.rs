use super::*;
use crate::bits::testing::{buf, pack};
use crate::stream::TsStreamType;

/// The ADTS fixed-header field sequence for the given `version`/`profile`/
/// `sr_idx`/`chan` (sync, then the fixed header up through `home`), padded.
fn aac_frame(version: u64, profile: u64, sr_idx: u64, chan: u64) -> Vec<u8> {
    pack(&[
        (0xFFF, 12),  // sync word
        (version, 1), // audioVersionID
        (0, 2),       // layer index
        (0, 1),       // protection absent
        (profile, 2), // profileObjectType
        (sr_idx, 4),  // samplingRateIndex
        (0, 1),       // private bit
        (chan, 3),    // channelMode
        (0, 1),       // original bit
        (0, 1),       // home
        (0, 16),      // padding
    ])
}

/// Runs [`scan`] over an AAC frame and returns the mutated stream.
fn run(
    stream_type: TsStreamType,
    version: u64,
    profile: u64,
    sr_idx: u64,
    chan: u64,
) -> TsAudioStream {
    let mut s = TsAudioStream::default();
    s.base.stream_type = stream_type;
    let mut b = buf(&aac_frame(version, profile, sr_idx, chan));
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    assert_eq!(tag, None, "AAC never sets the tag");
    s
}

#[test]
fn decodes_mpeg4_aac_lc_stereo() {
    // version 0 (MPEG-4), profile 1 (LC), sr index 3 (48 kHz), channel mode 2.
    let s = run(TsStreamType::Mpeg4AacAudio, 0, 1, 3, 2);
    assert_eq!(s.sample_rate, 48_000);
    assert_eq!(s.channel_count, 2);
    assert_eq!(s.lfe, 0);
    assert_eq!(s.audio_mode, TsAudioMode::Stereo);
    assert_eq!(s.ext_data.as_deref(), Some("MPEG-4 AAC LC"));
    assert!(s.base.is_vbr);
    assert!(s.base.is_initialized);
    assert_eq!(s.codec_short_name(), "MPEG-4 AAC");
    // codec_name() for the MPEG/AAC types is the ext_data string.
    assert_eq!(s.codec_name(), "MPEG-4 AAC LC");
    assert_eq!(s.description(), "2.0 / 48 kHz");
}

#[test]
fn audio_version_and_profile_compose_extended_data() {
    // version 1 → "MPEG-2"; each 2-bit profile reachable by the scan.
    assert_eq!(
        run(TsStreamType::Mpeg2AacAudio, 1, 0, 3, 2)
            .ext_data
            .as_deref(),
        Some("MPEG-2 AAC Main")
    );
    assert_eq!(
        run(TsStreamType::Mpeg4AacAudio, 0, 0, 3, 2)
            .ext_data
            .as_deref(),
        Some("MPEG-4 AAC Main")
    );
    assert_eq!(
        run(TsStreamType::Mpeg4AacAudio, 0, 2, 3, 2)
            .ext_data
            .as_deref(),
        Some("MPEG-4 AAC SSR")
    );
    assert_eq!(
        run(TsStreamType::Mpeg4AacAudio, 0, 3, 3, 2)
            .ext_data
            .as_deref(),
        Some("MPEG-4 AAC LTP")
    );
    // The MPEG-2 AAC type reports its own short name.
    assert_eq!(
        run(TsStreamType::Mpeg2AacAudio, 1, 1, 3, 2).codec_short_name(),
        "MPEG-2 AAC"
    );
}

#[test]
fn channel_mode_maps_count_mode_and_lfe() {
    // (channel mode, expected count, expected LFE, expected audio mode).
    let cases = [
        (0_u64, 0_i32, 0_i32, TsAudioMode::Unknown),
        (1, 1, 0, TsAudioMode::Mono),
        (2, 2, 0, TsAudioMode::Stereo),
        (3, 3, 0, TsAudioMode::Extended),
        (4, 4, 0, TsAudioMode::Surround),
        (5, 5, 0, TsAudioMode::Surround),
        (6, 6, 0, TsAudioMode::Surround),
        // Mode 7: AAC_CHANNELS[7] = 8, decremented to 7 with LFE on (the `== 7` arm).
        (7, 7, 1, TsAudioMode::Surround),
    ];
    for (chan, count, lfe, mode) in cases {
        let s = run(TsStreamType::Mpeg4AacAudio, 0, 1, 3, chan);
        assert_eq!(
            (s.channel_count, s.lfe),
            (count, lfe),
            "channel mode {chan}"
        );
        assert_eq!(s.audio_mode, mode, "channel mode {chan}");
    }
}

#[test]
fn sample_rate_index_folds_reserved_codes_to_zero() {
    // The first/last meaningful codes and the reserved 13–15 (all → 0).
    assert_eq!(
        run(TsStreamType::Mpeg4AacAudio, 0, 1, 0, 2).sample_rate,
        96_000
    );
    assert_eq!(
        run(TsStreamType::Mpeg4AacAudio, 0, 1, 12, 2).sample_rate,
        7_350
    );
    assert_eq!(run(TsStreamType::Mpeg4AacAudio, 0, 1, 13, 2).sample_rate, 0);
    assert_eq!(run(TsStreamType::Mpeg4AacAudio, 0, 1, 14, 2).sample_rate, 0);
    assert_eq!(run(TsStreamType::Mpeg4AacAudio, 0, 1, 15, 2).sample_rate, 0);
}

#[test]
fn profile_name_covers_every_arm() {
    assert_eq!(profile_name(0), "AAC Main");
    assert_eq!(profile_name(1), "AAC LC");
    assert_eq!(profile_name(2), "AAC SSR");
    assert_eq!(profile_name(3), "AAC LTP");
    assert_eq!(profile_name(16), "ER AAC LC");
    assert_eq!(profile_name(18), "ER AAC LTP");
    assert_eq!(profile_name(36), "SLS");
    assert_eq!(profile_name(99), "");
}

#[test]
fn rejects_bad_sync_and_initialized_streams() {
    // Wrong sync word → untouched.
    let s = run(TsStreamType::Mpeg4AacAudio, 0, 1, 3, 2);
    assert!(s.base.is_initialized); // (sanity: the good frame initializes)
    let mut s = TsAudioStream::default();
    s.base.stream_type = TsStreamType::Mpeg4AacAudio;
    let mut b = buf(&pack(&[(0xFFE, 12), (0, 28)])); // sync 0xFFE ≠ 0xFFF
    scan(&mut s, &mut b, &mut None);
    assert!(!s.base.is_initialized);
    assert_eq!(s.ext_data, None);

    // An already-initialized stream returns immediately without parsing.
    let mut s = TsAudioStream::default();
    s.base.stream_type = TsStreamType::Mpeg4AacAudio;
    s.base.is_initialized = true;
    let mut b = buf(&aac_frame(0, 1, 3, 2));
    scan(&mut s, &mut b, &mut None);
    assert_eq!(s.channel_count, 0); // never parsed
    assert_eq!(s.ext_data, None);
}
