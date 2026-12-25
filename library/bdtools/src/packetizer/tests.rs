use super::testing::{audio_info, packet, pop_all, subtitle_info, video_info};
use super::*;

fn chain(info: &AvStreamInfo, opts: &PacketizerOptions) -> Vec<String> {
    bsf_chain(info, opts)
        .into_iter()
        .map(|(name, args)| match args {
            Some(args) => format!("{name}={args}"),
            None => name.to_owned(),
        })
        .collect()
}

#[test]
fn filters_depend_on_the_codec() {
    let opts = PacketizerOptions::default();
    let mut aac = audio_info(Id::AAC);
    assert_eq!(chain(&aac, &opts), ["aac_adtstoasc"]);
    aac.extradata = vec![0x11, 0x90];
    assert_eq!(chain(&aac, &opts), [""; 0]);
    let pgs = subtitle_info(Id::HDMV_PGS_SUBTITLE);
    assert_eq!(chain(&pgs, &opts), ["pgs_frame_merge"]);
    let text = subtitle_info(Id::MOV_TEXT);
    assert_eq!(chain(&text, &opts), ["mov2textsub"]);
    let asp = video_info(Id::MPEG4);
    assert_eq!(chain(&asp, &opts), ["mpeg4_unpack_bframes"]);
    let vp9 = video_info(Id::VP9);
    assert_eq!(chain(&vp9, &opts), ["vp9_superframe"]);

    let opts = PacketizerOptions {
        reduce_to_core: true,
        ..opts
    };
    for (codec, filter) in [
        (Id::DTS, "dca_core"),
        (Id::TRUEHD, "truehd_core"),
        (Id::EAC3, "eac3_core"),
    ] {
        assert_eq!(chain(&audio_info(codec), &opts), [filter]);
    }
    assert_eq!(chain(&audio_info(Id::AC3), &opts), [""; 0]);
}

#[test]
fn the_frame_rate_is_written_on_request() {
    let opts = PacketizerOptions {
        fix_timing: true,
        ..PacketizerOptions::default()
    };
    let expected = ["h264_metadata=tick_rate=48000/1001"];
    assert_eq!(chain(&video_info(Id::H264), &opts), expected);
    let expected = ["hevc_metadata=tick_rate=24000/1001"];
    assert_eq!(chain(&video_info(Id::HEVC), &opts), expected);
    assert_eq!(chain(&video_info(Id::VP8), &opts), [""; 0]);
}

#[test]
fn a_default_duration_stands_for_a_usual_rate() {
    let info = video_info(Id::H264);
    let rate = |default_duration| {
        let opts = PacketizerOptions {
            default_duration,
            ..PacketizerOptions::default()
        };
        nominal_frame_rate(&info, &opts)
    };
    assert_eq!(rate(None), Some((24000, 1001)));
    assert_eq!(rate(Some(40_000_000)), Some((25, 1)));
    assert_eq!(rate(Some(16_683_333)), Some((60000, 1001)));
    assert_eq!(rate(Some(33_366_667)), Some((30000, 1001)));
    assert_eq!(rate(Some(41_666_667)), Some((24, 1)));
    assert_eq!(rate(Some(12_345_678)), Some((1_000_000_000, 12_345_678)));
    assert_eq!(rate(Some(u64::MAX)), Some((1_000_000_000, u64::MAX)));
}

#[test]
fn codecs_without_a_mapping_are_unsupported() {
    let opts = PacketizerOptions::default();
    let is_unsupported =
        |info: &AvStreamInfo| matches!(create(info, &opts), Err(Error::Unsupported(_)));
    assert!(is_unsupported(&audio_info(Id::COOK)));
    assert!(is_unsupported(&audio_info(Id::ATRAC3)));
    assert!(is_unsupported(&video_info(Id::RV40)));
    assert!(is_unsupported(&subtitle_info(Id::EIA_608)));
    // Streams that libavformat could not probe.
    let mut info = video_info(Id::VP8);
    info.width = 0;
    assert!(is_unsupported(&info));
    let mut info = audio_info(Id::AC3);
    info.sample_rate = 0;
    assert!(is_unsupported(&info));
}

#[test]
fn every_simple_codec_has_its_id() {
    let opts = PacketizerOptions::default();
    let codec_id = |info: &AvStreamInfo| create(info, &opts).unwrap().codec_id().to_owned();
    for (codec, expected) in [
        (Id::MP1, "A_MPEG/L1"),
        (Id::MP2, "A_MPEG/L2"),
        (Id::MP3, "A_MPEG/L3"),
        (Id::MLP, "A_MLP"),
        (Id::TTA, "A_TTA1"),
        (Id::PCM_U8, "A_PCM/INT/LIT"),
        (Id::PCM_S24BE, "A_PCM/INT/BIG"),
        (Id::PCM_F64LE, "A_PCM/FLOAT/IEEE"),
    ] {
        assert_eq!(codec_id(&audio_info(codec)), expected);
    }
    for (codec, expected) in [(Id::VP8, "V_VP8"), (Id::VP9, "V_VP9"), (Id::FFV1, "V_FFV1")] {
        assert_eq!(codec_id(&video_info(codec)), expected);
    }
    for (codec, expected) in [
        (Id::DVD_SUBTITLE, "S_VOBSUB"),
        (Id::ASS, "S_TEXT/ASS"),
        (Id::MOV_TEXT, "S_TEXT/UTF8"),
    ] {
        assert_eq!(codec_id(&subtitle_info(codec)), expected);
    }
}

/// The timestamps, sort times and durations of what comes out for packets with these times.
fn frames(info: &AvStreamInfo, packets: &[AvPacket]) -> Vec<(i64, i64, Option<u64>)> {
    let mut packetizer = create(info, &PacketizerOptions::default()).unwrap();
    for packet in packets {
        packetizer.push(packet.clone()).unwrap();
    }
    packetizer.flush().unwrap();
    pop_all(&mut *packetizer)
        .into_iter()
        .map(|(sort_ts, frame)| (frame.timestamp, sort_ts, frame.duration))
        .collect()
}

#[test]
fn missing_times_follow_from_the_previous_frame() {
    let known = packet([1], 1000);
    let unknown = AvPacket {
        pts: None,
        dts: None,
        ..known.clone()
    };
    let without_duration = AvPacket {
        duration: None,
        ..unknown.clone()
    };
    let packets = [known, unknown, without_duration.clone(), without_duration];
    let mut info = audio_info(Id::AC3);
    info.frame_size = 48;
    // The last duration is the one of the entry, 1 ms.
    let expected = [
        (1000, 1000, Some(40)),
        (1040, 1040, Some(40)),
        (1080, 1080, None),
        (1_001_080, 1_001_080, None),
    ];
    assert_eq!(frames(&info, &packets), expected);
}

#[test]
fn a_missing_presentation_time_is_the_decoding_time_only_for_video() {
    let first = packet([1], 100);
    let second = AvPacket {
        pts: None,
        dts: Some(300),
        ..first.clone()
    };
    let packets = [first, second];
    let expected = [(100, 100, Some(40)), (300, 300, Some(40))];
    assert_eq!(frames(&video_info(Id::VP8), &packets), expected);
    let expected = [(100, 100, Some(40)), (140, 300, Some(40))];
    assert_eq!(frames(&audio_info(Id::AC3), &packets), expected);
}

#[test]
fn flags_are_taken_over() {
    let mut packetizer = create(&video_info(Id::VP8), &PacketizerOptions::default()).unwrap();
    let mut packet = packet([1], 0);
    packet.key = false;
    packet.disposable = true;
    packetizer.push(packet).unwrap();
    let (_, frame) = packetizer.pop().unwrap();
    assert!(!frame.keyframe && frame.discardable);
    assert_eq!(frame.track, 0);
}

#[test]
fn an_unknown_frame_size_follows_from_the_first_packet() {
    let mut info = audio_info(Id::AC3);
    (info.frame_size, info.sample_rate) = (0, 44_100);
    let opts = PacketizerOptions::default();
    let mut packetizer = create(&info, &opts).unwrap();
    assert_eq!(packetizer.entry(), None);
    // 1536 samples in the time base of MPEG-TS.
    let packet = AvPacket {
        duration: Some(3135 * 100_000 / 9),
        ..packet([1], 0)
    };
    packetizer.push(packet).unwrap();
    let entry = packetizer.entry().unwrap();
    assert_eq!(track::default_duration(&entry), Some(34_829_932));

    // The packets of PCM can have any size.
    let mut info = audio_info(Id::PCM_S16LE);
    info.frame_size = 0;
    let entry = create(&info, &opts).unwrap().entry().unwrap();
    assert_eq!(track::default_duration(&entry), None);
}

#[test]
fn priming_samples_are_before_zero() {
    let mut info = audio_info(Id::AAC);
    info.extradata = vec![0x11, 0x90];
    info.initial_padding = 312;
    // 6.5 ms, rounded by the container.
    let mut first = packet([1], -7_000_000);
    first.duration = Some(20_000_000);
    let second = AvPacket {
        pts: Some(13_000_000),
        dts: None,
        ..first.clone()
    };
    let times: Vec<_> = frames(&info, &[first, second])
        .into_iter()
        .map(|(timestamp, ..)| timestamp)
        .collect();
    assert_eq!(times, [0, 19_500_000]);
}
