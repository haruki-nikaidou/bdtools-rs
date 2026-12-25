use super::*;

#[test]
fn default_stream_builds_the_variant_of_each_kind() {
    // MVC gets the video variant here while both BDMV parsers return no
    // stream for it — the asymmetry `default_stream`'s doc records.
    let cases = [
        (
            TsStreamType::AvcVideo,
            Some(TsStream::Video(TsVideoStream::default())),
        ),
        (
            TsStreamType::MvcVideo,
            Some(TsStream::Video(TsVideoStream::default())),
        ),
        (
            TsStreamType::Ac3Audio,
            Some(TsStream::Audio(TsAudioStream::default())),
        ),
        (
            TsStreamType::PresentationGraphics,
            Some(TsStream::Graphics(TsGraphicsStream::default())),
        ),
        (
            TsStreamType::Subtitle,
            Some(TsStream::Text(TsTextStream::default())),
        ),
        (TsStreamType::Unknown, None),
    ];
    for (ty, expected) in cases {
        assert_eq!(ty.default_stream(), expected, "default stream for {ty:?}");
    }
}

#[test]
fn descriptor_new_allocates_zeroed_payload() {
    let d = TsDescriptor::new(0x05, 3);
    assert_eq!(d.name, 0x05);
    assert_eq!(d.value, vec![0, 0, 0]);
    assert_eq!(d.clone(), d); // Clone round-trips.
    assert_eq!(TsDescriptor::new(0x09, 0).value, Vec::<u8>::new());
}

#[test]
fn set_language_code_resolves_name_and_round_trips() {
    let mut base = TsStreamBase::default();
    assert_eq!(base.language_code(), None);
    base.set_language_code("eng");
    assert_eq!(base.language_code(), Some("eng"));
    assert_eq!(base.language_name.as_deref(), Some("English"));
    // Unknown code falls through to itself, exactly like `get_name`.
    base.set_language_code("zzz");
    assert_eq!(base.language_code(), Some("zzz"));
    assert_eq!(base.language_name.as_deref(), Some("zzz"));
}

#[test]
fn packet_size_is_packet_count_times_192() {
    let mut base = TsStreamBase::default();
    assert_eq!(base.packet_size(), 0);
    base.packet_count = 10;
    assert_eq!(base.packet_size(), 1920);
    base.packet_count = 2;
    assert_eq!(base.packet_size(), 384);
    // The multiply wraps rather than panics at the extreme.
    base.packet_count = u64::MAX;
    assert_eq!(base.packet_size(), u64::MAX.wrapping_mul(192));
}

/// Builds a base with a given stream type to drive the classifiers.
fn base_of(stream_type: TsStreamType) -> TsStreamBase {
    TsStreamBase {
        stream_type,
        ..TsStreamBase::default()
    }
}

#[test]
fn stream_classifiers_partition_the_types() {
    let video = [
        TsStreamType::Mpeg1Video,
        TsStreamType::Mpeg2Video,
        TsStreamType::AvcVideo,
        TsStreamType::MvcVideo,
        TsStreamType::Vc1Video,
        TsStreamType::HevcVideo,
    ];
    let audio = [
        TsStreamType::Mpeg1Audio,
        TsStreamType::Mpeg2Audio,
        TsStreamType::Mpeg2AacAudio,
        TsStreamType::Mpeg4AacAudio,
        TsStreamType::LpcmAudio,
        TsStreamType::Ac3Audio,
        TsStreamType::Ac3PlusAudio,
        TsStreamType::Ac3PlusSecondaryAudio,
        TsStreamType::Ac3TrueHdAudio,
        TsStreamType::DtsAudio,
        TsStreamType::DtsHdAudio,
        TsStreamType::DtsHdSecondaryAudio,
        TsStreamType::DtsHdMasterAudio,
    ];
    let graphics = [
        TsStreamType::PresentationGraphics,
        TsStreamType::InteractiveGraphics,
    ];
    let text = [TsStreamType::Subtitle];

    // The lists above are the whole enum bar `Unknown`, so this pins every
    // arm of the one kind table the predicates read.
    for &t in &video {
        let b = base_of(t);
        assert_eq!(t.kind(), StreamKind::Video, "kind of {t:?}");
        assert!(b.is_video_stream(), "{t:?} should be video");
        assert!(!b.is_audio_stream());
        assert!(!b.is_graphics_stream());
        assert!(!b.is_text_stream());
    }
    for &t in &audio {
        let b = base_of(t);
        assert_eq!(t.kind(), StreamKind::Audio, "kind of {t:?}");
        assert!(b.is_audio_stream(), "{t:?} should be audio");
        assert!(!b.is_video_stream());
        assert!(!b.is_graphics_stream());
        assert!(!b.is_text_stream());
    }
    for &t in &graphics {
        let b = base_of(t);
        assert_eq!(t.kind(), StreamKind::Graphics, "kind of {t:?}");
        assert!(b.is_graphics_stream(), "{t:?} should be graphics");
        assert!(!b.is_video_stream());
        assert!(!b.is_audio_stream());
        assert!(!b.is_text_stream());
    }
    for &t in &text {
        let b = base_of(t);
        assert_eq!(t.kind(), StreamKind::Text, "kind of {t:?}");
        assert!(b.is_text_stream(), "{t:?} should be text");
        assert!(!b.is_video_stream());
        assert!(!b.is_audio_stream());
        assert!(!b.is_graphics_stream());
    }
    // Unknown is none of the four, and is the kind a default `StreamKind`
    // carries.
    assert_eq!(TsStreamType::Unknown.kind(), StreamKind::Unknown);
    assert_eq!(StreamKind::default(), StreamKind::Unknown);
    let u = base_of(TsStreamType::Unknown);
    assert!(!u.is_video_stream());
    assert!(!u.is_audio_stream());
    assert!(!u.is_graphics_stream());
    assert!(!u.is_text_stream());
}

/// The video inside `s`, or `None` for any other kind.
fn video_of(s: TsStream) -> Option<TsVideoStream> {
    if let TsStream::Video(v) = s {
        Some(v)
    } else {
        None
    }
}

/// The audio inside `s`, or `None` for any other kind.
fn audio_of(s: TsStream) -> Option<TsAudioStream> {
    if let TsStream::Audio(a) = s {
        Some(a)
    } else {
        None
    }
}

/// The graphics inside `s`, or `None` for any other kind.
fn graphics_of(s: TsStream) -> Option<TsGraphicsStream> {
    if let TsStream::Graphics(g) = s {
        Some(g)
    } else {
        None
    }
}

/// The text inside `s`, or `None` for any other kind.
fn text_of(s: TsStream) -> Option<TsTextStream> {
    if let TsStream::Text(t) = s {
        Some(t)
    } else {
        None
    }
}

#[test]
fn ts_clone_resets_counters_for_every_stream_kind() {
    // Video: format/rate detail carried, demux counters reset.
    let mut video = TsVideoStream::default();
    video.base.pid = Pid::new(0x1011);
    video.base.stream_type = TsStreamType::AvcVideo;
    video.base.is_vbr = true;
    video.base.bit_rate = 5_000_000;
    video.base.payload_bytes = 7;
    video.base.packet_count = 8;
    video.base.packet_seconds = 9.0;
    video.base.active_bit_rate = 10;
    video.set_video_format(TsVideoFormat::Videoformat1080i);
    video.set_frame_rate(TsFrameRate::Framerate23_976);
    video.aspect_ratio = TsAspectRatio::Aspect16_9;
    video.width = 1920;
    video.encoding_profile = Some("High Profile 4.1".to_owned());
    let clone = video_of(TsStream::Video(video).ts_clone()).expect("video stays video");
    assert_eq!(clone.base.pid, Pid::new(0x1011));
    assert_eq!(clone.base.bit_rate, 5_000_000);
    assert!(clone.base.is_vbr);
    assert_eq!(
        (clone.width, clone.height, clone.is_interlaced),
        (1920, 1080, true)
    );
    assert_eq!(clone.video_format(), TsVideoFormat::Videoformat1080i);
    assert_eq!(clone.frame_rate(), TsFrameRate::Framerate23_976);
    assert_eq!(
        (clone.frame_rate_enumerator, clone.frame_rate_denominator),
        (24_000, 1001)
    );
    assert_eq!(clone.aspect_ratio, TsAspectRatio::Aspect16_9);
    assert_eq!(clone.encoding_profile.as_deref(), Some("High Profile 4.1"));
    assert_eq!(clone.extended_data, None);
    assert_eq!(clone.base.payload_bytes, 0);
    assert_eq!(clone.base.packet_count, 0);
    assert_eq!(clone.base.packet_seconds.to_bits(), 0.0_f64.to_bits());
    assert_eq!(clone.base.active_bit_rate, 0);

    // Graphics: caption tallies + resolution carried, counters reset.
    let mut graphics = TsGraphicsStream::default();
    graphics.base.stream_type = TsStreamType::PresentationGraphics;
    graphics.base.set_language_code("fra");
    graphics.base.packet_count = 3;
    graphics.width = 1920;
    graphics.height = 1080;
    graphics.captions = 5;
    graphics.forced_captions = 2;
    graphics.caption_ids.insert(1, PgsFrame::default());
    let clone =
        graphics_of(TsStream::Graphics(graphics).ts_clone()).expect("graphics stays graphics");
    assert_eq!((clone.width, clone.height), (1920, 1080));
    assert_eq!((clone.captions, clone.forced_captions), (5, 2));
    assert_eq!(clone.caption_ids.len(), 1);
    assert_eq!(clone.base.language_name.as_deref(), Some("French"));
    assert!(clone.base.is_vbr); // the graphics default, carried
    assert_eq!(clone.base.packet_count, 0);

    // Text: only the identity fields exist; counters reset. The identity
    // fields must survive the clone — a default-constructed copy would
    // satisfy the flag/counter checks alone.
    let mut text = TsTextStream::default();
    text.base.stream_type = TsStreamType::Subtitle;
    text.base.pid = Pid::new(0x1A00);
    text.base.set_language_code("ita");
    text.base.payload_bytes = 11;
    let clone = text_of(TsStream::Text(text).ts_clone()).expect("text stays text");
    assert!(clone.base.is_vbr && clone.base.is_initialized);
    assert_eq!(clone.base.stream_type, TsStreamType::Subtitle);
    assert_eq!(clone.base.pid, Pid::new(0x1A00));
    assert_eq!(clone.base.language_name.as_deref(), Some("Italian"));
    assert_eq!(clone.base.payload_bytes, 0);

    // The audio arm of the dispatch (the audio detail is covered above).
    let mut audio_stream = TsAudioStream::default();
    audio_stream.base.stream_type = TsStreamType::Ac3Audio;
    audio_stream.base.packet_count = 4;
    let clone = audio_of(TsStream::Audio(audio_stream).ts_clone()).expect("audio stays audio");
    assert_eq!(clone.base.stream_type, TsStreamType::Ac3Audio);
    assert_eq!(clone.base.packet_count, 0);

    // A clone never changes kind (the accessors' `None` arms).
    assert!(audio_of(TsStream::Video(TsVideoStream::default()).ts_clone()).is_none());
    assert!(video_of(TsStream::Text(TsTextStream::default()).ts_clone()).is_none());
    assert!(graphics_of(TsStream::Audio(TsAudioStream::default()).ts_clone()).is_none());
    assert!(text_of(TsStream::Graphics(TsGraphicsStream::default()).ts_clone()).is_none());
}

#[test]
fn concrete_stream_defaults_set_the_right_flags() {
    // Video/audio streams: all-default.
    let v = TsVideoStream::default();
    assert!(!v.base.is_vbr);
    assert!(!v.base.is_initialized);
    assert_eq!(v.video_format(), TsVideoFormat::Unknown);
    assert_eq!(v.aspect_ratio, TsAspectRatio::Unknown);
    let a = TsAudioStream::default();
    assert!(!a.base.is_vbr);
    assert_eq!(a.audio_mode, TsAudioMode::Unknown);
    assert_eq!(a.channel_layout, TsChannelLayout::Unknown);
    // Graphics streams: VBR on, not yet initialized.
    let g = TsGraphicsStream::default();
    assert!(g.base.is_vbr);
    assert!(!g.base.is_initialized);
    assert_eq!(
        (g.width, g.height, g.captions, g.forced_captions),
        (0, 0, 0, 0)
    );
    // Text streams: VBR on and already initialized.
    let t = TsTextStream::default();
    assert!(t.base.is_vbr);
    assert!(t.base.is_initialized);
    // Exercise the derived PartialEq/Debug on the structs.
    assert_eq!(t, TsTextStream::default());
    assert_eq!(g, TsGraphicsStream::default());
    assert!(format!("{v:?}").starts_with("TsVideoStream"));
}

#[test]
fn ts_stream_union_exposes_base_for_each_kind() {
    // One of each kind, with a distinct PID/stream type set through the shared
    // mutable base — verifies every match arm of base/base_mut/pid/stream_type.
    let mut v = TsStream::Video(TsVideoStream::default());
    v.base_mut().pid = Pid::new(0x1011);
    v.base_mut().stream_type = TsStreamType::AvcVideo;
    assert_eq!(v.pid(), Pid::new(0x1011));
    assert_eq!(v.stream_type(), TsStreamType::AvcVideo);
    assert_eq!(v.base().pid, Pid::new(0x1011));

    let mut a = TsStream::Audio(TsAudioStream::default());
    a.base_mut().pid = Pid::new(0x1100);
    a.base_mut().stream_type = TsStreamType::DtsHdMasterAudio;
    assert_eq!(a.pid(), Pid::new(0x1100));
    assert_eq!(a.stream_type(), TsStreamType::DtsHdMasterAudio);
    assert_eq!(a.base().stream_type, TsStreamType::DtsHdMasterAudio);

    let mut g = TsStream::Graphics(TsGraphicsStream::default());
    g.base_mut().pid = Pid::new(0x1200);
    assert_eq!(g.pid(), Pid::new(0x1200));
    assert_eq!(g.stream_type(), TsStreamType::Unknown);
    assert!(g.base().is_vbr); // graphics default: VBR on

    let mut t = TsStream::Text(TsTextStream::default());
    t.base_mut().pid = Pid::new(0x1A00);
    t.base_mut().stream_type = TsStreamType::Subtitle;
    assert_eq!(t.pid(), Pid::new(0x1A00));
    assert_eq!(t.stream_type(), TsStreamType::Subtitle);
    assert!(t.base().is_initialized); // text default: already initialized

    // Derived Debug / Clone / PartialEq on the union.
    let clone = t.clone();
    assert_eq!(clone, t);
    assert!(format!("{v:?}").starts_with("Video"));
    assert_ne!(TsStream::Video(TsVideoStream::default()), v);
}

/// Splits the four bytes behind an entry's coding type into the raw fields, the
/// way the clip information and playlist parsers do, and builds the stream.
fn stream_of_entry(
    pid: u16,
    coding_type: u8,
    coding: [u8; 4],
    has_aspect: bool,
) -> Option<TsStream> {
    let language = match coded_kind(coding_type) {
        StreamKind::Audio | StreamKind::Text => crate::bytes::read_ascii(&coding, 1, 3),
        StreamKind::Graphics => crate::bytes::read_ascii(&coding, 0, 3),
        StreamKind::Video | StreamKind::Unknown => None,
    };
    coded_stream(
        pid,
        coding_type,
        coding[0] >> 4,
        coding[0] & 0x0F,
        has_aspect.then_some(coding[1] >> 4),
        language.as_deref(),
    )
}

#[test]
fn coded_stream_builds_every_kind_from_a_clip_information_entry() {
    let mut video = TsVideoStream::default();
    video.set_video_format(TsVideoFormat::Videoformat1080p);
    video.set_frame_rate(TsFrameRate::Framerate24);
    video.aspect_ratio = TsAspectRatio::Aspect16_9;
    video.base.pid = Pid::new(0x1011);
    video.base.stream_type = TsStreamType::AvcVideo;
    assert_eq!(
        stream_of_entry(0x1011, 0x1B, [0x62, 0x30, 0x00, 0x00], true),
        Some(TsStream::Video(video))
    );

    let mut audio = TsAudioStream {
        channel_layout: TsChannelLayout::ChannellayoutMulti,
        sample_rate: 48_000,
        ..TsAudioStream::default()
    };
    audio.base.set_language_code("deu");
    audio.base.pid = Pid::new(0x1100);
    audio.base.stream_type = TsStreamType::DtsHdMasterAudio;
    assert_eq!(
        stream_of_entry(0x1100, 0x86, [0x61, b'd', b'e', b'u'], true),
        Some(TsStream::Audio(audio))
    );

    let mut graphics = TsGraphicsStream::default();
    graphics.base.set_language_code("eng");
    graphics.base.pid = Pid::new(0x1200);
    graphics.base.stream_type = TsStreamType::PresentationGraphics;
    assert_eq!(
        stream_of_entry(0x1200, 0x90, [b'e', b'n', b'g', 0x00], true),
        Some(TsStream::Graphics(graphics))
    );

    let mut text = TsTextStream::default();
    text.base.set_language_code("fra");
    text.base.pid = Pid::new(0x1A00);
    text.base.stream_type = TsStreamType::Subtitle;
    assert_eq!(
        stream_of_entry(0x1A00, 0x92, [0x00, b'f', b'r', b'a'], true),
        Some(TsStream::Text(text))
    );
}

#[test]
fn coded_stream_refuses_mvc_and_unknown_types() {
    for coding_type in [0x20, 0x99, 0x00] {
        assert_eq!(coded_kind(coding_type), StreamKind::Unknown);
        assert_eq!(stream_of_entry(0x1B00, coding_type, [0; 4], true), None);
    }
}

#[test]
fn coded_stream_without_aspect_leaves_it_unknown() {
    // Byte 1 of a playlist's HEVC entry is the dynamic range type.
    let mut video = TsVideoStream::default();
    video.set_video_format(TsVideoFormat::Videoformat1080p);
    video.set_frame_rate(TsFrameRate::Framerate24);
    video.base.pid = Pid::new(0x1011);
    video.base.stream_type = TsStreamType::HevcVideo;
    assert_eq!(video.aspect_ratio, TsAspectRatio::Unknown);
    assert_eq!(
        stream_of_entry(0x1011, 0x24, [0x62, 0x20, 0, 0], false),
        Some(TsStream::Video(video))
    );
}
