use super::*;
use crate::stream::{Pid, TsDescriptor, TsStreamType};

/// Builds an audio stream of `stream_type` with the given codec-derived fields,
/// leaving everything else at its default.
fn audio(
    stream_type: TsStreamType,
    channel_count: i32,
    lfe: i32,
    sample_rate: i32,
    bit_rate: i64,
) -> TsAudioStream {
    TsAudioStream {
        base: TsStreamBase {
            stream_type,
            bit_rate,
            ..TsStreamBase::default()
        },
        channel_count,
        lfe,
        sample_rate,
        ..TsAudioStream::default()
    }
}

#[test]
fn ts_clone_copies_the_reset_subset() {
    let mut inner = audio(TsStreamType::Ac3Audio, 5, 1, 48_000, 640_000);
    inner.dial_norm = -31;
    let mut src = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 1234);
    src.bit_depth = 16;
    src.audio_mode = TsAudioMode::Surround;
    src.channel_layout = TsChannelLayout::ChannellayoutMulti;
    src.has_extensions = true; // deliberately NOT carried by ts_clone
    src.base.pid = Pid::new(0x1100);
    src.base.descriptors = Some(vec![TsDescriptor::new(0x05, 3)]);
    src.base.is_vbr = true;
    src.base.is_initialized = true;
    src.base.set_language_code("eng");
    src.base.payload_bytes = 999; // a base demux counter NOT carried by ts_clone
    src.ext_data = Some("MPEG 1 Layer III".to_owned()); // carried by ts_clone
    src.core_stream = Some(Box::new(inner));

    let clone = src.ts_clone();
    // Carried fields (the identity subset).
    assert_eq!(clone.base.pid, Pid::new(0x1100));
    assert_eq!(
        clone.base.descriptors,
        Some(vec![TsDescriptor::new(0x05, 3)])
    );
    assert_eq!(clone.base.stream_type, TsStreamType::Ac3TrueHdAudio);
    assert_eq!(clone.base.bit_rate, 1234);
    assert!(clone.base.is_vbr && clone.base.is_initialized);
    assert_eq!(clone.base.language_code(), Some("eng"));
    assert_eq!(clone.base.language_name.as_deref(), Some("English"));
    assert_eq!(
        (
            clone.channel_count,
            clone.lfe,
            clone.sample_rate,
            clone.bit_depth
        ),
        (7, 1, 48_000, 16)
    );
    assert_eq!(clone.audio_mode, TsAudioMode::Surround);
    assert_eq!(clone.channel_layout, TsChannelLayout::ChannellayoutMulti);
    assert_eq!(clone.ext_data.as_deref(), Some("MPEG 1 Layer III"));
    // NOT carried: has_extensions resets to false; base counters reset.
    assert!(!clone.has_extensions);
    assert_eq!(clone.base.payload_bytes, 0);
    // The core is deep-cloned (recursive ts_clone).
    let core = clone.core_stream.expect("core cloned");
    assert_eq!((core.channel_count, core.lfe, core.dial_norm), (5, 1, -31));
    assert_eq!(core.base.bit_rate, 640_000);

    // No language code / no core / no ext_data → those branches stay None.
    let bare = audio(TsStreamType::Ac3Audio, 2, 0, 48_000, 0).ts_clone();
    assert_eq!(bare.base.language_code(), None);
    assert!(bare.core_stream.is_none());
    assert_eq!(bare.ext_data, None);
}

#[test]
fn convert_sample_rate_maps_each_code() {
    assert_eq!(
        TsAudioStream::convert_sample_rate(TsSampleRate::Samplerate48),
        48_000
    );
    assert_eq!(
        TsAudioStream::convert_sample_rate(TsSampleRate::Samplerate96),
        96_000
    );
    assert_eq!(
        TsAudioStream::convert_sample_rate(TsSampleRate::Samplerate48_96),
        96_000
    );
    assert_eq!(
        TsAudioStream::convert_sample_rate(TsSampleRate::Samplerate192),
        192_000
    );
    assert_eq!(
        TsAudioStream::convert_sample_rate(TsSampleRate::Samplerate48_192),
        192_000
    );
    assert_eq!(TsAudioStream::convert_sample_rate(TsSampleRate::Unknown), 0);
}
