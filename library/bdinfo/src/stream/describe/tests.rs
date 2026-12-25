use super::*;
use crate::stream::{TsFrameRate, TsStreamBase, TsVideoFormat};

/// A video stream of `stream_type` with everything else default.
fn video(stream_type: TsStreamType) -> TsVideoStream {
    let mut stream = TsVideoStream::default();
    stream.base.stream_type = stream_type;
    stream
}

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

/// A graphics stream of `stream_type` with the given codec-derived fields.
fn graphics(
    stream_type: TsStreamType,
    width: i32,
    height: i32,
    captions: i32,
    forced_captions: i32,
) -> TsGraphicsStream {
    TsGraphicsStream {
        base: TsStreamBase {
            stream_type,
            ..TsStreamBase::default()
        },
        width,
        height,
        captions,
        forced_captions,
        ..TsGraphicsStream::default()
    }
}

/// A text-subtitle stream of `stream_type`.
fn text(stream_type: TsStreamType) -> TsTextStream {
    TsTextStream {
        base: TsStreamBase {
            stream_type,
            ..TsStreamBase::default()
        },
    }
}

#[test]
fn stream_type_name_renders_each_display_name() {
    let cases: [(TsStreamType, &str); 23] = [
        (TsStreamType::Unknown, "Unknown"),
        (TsStreamType::Mpeg1Video, "MPEG1_VIDEO"),
        (TsStreamType::Mpeg2Video, "MPEG2_VIDEO"),
        (TsStreamType::AvcVideo, "AVC_VIDEO"),
        (TsStreamType::MvcVideo, "MVC_VIDEO"),
        (TsStreamType::HevcVideo, "HEVC_VIDEO"),
        (TsStreamType::Vc1Video, "VC1_VIDEO"),
        (TsStreamType::Mpeg1Audio, "MPEG1_AUDIO"),
        (TsStreamType::Mpeg2Audio, "MPEG2_AUDIO"),
        (TsStreamType::Mpeg2AacAudio, "MPEG2_AAC_AUDIO"),
        (TsStreamType::Mpeg4AacAudio, "MPEG4_AAC_AUDIO"),
        (TsStreamType::LpcmAudio, "LPCM_AUDIO"),
        (TsStreamType::Ac3Audio, "AC3_AUDIO"),
        (TsStreamType::Ac3PlusAudio, "AC3_PLUS_AUDIO"),
        (
            TsStreamType::Ac3PlusSecondaryAudio,
            "AC3_PLUS_SECONDARY_AUDIO",
        ),
        (TsStreamType::Ac3TrueHdAudio, "AC3_TRUE_HD_AUDIO"),
        (TsStreamType::DtsAudio, "DTS_AUDIO"),
        (TsStreamType::DtsHdAudio, "DTS_HD_AUDIO"),
        (TsStreamType::DtsHdSecondaryAudio, "DTS_HD_SECONDARY_AUDIO"),
        (TsStreamType::DtsHdMasterAudio, "DTS_HD_MASTER_AUDIO"),
        (TsStreamType::PresentationGraphics, "PRESENTATION_GRAPHICS"),
        (TsStreamType::InteractiveGraphics, "INTERACTIVE_GRAPHICS"),
        (TsStreamType::Subtitle, "SUBTITLE"),
    ];
    for (variant, name) in cases {
        assert_eq!(variant.name(), name, "{variant:?}");
    }
}

#[test]
fn video_codec_short_and_long_names_cover_every_arm() {
    let cases = [
        (TsStreamType::Mpeg1Video, "MPEG-1", "MPEG-1 Video"),
        (TsStreamType::Mpeg2Video, "MPEG-2", "MPEG-2 Video"),
        (TsStreamType::AvcVideo, "AVC", "MPEG-4 AVC Video"),
        (TsStreamType::MvcVideo, "MVC", "MPEG-4 MVC Video"),
        (TsStreamType::HevcVideo, "HEVC", "MPEG-H HEVC Video"),
        (TsStreamType::Vc1Video, "VC-1", "VC-1 Video"),
    ];
    for (ty, short, long) in cases {
        let v = video(ty);
        assert_eq!(v.codec_short_name(), short, "codec for {ty:?}");
        assert_eq!(v.codec_name(), long, "codecname for {ty:?}");
    }
    // The non-video fallback arm (a video stream never carries this type).
    let v = video(TsStreamType::Unknown);
    assert_eq!(v.codec_short_name(), "UNKNOWN");
    assert_eq!(v.codec_name(), "UNKNOWN");
}

#[test]
fn video_description_renders_a_full_avc_line() {
    // 1080p / 23.976 fps / 16:9 + a codec-set encoding profile — every
    // segment populated, joined by ` / `.
    let mut v = video(TsStreamType::AvcVideo);
    v.set_video_format(TsVideoFormat::Videoformat1080p);
    v.set_frame_rate(TsFrameRate::Framerate23_976);
    v.aspect_ratio = TsAspectRatio::Aspect16_9;
    v.encoding_profile = Some("High Profile 4.1".to_owned());
    assert_eq!(
        v.description(),
        "1080p / 23.976 fps / 16:9 / High Profile 4.1"
    );
}

#[test]
fn video_description_renders_an_mpeg2_line() {
    // 1080p / 24 fps / 16:9, no encoding profile (the integer fps path).
    let mut v = video(TsStreamType::Mpeg2Video);
    v.set_video_format(TsVideoFormat::Videoformat1080p);
    v.set_frame_rate(TsFrameRate::Framerate24);
    v.aspect_ratio = TsAspectRatio::Aspect16_9;
    assert_eq!(v.description(), "1080p / 24 fps / 16:9");
}

#[test]
fn video_description_eye_aspect_and_scan_variants() {
    // 3D base view (Right/Left Eye), interlaced scan, 4:3 aspect, no frame rate.
    let mut right = video(TsStreamType::MvcVideo);
    right.base.base_view = Some(true);
    right.set_video_format(TsVideoFormat::Videoformat1080i);
    right.aspect_ratio = TsAspectRatio::Aspect4_3;
    assert_eq!(right.description(), "Right Eye / 1080i / 4:3");

    let mut left = video(TsStreamType::MvcVideo);
    left.base.base_view = Some(false);
    assert_eq!(left.description(), "Left Eye");

    // ASPECT_2_21 and Unknown contribute nothing (neither aspect branch fires).
    let mut other = video(TsStreamType::Vc1Video);
    other.set_video_format(TsVideoFormat::Videoformat720p);
    other.aspect_ratio = TsAspectRatio::Aspect2_21;
    assert_eq!(other.description(), "720p");

    // Everything empty → an empty description (the trailing-trim is not taken).
    assert_eq!(video(TsStreamType::AvcVideo).description(), "");
}

#[test]
fn video_description_frame_rate_fractional_and_denominator_guard() {
    // 29.97 (30000/1001) takes the three-decimal path; a zero denominator
    // skips the block.
    let mut v = video(TsStreamType::AvcVideo);
    v.set_frame_rate(TsFrameRate::Framerate29_97);
    assert_eq!(v.description(), "29.970 fps");

    let mut z = video(TsStreamType::AvcVideo);
    z.frame_rate_enumerator = 24_000;
    z.frame_rate_denominator = 0;
    assert_eq!(z.description(), "");

    // A zero enumerator with a positive denominator also skips the block (the
    // `enumr > 0` guard; a mutated `>= 0` would emit "0 fps").
    let mut e = video(TsStreamType::AvcVideo);
    e.frame_rate_enumerator = 0;
    e.frame_rate_denominator = 1000;
    assert_eq!(e.description(), "");

    // A standalone encoding profile with no resolution/rate (still trimmed).
    let mut p = video(TsStreamType::Vc1Video);
    p.encoding_profile = Some("Main Profile 2".to_owned());
    assert_eq!(p.description(), "Main Profile 2");
}

#[test]
fn codec_short_name_covers_the_dolby_and_dts_arms() {
    let mut ac3 = audio(TsStreamType::Ac3Audio, 5, 1, 48_000, 640_000);
    assert_eq!(ac3.codec_short_name(), "AC3");
    ac3.audio_mode = TsAudioMode::Extended;
    assert_eq!(ac3.codec_short_name(), "AC3-EX");
    assert_eq!(
        audio(TsStreamType::Ac3PlusAudio, 6, 0, 48_000, 0).codec_short_name(),
        "AC3+"
    );
    assert_eq!(
        audio(TsStreamType::Ac3PlusSecondaryAudio, 2, 0, 48_000, 0).codec_short_name(),
        "AC3+"
    );
    let mut thd = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 0);
    assert_eq!(thd.codec_short_name(), "TrueHD");
    thd.has_extensions = true;
    assert_eq!(thd.codec_short_name(), "Atmos");
    // DTS core: plain vs DTS-ES (Extended).
    let mut dts = audio(TsStreamType::DtsAudio, 6, 1, 48_000, 0);
    assert_eq!(dts.codec_short_name(), "DTS");
    dts.audio_mode = TsAudioMode::Extended;
    assert_eq!(dts.codec_short_name(), "DTS-ES");
    // DTS-HD High-Res vs DTS:X High-Res.
    let mut hr = audio(TsStreamType::DtsHdAudio, 6, 1, 48_000, 0);
    assert_eq!(hr.codec_short_name(), "DTS-HD HR");
    hr.has_extensions = true;
    assert_eq!(hr.codec_short_name(), "DTS:X HR");
    // DTS Express (secondary) is fixed.
    assert_eq!(
        audio(TsStreamType::DtsHdSecondaryAudio, 2, 0, 48_000, 0).codec_short_name(),
        "DTS Express"
    );
    // DTS-HD Master vs DTS:X Master.
    let mut ma = audio(TsStreamType::DtsHdMasterAudio, 6, 1, 48_000, 0);
    assert_eq!(ma.codec_short_name(), "DTS-HD MA");
    ma.has_extensions = true;
    assert_eq!(ma.codec_short_name(), "DTS:X MA");
    // The simple-audio arms: LPCM, MPEG-1/2 audio, MPEG-2/4 AAC.
    assert_eq!(
        audio(TsStreamType::LpcmAudio, 6, 1, 48_000, 0).codec_short_name(),
        "LPCM"
    );
    assert_eq!(
        audio(TsStreamType::Mpeg1Audio, 2, 0, 48_000, 0).codec_short_name(),
        "MP1"
    );
    assert_eq!(
        audio(TsStreamType::Mpeg2Audio, 2, 0, 48_000, 0).codec_short_name(),
        "MP2"
    );
    assert_eq!(
        audio(TsStreamType::Mpeg2AacAudio, 2, 0, 48_000, 0).codec_short_name(),
        "MPEG-2 AAC"
    );
    assert_eq!(
        audio(TsStreamType::Mpeg4AacAudio, 2, 0, 48_000, 0).codec_short_name(),
        "MPEG-4 AAC"
    );
    // An unhandled type falls through to UNKNOWN.
    assert_eq!(
        audio(TsStreamType::Unknown, 6, 1, 48_000, 0).codec_short_name(),
        "UNKNOWN"
    );
}

#[test]
fn codec_name_covers_the_dolby_and_dts_arms() {
    let mut ac3 = audio(TsStreamType::Ac3Audio, 5, 1, 48_000, 640_000);
    assert_eq!(ac3.codec_name(), "Dolby Digital Audio");
    ac3.audio_mode = TsAudioMode::Extended;
    assert_eq!(ac3.codec_name(), "Dolby Digital EX Audio");
    let mut plus = audio(TsStreamType::Ac3PlusAudio, 6, 0, 48_000, 0);
    assert_eq!(plus.codec_name(), "Dolby Digital Plus Audio");
    plus.has_extensions = true;
    assert_eq!(plus.codec_name(), "Dolby Digital Plus/Atmos Audio");
    assert_eq!(
        audio(TsStreamType::Ac3PlusSecondaryAudio, 2, 0, 48_000, 0).codec_name(),
        "Dolby Digital Plus Audio"
    );
    let mut thd = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 0);
    assert_eq!(thd.codec_name(), "Dolby TrueHD Audio");
    thd.has_extensions = true;
    assert_eq!(thd.codec_name(), "Dolby TrueHD/Atmos Audio");
    // DTS core: plain vs DTS-ES (Extended).
    let mut dts = audio(TsStreamType::DtsAudio, 6, 1, 48_000, 0);
    assert_eq!(dts.codec_name(), "DTS Audio");
    dts.audio_mode = TsAudioMode::Extended;
    assert_eq!(dts.codec_name(), "DTS-ES Audio");
    // DTS-HD High-Res vs DTS:X High-Res.
    let mut hr = audio(TsStreamType::DtsHdAudio, 6, 1, 48_000, 0);
    assert_eq!(hr.codec_name(), "DTS-HD High-Res Audio");
    hr.has_extensions = true;
    assert_eq!(hr.codec_name(), "DTS:X High-Res Audio");
    // DTS Express (secondary) is fixed.
    assert_eq!(
        audio(TsStreamType::DtsHdSecondaryAudio, 2, 0, 48_000, 0).codec_name(),
        "DTS Express"
    );
    // DTS-HD Master vs DTS:X Master.
    let mut ma = audio(TsStreamType::DtsHdMasterAudio, 6, 1, 48_000, 0);
    assert_eq!(ma.codec_name(), "DTS-HD Master Audio");
    ma.has_extensions = true;
    assert_eq!(ma.codec_name(), "DTS:X Master Audio");
    // LPCM is a fixed label; MPEG-1/2 audio and AAC echo their ext_data,
    // with the type-derived constant standing in when it was never set.
    assert_eq!(
        audio(TsStreamType::LpcmAudio, 6, 1, 48_000, 0).codec_name(),
        "LPCM Audio"
    );
    for (ty, fallback) in [
        (TsStreamType::Mpeg1Audio, "MP1 Audio"),
        (TsStreamType::Mpeg2Audio, "MP2 Audio"),
        (TsStreamType::Mpeg2AacAudio, "MPEG-2 AAC"),
        (TsStreamType::Mpeg4AacAudio, "MPEG-4 AAC"),
    ] {
        let mut s = audio(ty, 2, 0, 48_000, 0);
        assert_eq!(s.codec_name(), fallback, "{ty:?} with no ExtendedData");
        s.ext_data = Some("MPEG-4 AAC LC".to_owned());
        assert_eq!(
            s.codec_name(),
            "MPEG-4 AAC LC",
            "{ty:?} echoes ExtendedData"
        );
    }
    // An unhandled type falls through to UNKNOWN.
    assert_eq!(
        audio(TsStreamType::Unknown, 6, 1, 48_000, 0).codec_name(),
        "UNKNOWN"
    );
}

#[test]
fn channel_description_counts_layouts_and_modes() {
    // Channel count present → "C.L".
    assert_eq!(
        audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 0, 0).channel_description(),
        "7.1"
    );
    assert_eq!(
        audio(TsStreamType::Ac3Audio, 2, 0, 0, 0).channel_description(),
        "2.0"
    );
    // No channel count → fall back to the channel-layout map.
    let layout = |l| {
        let mut s = audio(TsStreamType::Ac3Audio, 0, 0, 0, 0);
        s.channel_layout = l;
        s.channel_description()
    };
    assert_eq!(layout(TsChannelLayout::ChannellayoutMono), "1.0");
    assert_eq!(layout(TsChannelLayout::ChannellayoutStereo), "2.0");
    assert_eq!(layout(TsChannelLayout::ChannellayoutMulti), "5.1");
    assert_eq!(layout(TsChannelLayout::ChannellayoutCombo), ""); // unmapped → empty
    assert_eq!(layout(TsChannelLayout::Unknown), "");
    // Extended AC3 → "-EX"; Extended DTS → "-ES".
    let mut ac3ex = audio(TsStreamType::Ac3Audio, 5, 1, 0, 0);
    ac3ex.audio_mode = TsAudioMode::Extended;
    assert_eq!(ac3ex.channel_description(), "5.1-EX");
    let mut dtses = audio(TsStreamType::DtsAudio, 6, 1, 0, 0);
    dtses.audio_mode = TsAudioMode::Extended;
    assert_eq!(dtses.channel_description(), "6.1-ES");
    // Extended on a non-AC3/DTS type adds no suffix.
    let mut thd = audio(TsStreamType::Ac3TrueHdAudio, 8, 0, 0, 0);
    thd.audio_mode = TsAudioMode::Extended;
    assert_eq!(thd.channel_description(), "8.0");
}

#[test]
fn description_renders_a_truehd_over_ac3_line() {
    // A TrueHD stream wrapping an AC3 core, with a dial-norm tag on the core.
    let core = audio(TsStreamType::Ac3Audio, 5, 1, 48_000, 640_000);
    let mut core = core;
    core.dial_norm = -31;
    assert_eq!(core.description(), "5.1 / 48 kHz /   640 kbps / DN -31dB");

    let mut thd = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 0);
    thd.bit_depth = 16;
    thd.core_stream = Some(Box::new(core));
    assert_eq!(
        thd.description(),
        "7.1 / 48 kHz / 16-bit (AC3 Embedded: 5.1 / 48 kHz /   640 kbps / DN -31dB)"
    );
}

#[test]
fn description_truehd_bitrate_nets_out_the_core() {
    // For a TrueHD stream with its own bit rate, the kbps shown is net of the
    // embedded core's rate (exercises the core-subtraction with a core present).
    let mut thd = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 5_000_000);
    let core = audio(TsStreamType::Ac3Audio, 5, 1, 48_000, 640_000);
    thd.core_stream = Some(Box::new(core));
    // (5_000_000 - 640_000) / 1000 = 4360.
    assert_eq!(
        thd.description(),
        "7.1 / 48 kHz /  4360 kbps (AC3 Embedded: 5.1 / 48 kHz /   640 kbps)"
    );
    // The same stream type with no core → the subtraction default is 0.
    let bare = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 5_000_000);
    assert_eq!(bare.description(), "7.1 / 48 kHz /  5000 kbps");
}

#[test]
fn description_covers_each_optional_field_and_mode_tag() {
    // No fields set (all the `if` guards false) → just the channel layout.
    assert_eq!(
        audio(TsStreamType::Ac3Audio, 2, 0, 0, 0).description(),
        "2.0"
    );
    // 2.0 stereo mode tags.
    let with_mode = |mode| {
        let mut s = audio(TsStreamType::Ac3Audio, 2, 0, 48_000, 0);
        s.audio_mode = mode;
        s.description()
    };
    assert_eq!(with_mode(TsAudioMode::DualMono), "2.0 / 48 kHz / Dual Mono");
    assert_eq!(
        with_mode(TsAudioMode::Surround),
        "2.0 / 48 kHz / Dolby Surround"
    );
    assert_eq!(
        with_mode(TsAudioMode::JointStereo),
        "2.0 / 48 kHz / Joint Stereo"
    );
    assert_eq!(with_mode(TsAudioMode::Stereo), "2.0 / 48 kHz"); // no tag for plain Stereo
    // Bit depth + dial norm, and a non-2.0 count skips the mode tags entirely.
    let mut s = audio(TsStreamType::Ac3Audio, 6, 1, 48_000, 448_000);
    s.bit_depth = 24;
    s.dial_norm = -27;
    s.audio_mode = TsAudioMode::DualMono; // ignored: channel_count != 2
    assert_eq!(
        s.description(),
        "6.1 / 48 kHz /   448 kbps / 24-bit / DN -27dB"
    );
}

#[test]
fn description_embedded_core_labels_each_type() {
    let embed = |core_type, expect: &str| {
        let core = audio(core_type, 6, 1, 0, 0); // minimal core desc → just "6.1"
        let mut s = audio(TsStreamType::Ac3TrueHdAudio, 8, 0, 0, 0);
        s.core_stream = Some(Box::new(core));
        assert_eq!(s.description(), format!("8.0 ({expect}: 6.1)"));
    };
    embed(TsStreamType::Ac3Audio, "AC3 Embedded");
    embed(TsStreamType::DtsAudio, "DTS Core");
    embed(TsStreamType::Ac3PlusAudio, "DD+ Embedded");
    embed(TsStreamType::LpcmAudio, ""); // an unmapped core type → empty label
}

#[test]
fn graphics_codec_short_and_long_names_cover_every_arm() {
    let pgs = graphics(TsStreamType::PresentationGraphics, 0, 0, 0, 0);
    assert_eq!(pgs.codec_short_name(), "PGS");
    assert_eq!(pgs.codec_name(), "Presentation Graphics");
    let igs = graphics(TsStreamType::InteractiveGraphics, 0, 0, 0, 0);
    assert_eq!(igs.codec_short_name(), "IGS");
    assert_eq!(igs.codec_name(), "Interactive Graphics");
    // The non-graphics fallback arm (a graphics stream never carries this type).
    let other = graphics(TsStreamType::Subtitle, 0, 0, 0, 0);
    assert_eq!(other.codec_short_name(), "UNKNOWN");
    assert_eq!(other.codec_name(), "UNKNOWN");
}

#[test]
fn graphics_description_renders_resolution_and_caption_tally() {
    // A PGS stream whose scan set no dimensions or captions stays empty.
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 0, 0, 0, 0).description(),
        ""
    );
    // Resolution only (either dimension non-zero triggers the WxH block).
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 0, 0).description(),
        "1920x1080"
    );
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 0, 1080, 0, 0).description(),
        "0x1080"
    );
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 0, 0, 0).description(),
        "1920x0"
    );
    // Captions: singular vs plural.
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 1, 0).description(),
        "1920x1080 / 1 Caption"
    );
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 5, 0).description(),
        "1920x1080 / 5 Captions"
    );
    // Forced captions without regular captions: the " / N Forced Caption[s]" form.
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 0, 1).description(),
        "1920x1080 / 1 Forced Caption"
    );
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 0, 3).description(),
        "1920x1080 / 3 Forced Captions"
    );
    // Both: the " (N Forced Caption[s])" parenthesised form.
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 2, 1).description(),
        "1920x1080 / 2 Captions (1 Forced Caption)"
    );
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 1920, 1080, 1, 4).description(),
        "1920x1080 / 1 Caption (4 Forced Captions)"
    );
    // Captions with no resolution (the WxH block is skipped, the tally still runs).
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 0, 0, 1, 0).description(),
        " / 1 Caption"
    );
    assert_eq!(
        graphics(TsStreamType::PresentationGraphics, 0, 0, 0, 2).description(),
        " / 2 Forced Captions"
    );
}

#[test]
fn text_codec_names_and_empty_description() {
    let sub = text(TsStreamType::Subtitle);
    assert_eq!(sub.codec_short_name(), "SUB");
    assert_eq!(sub.codec_name(), "Subtitle");
    // TextST descriptions are always empty — never a desc.
    assert_eq!(sub.description(), "");
    // The non-text fallback arm (a text stream never carries this type).
    let other = text(TsStreamType::PresentationGraphics);
    assert_eq!(other.codec_short_name(), "UNKNOWN");
    assert_eq!(other.codec_name(), "UNKNOWN");
    assert_eq!(other.description(), "");
}

#[test]
fn codec_short_name_delegates_to_every_concrete_kind() {
    let mut video = TsVideoStream::default();
    video.base.stream_type = TsStreamType::AvcVideo;
    assert_eq!(TsStream::Video(video).codec_short_name(), "AVC");
    let mut audio = TsAudioStream::default();
    audio.base.stream_type = TsStreamType::Ac3Audio;
    assert_eq!(TsStream::Audio(audio).codec_short_name(), "AC3");
    let mut graphics = TsGraphicsStream::default();
    graphics.base.stream_type = TsStreamType::PresentationGraphics;
    assert_eq!(TsStream::Graphics(graphics).codec_short_name(), "PGS");
    let mut text = TsTextStream::default();
    text.base.stream_type = TsStreamType::Subtitle;
    assert_eq!(TsStream::Text(text).codec_short_name(), "SUB");
}

#[test]
fn codec_name_and_description_delegate_to_every_concrete_kind() {
    // One populated detail field per kind, so a delegation crossed between
    // two kinds shows up in the description as well as the codec name.
    let mut video = TsVideoStream::default();
    video.base.stream_type = TsStreamType::AvcVideo;
    video.set_video_format(TsVideoFormat::Videoformat1080p);
    let video = TsStream::Video(video);
    assert_eq!(video.codec_name(), "MPEG-4 AVC Video");
    assert_eq!(video.description(), "1080p");

    let mut audio = TsAudioStream::default();
    audio.base.stream_type = TsStreamType::LpcmAudio;
    audio.channel_count = 2;
    let audio = TsStream::Audio(audio);
    assert_eq!(audio.codec_name(), "LPCM Audio");
    assert_eq!(audio.description(), "2.0");

    let mut graphics = TsGraphicsStream::default();
    graphics.base.stream_type = TsStreamType::PresentationGraphics;
    graphics.captions = 3;
    let graphics = TsStream::Graphics(graphics);
    assert_eq!(graphics.codec_name(), "Presentation Graphics");
    assert_eq!(graphics.description(), " / 3 Captions");

    let mut text = TsTextStream::default();
    text.base.stream_type = TsStreamType::Subtitle;
    let text = TsStream::Text(text);
    assert_eq!(text.codec_name(), "Subtitle");
    assert_eq!(text.description(), "");
}

#[test]
fn codec_alt_name_covers_every_type_and_extension_upgrade() {
    let plain: [(TsStreamType, &str); 17] = [
        (TsStreamType::Mpeg1Video, "MPEG-1"),
        (TsStreamType::Mpeg2Video, "MPEG-2"),
        (TsStreamType::AvcVideo, "AVC"),
        (TsStreamType::MvcVideo, "MVC"),
        (TsStreamType::HevcVideo, "HEVC"),
        (TsStreamType::Vc1Video, "VC-1"),
        (TsStreamType::Mpeg1Audio, "MP1"),
        (TsStreamType::Mpeg2Audio, "MP2"),
        (TsStreamType::Mpeg2AacAudio, "MPEG-2 AAC"),
        (TsStreamType::Mpeg4AacAudio, "MPEG-4 AAC"),
        (TsStreamType::LpcmAudio, "LPCM"),
        (TsStreamType::Ac3Audio, "DD AC3"),
        (TsStreamType::DtsAudio, "DTS"),
        (TsStreamType::DtsHdSecondaryAudio, "DTS Express"),
        (TsStreamType::PresentationGraphics, "PGS"),
        (TsStreamType::InteractiveGraphics, "IGS"),
        (TsStreamType::Subtitle, "SUB"),
    ];
    for (ty, alt) in plain {
        // The concrete kind is irrelevant to the lookup: a video wrapper
        // suffices for every non-extension arm.
        let stream = TsStream::Video(video(ty));
        assert_eq!(stream.codec_alt_name(), alt, "{ty:?}");
    }
    assert_eq!(
        TsStream::Video(video(TsStreamType::Unknown)).codec_alt_name(),
        "UNKNOWN"
    );

    // Both DD+ types share one label.
    for ty in [
        TsStreamType::Ac3PlusAudio,
        TsStreamType::Ac3PlusSecondaryAudio,
    ] {
        let stream = TsStream::Audio(audio(ty, 6, 0, 48_000, 0));
        assert_eq!(stream.codec_alt_name(), "DD AC3+", "{ty:?}");
    }

    // The Dolby/DTS extension upgrades flip on `has_extensions` — and only
    // an audio wrapper can carry them.
    let upgrades = [
        (TsStreamType::Ac3TrueHdAudio, "Dolby TrueHD", "Dolby Atmos"),
        (TsStreamType::DtsHdAudio, "DTS-HD Hi-Res", "DTS:X Hi-Res"),
        (
            TsStreamType::DtsHdMasterAudio,
            "DTS-HD Master",
            "DTS:X Master",
        ),
    ];
    for (ty, without, with) in upgrades {
        let mut a = audio(ty, 6, 1, 48_000, 0);
        assert_eq!(
            TsStream::Audio(a.clone()).codec_alt_name(),
            without,
            "{ty:?}"
        );
        a.has_extensions = true;
        assert_eq!(
            TsStream::Audio(a).codec_alt_name(),
            with,
            "{ty:?} + extensions"
        );
    }
}

#[test]
fn full_description_takes_the_measured_audio_bit_rate() {
    let mut thd = audio(TsStreamType::Ac3TrueHdAudio, 7, 1, 48_000, 0);
    let core = audio(TsStreamType::Ac3Audio, 5, 1, 48_000, 640_000);
    thd.core_stream = Some(Box::new(core));
    let thd = TsStream::Audio(thd);
    assert_eq!(
        thd.full_description(5_000_000),
        "7.1 / 48 kHz /  4360 kbps (AC3 Embedded: 5.1 / 48 kHz /   640 kbps)"
    );
    assert_eq!(thd.full_description(0), thd.description());
}

#[test]
fn kbps_rounds_ties_to_even_and_saturates_at_zero() {
    let cases = [(500, 0), (501, 1), (1_500, 2), (2_500, 2), (-3_000, 0)];
    for (bit_rate, kbps) in cases {
        assert_eq!(round_kbps(bit_rate), kbps, "{bit_rate}");
    }
}

#[test]
fn full_description_joins_the_exact_format_info() {
    let mut stream = TsVideoStream::default();
    stream.base.stream_type = TsStreamType::HevcVideo;
    stream.extended_data = Some(HevcExtendedData {
        mastering_display_luminance_exact: "min: 0.0010 cd/m2, max: 1000.0000 cd/m2".to_owned(),
        extended_format_info: vec![
            "Mastering display luminance: min: 0.0010 cd/m2, max: 1000 cd/m2".to_owned(),
        ],
    });
    assert_eq!(
        stream.description(),
        "Mastering display luminance: min: 0.0010 cd/m2, max: 1000 cd/m2"
    );
    assert_eq!(
        stream.full_description(),
        "Mastering display luminance: min: 0.0010 cd/m2, max: 1000.0000 cd/m2"
    );
}
