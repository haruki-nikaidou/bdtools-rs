use super::*;

#[test]
fn new_and_get_round_trip() {
    assert_eq!(Pid::new(0x1011).get(), 0x1011);
    assert_eq!(Pid::new(0).get(), 0);
    assert_eq!(Pid::new(u16::MAX).get(), u16::MAX);
}

#[test]
fn default_is_pid_zero() {
    assert_eq!(Pid::default(), Pid::new(0));
    assert_eq!(Pid::default().get(), 0);
}

#[test]
fn display_forwards_to_the_inner_u16_with_format_flags() {
    // Plain and zero-padded — the report emits `{:05}`.
    assert_eq!(Pid::new(4113).to_string(), "4113");
    assert_eq!(format!("{:05}", Pid::new(4113)), "04113");
    assert_eq!(format!("{}", Pid::new(0)), "0");
}

#[test]
fn orders_and_compares_like_the_inner_value() {
    assert!(Pid::new(0x1011) < Pid::new(0x1100));
    assert_eq!(
        Pid::new(0x1100).cmp(&Pid::new(0x1011)),
        std::cmp::Ordering::Greater
    );
    assert_ne!(Pid::new(1), Pid::new(2));
    // Debug + Copy are exercised here too.
    let copied = Pid::new(7);
    assert_eq!(format!("{copied:?}"), "Pid(7)");
    assert_eq!(copied, Pid::new(7));
}

#[test]
fn stream_type_discriminants_match_the_disc_codes() {
    // The on-disc stream-type codes, pinned verbatim.
    assert_eq!(TsStreamType::Unknown as u8, 0x00);
    assert_eq!(TsStreamType::Mpeg1Video as u8, 0x01);
    assert_eq!(TsStreamType::Mpeg2Video as u8, 0x02);
    assert_eq!(TsStreamType::AvcVideo as u8, 0x1B);
    assert_eq!(TsStreamType::MvcVideo as u8, 0x20);
    assert_eq!(TsStreamType::HevcVideo as u8, 0x24);
    assert_eq!(TsStreamType::Vc1Video as u8, 0xEA);
    assert_eq!(TsStreamType::Mpeg1Audio as u8, 0x03);
    assert_eq!(TsStreamType::Mpeg2Audio as u8, 0x04);
    assert_eq!(TsStreamType::Mpeg2AacAudio as u8, 0x0F);
    assert_eq!(TsStreamType::Mpeg4AacAudio as u8, 0x11);
    assert_eq!(TsStreamType::LpcmAudio as u8, 0x80);
    assert_eq!(TsStreamType::Ac3Audio as u8, 0x81);
    assert_eq!(TsStreamType::Ac3PlusAudio as u8, 0x84);
    assert_eq!(TsStreamType::Ac3PlusSecondaryAudio as u8, 0xA1);
    assert_eq!(TsStreamType::Ac3TrueHdAudio as u8, 0x83);
    assert_eq!(TsStreamType::DtsAudio as u8, 0x82);
    assert_eq!(TsStreamType::DtsHdAudio as u8, 0x85);
    assert_eq!(TsStreamType::DtsHdSecondaryAudio as u8, 0xA2);
    assert_eq!(TsStreamType::DtsHdMasterAudio as u8, 0x86);
    assert_eq!(TsStreamType::PresentationGraphics as u8, 0x90);
    assert_eq!(TsStreamType::InteractiveGraphics as u8, 0x91);
    assert_eq!(TsStreamType::Subtitle as u8, 0x92);
}

#[test]
fn other_enum_discriminants_are_pinned() {
    assert_eq!(TsVideoFormat::Unknown as u8, 0);
    assert_eq!(TsVideoFormat::Videoformat480i as u8, 1);
    assert_eq!(TsVideoFormat::Videoformat576i as u8, 2);
    assert_eq!(TsVideoFormat::Videoformat480p as u8, 3);
    assert_eq!(TsVideoFormat::Videoformat1080i as u8, 4);
    assert_eq!(TsVideoFormat::Videoformat720p as u8, 5);
    assert_eq!(TsVideoFormat::Videoformat1080p as u8, 6);
    assert_eq!(TsVideoFormat::Videoformat576p as u8, 7);
    assert_eq!(TsVideoFormat::Videoformat2160p as u8, 8);

    assert_eq!(TsFrameRate::Unknown as u8, 0);
    assert_eq!(TsFrameRate::Framerate23_976 as u8, 1);
    assert_eq!(TsFrameRate::Framerate24 as u8, 2);
    assert_eq!(TsFrameRate::Framerate25 as u8, 3);
    assert_eq!(TsFrameRate::Framerate29_97 as u8, 4);
    assert_eq!(TsFrameRate::Framerate50 as u8, 6);
    assert_eq!(TsFrameRate::Framerate59_94 as u8, 7);

    assert_eq!(TsChannelLayout::Unknown as u8, 0);
    assert_eq!(TsChannelLayout::ChannellayoutMono as u8, 1);
    assert_eq!(TsChannelLayout::ChannellayoutStereo as u8, 3);
    assert_eq!(TsChannelLayout::ChannellayoutMulti as u8, 6);
    assert_eq!(TsChannelLayout::ChannellayoutCombo as u8, 12);

    assert_eq!(TsSampleRate::Unknown as u8, 0);
    assert_eq!(TsSampleRate::Samplerate48 as u8, 1);
    assert_eq!(TsSampleRate::Samplerate96 as u8, 4);
    assert_eq!(TsSampleRate::Samplerate192 as u8, 5);
    assert_eq!(TsSampleRate::Samplerate48_192 as u8, 12);
    assert_eq!(TsSampleRate::Samplerate48_96 as u8, 14);

    assert_eq!(TsAspectRatio::Unknown as u8, 0);
    assert_eq!(TsAspectRatio::Aspect4_3 as u8, 2);
    assert_eq!(TsAspectRatio::Aspect16_9 as u8, 3);
    assert_eq!(TsAspectRatio::Aspect2_21 as u8, 4);

    assert_eq!(TsAudioMode::Unknown as u8, 0);
    assert_eq!(TsAudioMode::DualMono as u8, 1);
    assert_eq!(TsAudioMode::Stereo as u8, 2);
    assert_eq!(TsAudioMode::Surround as u8, 3);
    assert_eq!(TsAudioMode::Extended as u8, 4);
    assert_eq!(TsAudioMode::JointStereo as u8, 5);
    assert_eq!(TsAudioMode::Mono as u8, 6);
}

#[test]
fn enum_defaults_are_unknown_and_debug_renders() {
    // Exercise the derived Default + Debug.
    assert_eq!(TsStreamType::default(), TsStreamType::Unknown);
    assert_eq!(TsVideoFormat::default(), TsVideoFormat::Unknown);
    assert_eq!(TsFrameRate::default(), TsFrameRate::Unknown);
    assert_eq!(TsChannelLayout::default(), TsChannelLayout::Unknown);
    assert_eq!(TsSampleRate::default(), TsSampleRate::Unknown);
    assert_eq!(TsAspectRatio::default(), TsAspectRatio::Unknown);
    assert_eq!(TsAudioMode::default(), TsAudioMode::Unknown);
    assert_eq!(format!("{:?}", TsStreamType::HevcVideo), "HevcVideo");
    assert_ne!(TsStreamType::AvcVideo, TsStreamType::HevcVideo);
}

#[test]
fn stream_type_from_u8_maps_known_and_unknown() {
    let known: [(u8, TsStreamType); 22] = [
        (0x01, TsStreamType::Mpeg1Video),
        (0x02, TsStreamType::Mpeg2Video),
        (0x1B, TsStreamType::AvcVideo),
        (0x20, TsStreamType::MvcVideo),
        (0x24, TsStreamType::HevcVideo),
        (0xEA, TsStreamType::Vc1Video),
        (0x03, TsStreamType::Mpeg1Audio),
        (0x04, TsStreamType::Mpeg2Audio),
        (0x0F, TsStreamType::Mpeg2AacAudio),
        (0x11, TsStreamType::Mpeg4AacAudio),
        (0x80, TsStreamType::LpcmAudio),
        (0x81, TsStreamType::Ac3Audio),
        (0x84, TsStreamType::Ac3PlusAudio),
        (0xA1, TsStreamType::Ac3PlusSecondaryAudio),
        (0x83, TsStreamType::Ac3TrueHdAudio),
        (0x82, TsStreamType::DtsAudio),
        (0x85, TsStreamType::DtsHdAudio),
        (0xA2, TsStreamType::DtsHdSecondaryAudio),
        (0x86, TsStreamType::DtsHdMasterAudio),
        (0x90, TsStreamType::PresentationGraphics),
        (0x91, TsStreamType::InteractiveGraphics),
        (0x92, TsStreamType::Subtitle),
    ];
    for &(byte, variant) in &known {
        assert_eq!(TsStreamType::from_u8(byte), variant, "byte {byte:#04X}");
    }
    // Every byte not in the table (including 0x00) collapses to Unknown.
    for byte in 0..=u8::MAX {
        if !known.iter().any(|&(b, _)| b == byte) {
            assert_eq!(
                TsStreamType::from_u8(byte),
                TsStreamType::Unknown,
                "byte {byte:#04X}"
            );
        }
    }
}

#[test]
fn stream_type_value_round_trips_through_from_u8() {
    // `value` is the exact inverse of `from_u8` on every recognized code,
    // and `Unknown` yields 0x00. Round-tripping every byte pins both maps
    // against each other (a wrong arm in either breaks some byte).
    for byte in 0..=u8::MAX {
        let variant = TsStreamType::from_u8(byte);
        if variant != TsStreamType::Unknown {
            assert_eq!(variant.value(), byte, "byte {byte:#04X}");
        }
    }
    assert_eq!(TsStreamType::Unknown.value(), 0x00);
    // Spot-pin the two report-visible cells so a swapped pair of arms that
    // still round-trips cannot slip through.
    assert_eq!(TsStreamType::AvcVideo.value(), 0x1B);
    assert_eq!(TsStreamType::Ac3Audio.value(), 0x81);
}

#[test]
fn nibble_enums_from_u8_map_known_and_unknown() {
    let video: [(u8, TsVideoFormat); 8] = [
        (1, TsVideoFormat::Videoformat480i),
        (2, TsVideoFormat::Videoformat576i),
        (3, TsVideoFormat::Videoformat480p),
        (4, TsVideoFormat::Videoformat1080i),
        (5, TsVideoFormat::Videoformat720p),
        (6, TsVideoFormat::Videoformat1080p),
        (7, TsVideoFormat::Videoformat576p),
        (8, TsVideoFormat::Videoformat2160p),
    ];
    for &(byte, variant) in &video {
        assert_eq!(TsVideoFormat::from_u8(byte), variant, "video {byte}");
    }
    for byte in 0..=u8::MAX {
        if !video.iter().any(|&(b, _)| b == byte) {
            assert_eq!(
                TsVideoFormat::from_u8(byte),
                TsVideoFormat::Unknown,
                "video {byte}"
            );
        }
    }

    let rate: [(u8, TsFrameRate); 6] = [
        (1, TsFrameRate::Framerate23_976),
        (2, TsFrameRate::Framerate24),
        (3, TsFrameRate::Framerate25),
        (4, TsFrameRate::Framerate29_97),
        (6, TsFrameRate::Framerate50),
        (7, TsFrameRate::Framerate59_94),
    ];
    for &(byte, variant) in &rate {
        assert_eq!(TsFrameRate::from_u8(byte), variant, "rate {byte}");
    }
    for byte in 0..=u8::MAX {
        if !rate.iter().any(|&(b, _)| b == byte) {
            // Code 5 is unused/reserved → Unknown, exercised here.
            assert_eq!(
                TsFrameRate::from_u8(byte),
                TsFrameRate::Unknown,
                "rate {byte}"
            );
        }
    }

    let aspect: [(u8, TsAspectRatio); 3] = [
        (2, TsAspectRatio::Aspect4_3),
        (3, TsAspectRatio::Aspect16_9),
        (4, TsAspectRatio::Aspect2_21),
    ];
    for &(byte, variant) in &aspect {
        assert_eq!(TsAspectRatio::from_u8(byte), variant, "aspect {byte}");
    }
    for byte in 0..=u8::MAX {
        if !aspect.iter().any(|&(b, _)| b == byte) {
            assert_eq!(
                TsAspectRatio::from_u8(byte),
                TsAspectRatio::Unknown,
                "aspect {byte}"
            );
        }
    }

    let layout: [(u8, TsChannelLayout); 4] = [
        (1, TsChannelLayout::ChannellayoutMono),
        (3, TsChannelLayout::ChannellayoutStereo),
        (6, TsChannelLayout::ChannellayoutMulti),
        (12, TsChannelLayout::ChannellayoutCombo),
    ];
    for &(byte, variant) in &layout {
        assert_eq!(TsChannelLayout::from_u8(byte), variant, "layout {byte}");
    }
    for byte in 0..=u8::MAX {
        if !layout.iter().any(|&(b, _)| b == byte) {
            assert_eq!(
                TsChannelLayout::from_u8(byte),
                TsChannelLayout::Unknown,
                "layout {byte}"
            );
        }
    }

    let sample: [(u8, TsSampleRate); 5] = [
        (1, TsSampleRate::Samplerate48),
        (4, TsSampleRate::Samplerate96),
        (5, TsSampleRate::Samplerate192),
        (12, TsSampleRate::Samplerate48_192),
        (14, TsSampleRate::Samplerate48_96),
    ];
    for &(byte, variant) in &sample {
        assert_eq!(TsSampleRate::from_u8(byte), variant, "sample {byte}");
    }
    for byte in 0..=u8::MAX {
        if !sample.iter().any(|&(b, _)| b == byte) {
            assert_eq!(
                TsSampleRate::from_u8(byte),
                TsSampleRate::Unknown,
                "sample {byte}"
            );
        }
    }
}
