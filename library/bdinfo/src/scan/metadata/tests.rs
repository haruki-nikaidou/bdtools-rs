use super::*;
use crate::clpi::{self, clips};
use crate::mpls;
use crate::mpls::playlists::{
    build_item, build_item_codec, build_mpls, chapter_entry, comb_info, pl_stream,
};
use crate::stream::{
    HevcExtendedData, Pid, TsAspectRatio, TsAudioStream, TsFrameRate, TsGraphicsStream,
    TsStreamType, TsTextStream, TsVideoFormat, TsVideoStream,
};

const VIDEO_ONLY: [u8; 7] = [1, 0, 0, 0, 0, 0, 0];

fn view(file: &[u8]) -> ScanPlaylist {
    ScanPlaylist::new(&mpls::parse("00000.mpls", file).unwrap())
}

/// The type, format and frame rate of a video stream.
fn video_format(stream: &TsStream) -> (TsStreamType, TsVideoFormat, TsFrameRate, TsAspectRatio) {
    let TsStream::Video(video) = stream else {
        panic!("not a video stream: {stream:?}");
    };
    (
        video.base.stream_type,
        video.video_format(),
        video.frame_rate(),
        video.aspect_ratio,
    )
}

fn names(playlist: &ScanPlaylist) -> Vec<&str> {
    let clips = playlist.stream_clips.iter();
    clips.map(|clip| clip.name.as_str()).collect()
}

#[test]
fn derives_clips_streams_and_chapters() {
    let mut streams = Vec::new();
    streams.extend(pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0])); // AVC, 1080p, 24 fps
    streams.extend(pl_stream(1, 0x1100, 0x86, [0x61, b'd', b'e', b'u'])); // DTS-HD MA
    streams.extend(pl_stream(3, 0x1200, 0x90, [b'e', b'n', b'g', 0])); // PG
    streams.extend(pl_stream(1, 0x1A00, 0x92, [0, b'j', b'p', b'n'])); // text subtitles
    streams.extend(pl_stream(2, 0x1300, 0x91, [b'd', b'e', b'u', 0])); // IG
    streams.extend(pl_stream(4, 0x1101, 0x81, [0x31, b'f', b'r', b'a'])); // secondary AC-3
    streams.extend(comb_info(&[]));
    streams.extend(pl_stream(1, 0x1B01, 0x20, [0, 0, 0, 0])); // secondary MVC
    streams.extend(comb_info(&[]));
    streams.extend(comb_info(&[]));
    let counts = [1, 1, 2, 1, 1, 1, 0];
    let first = build_item("00000", 2_700_000, 4_500_000, None, counts, &streams);
    // Declares the video PID again, as 576i with 29.97 fps, and is a third of the
    // playlist.
    let streams = pl_stream(1, 0x1011, 0x1B, [0x24, 0x20, 0, 0]);
    let second = build_item("00017", 2_700_000, 3_600_000, None, VIDEO_ONLY, &streams);
    let marks = [
        chapter_entry(1, 0, 2_700_000),
        chapter_entry(1, 1, 2_700_000),
        chapter_entry(2, 0, 0),
        chapter_entry(1, 1, 3_555_000), // exactly 1 s before the end
        chapter_entry(1, 99, 2_700_000),
    ];
    let playlist = view(&build_mpls(0x10, &[first, second], &marks));

    assert_eq!(playlist.name, "00000.MPLS");
    assert!(playlist.mvc_base_view_r);
    assert_eq!(playlist.angle_count, 0);
    assert_eq!(
        playlist.stream_clips,
        [
            ScanClip {
                name: "00000.M2TS".to_owned(),
                time_in: 60.0,
                time_out: 100.0,
                relative_time_in: 0.0,
                relative_time_out: 40.0,
                length: 40.0,
                relative_length: 40.0 / 60.0,
                chapters: vec![60.0],
                ..ScanClip::default()
            },
            ScanClip {
                name: "00017.M2TS".to_owned(),
                time_in: 60.0,
                time_out: 80.0,
                relative_time_in: 40.0,
                relative_time_out: 60.0,
                length: 20.0,
                relative_length: 20.0 / 60.0,
                chapters: vec![60.0],
                ..ScanClip::default()
            },
        ]
    );
    assert!(playlist.stream_clips[0].relative_time_in.is_sign_positive());
    assert_eq!(playlist.chapters, [0.0, 40.0]);

    let types: Vec<(u16, TsStreamType)> = playlist
        .playlist_streams
        .iter()
        .map(|(&pid, stream)| (pid, stream.stream_type()))
        .collect();
    assert_eq!(
        types,
        [
            (0x1011, TsStreamType::AvcVideo),
            (0x1100, TsStreamType::DtsHdMasterAudio),
            (0x1101, TsStreamType::Ac3Audio),
            (0x1200, TsStreamType::PresentationGraphics),
            (0x1300, TsStreamType::InteractiveGraphics),
            (0x1A00, TsStreamType::Subtitle),
        ]
    );
    let audio = &playlist.playlist_streams[&0x1100];
    assert_eq!(audio.base().language_code(), Some("deu"));
    assert_eq!(
        video_format(&playlist.playlist_streams[&0x1011]),
        (
            TsStreamType::AvcVideo,
            TsVideoFormat::Videoformat576i,
            TsFrameRate::Framerate29_97,
            TsAspectRatio::Unknown,
        )
    );
    assert!(playlist.streams.is_empty());
    assert!(playlist.angle_streams.is_empty());
}

#[test]
fn bit_31_is_not_part_of_a_time() {
    const HIGH_BIT: u32 = 0x8000_0000;
    let streams = pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0]);
    let (time_in, time_out) = (HIGH_BIT | 2_700_000, HIGH_BIT | 4_500_000);
    let item = build_item("00000", time_in, time_out, None, VIDEO_ONLY, &streams);
    let mark = chapter_entry(1, 0, HIGH_BIT | 2_700_000);
    let playlist = view(&build_mpls(0, &[item], &[mark]));
    assert_eq!(playlist.chapters, [0.0]);
    let clip = &playlist.stream_clips[0];
    assert_eq!((clip.time_in, clip.time_out), (60.0, 100.0));
    assert_eq!(clip.chapters, [60.0]);
}

#[test]
fn further_angles_follow_the_main_clip() {
    let streams = pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0]);
    let item = |name, time_out, angles| {
        build_item(
            name,
            2_700_000,
            time_out,
            Some(angles),
            VIDEO_ONLY,
            &streams,
        )
    };
    let items = [
        item("00000", 4_500_000, &["00010", "00021"]),
        item("00017", 3_600_000, &["00030"]),
    ];
    let playlist = view(&build_mpls(0, &items, &[chapter_entry(1, 1, 2_700_000)]));

    assert_eq!(playlist.angle_count, 2);
    assert_eq!(
        names(&playlist),
        [
            "00000.M2TS",
            "00010.M2TS",
            "00021.M2TS",
            "00017.M2TS",
            "00030.M2TS"
        ]
    );
    let angles: Vec<i32> = playlist
        .stream_clips
        .iter()
        .map(|clip| clip.angle_index)
        .collect();
    assert_eq!(angles, [0, 1, 2, 0, 1]);
    // Only main clips count for the length and have a share of it.
    assert_eq!(playlist.stream_clips[0].relative_length, 40.0 / 60.0);
    assert_eq!(
        playlist.stream_clips[4],
        ScanClip {
            angle_index: 1,
            name: "00030.M2TS".to_owned(),
            time_in: 60.0,
            time_out: 80.0,
            relative_time_in: 40.0,
            relative_time_out: 60.0,
            length: 20.0,
            ..ScanClip::default()
        }
    );
    // Marks count play items, not clips.
    assert_eq!(playlist.chapters, [40.0]);
    assert_eq!(playlist.stream_clips[3].chapters, [60.0]);
}

#[test]
fn the_codec_selects_the_extension() {
    let items = [
        build_item_codec(
            "00000",
            *b"FMTS",
            0,
            4_500_000,
            Some(&["00009"]),
            [0; 7],
            &[],
        ),
        build_item("00100", 0, 4_500_000, None, [0; 7], &[]),
    ];
    let playlist = view(&build_mpls(0, &items, &[]));
    assert_eq!(names(&playlist), ["00000.FMTS", "00009.FMTS", "00100.M2TS"]);
}

#[test]
fn a_short_item_does_not_replace_a_stream() {
    // The second item is 1 s of 100 s: exactly the share that is not enough.
    let format = |second_length| {
        let first = pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0]); // 1080p
        let mut second = pl_stream(1, 0x1011, 0x1B, [0x24, 0x20, 0, 0]); // 576i
        second.extend(pl_stream(1, 0x1012, 0x1B, [0x24, 0x20, 0, 0]));
        let counts = [2, 0, 0, 0, 0, 0, 0];
        let items = [
            build_item("00000", 0, 4_455_000, None, VIDEO_ONLY, &first),
            build_item("00017", 0, second_length, None, counts, &second),
        ];
        let playlist = view(&build_mpls(0, &items, &[]));
        // A new PID is taken in any case.
        assert!(playlist.playlist_streams.contains_key(&0x1012));
        video_format(&playlist.playlist_streams[&0x1011]).1
    };
    assert_eq!(format(45_000), TsVideoFormat::Videoformat1080p);
    assert_eq!(format(46_000), TsVideoFormat::Videoformat576i);
}

#[test]
fn a_playlist_without_length_has_no_finite_shares() {
    let item = build_item("00000", 45_000, 45_000, None, [0; 7], &[]);
    let playlist = view(&build_mpls(0, &[item], &[chapter_entry(1, 0, 45_000)]));
    assert!(playlist.stream_clips[0].relative_length.is_nan());
    assert!(playlist.chapters.is_empty());
}

#[test]
fn clip_streams_are_keyed_by_pid() {
    let entry = clips::entry_bytes;
    let mut clip_data = vec![0, 2];
    clip_data.extend(clips::program_header(5));
    clip_data.extend(entry(0x1011, 0x1B, [0x62, 0x30, 0, 0])); // AVC
    clip_data.extend(entry(0x1100, 0x86, [0x61, b'd', b'e', b'u']));
    clip_data.extend(entry(0x1200, 0x90, [b'e', b'n', b'g', 0]));
    clip_data.extend(entry(0x1B00, 0x20, [0; 4])); // MVC
    clip_data.extend(entry(0x1C00, 0x99, [0; 4])); // unknown
    clip_data.extend(clips::program_header(2));
    clip_data.extend(entry(0x1011, 0x24, [0x62, 0x30, 0, 0])); // HEVC
    clip_data.extend(entry(0x1200, 0x99, [0; 4]));
    let info = clpi::parse("00000.clpi", &clips::wrap_clip_data(&clip_data)).unwrap();
    let clip = ScanClipInfo::new(&info);
    assert_eq!(clip.name, "00000.CLPI");
    let pids: Vec<u16> = clip.streams.keys().copied().collect();
    assert_eq!(pids, [0x1011, 0x1100, 0x1200]);
    // The later entry wins, unless it gives no stream.
    assert_eq!(
        video_format(&clip.streams[&0x1011]),
        (
            TsStreamType::HevcVideo,
            TsVideoFormat::Videoformat1080p,
            TsFrameRate::Framerate24,
            TsAspectRatio::Aspect16_9,
        )
    );
    assert_eq!(
        clip.streams[&0x1200].stream_type(),
        TsStreamType::PresentationGraphics
    );
    assert_eq!(clip.streams[&0x1100].base().language_code(), Some("deu"));
}

fn video(stream_type: TsStreamType) -> TsVideoStream {
    let mut stream = TsVideoStream::default();
    stream.base.stream_type = stream_type;
    stream
}

fn audio(stream_type: TsStreamType) -> TsAudioStream {
    let mut stream = TsAudioStream::default();
    stream.base.stream_type = stream_type;
    stream
}

fn core(channel_count: i32) -> Option<Box<TsAudioStream>> {
    Some(Box::new(TsAudioStream {
        channel_count,
        ..TsAudioStream::default()
    }))
}

#[test]
fn merging_adds_the_codec_detail_of_video() {
    let mut target = video(TsStreamType::HevcVideo);
    target.set_video_format(TsVideoFormat::Videoformat1080p);
    let mut source = video(TsStreamType::HevcVideo);
    source.encoding_profile = Some("Main 10".to_owned());
    source.extended_data = Some(HevcExtendedData::default());
    source.base.bit_rate = 5;
    source.base.is_vbr = true;

    let mut expected = target.clone();
    expected.encoding_profile = source.encoding_profile.clone();
    expected.extended_data = source.extended_data.clone();
    expected.base.bit_rate = 5;
    expected.base.is_vbr = true;
    let mut target = TsStream::Video(target);
    merge_stream(&mut target, &TsStream::Video(source));
    assert_eq!(target, TsStream::Video(expected));
}

#[test]
fn merging_adds_the_codec_detail_of_audio() {
    let mut target = audio(TsStreamType::DtsHdMasterAudio);
    target.base.set_language_code("jpn");
    target.sample_rate = 96_000;
    let mut source = audio(TsStreamType::DtsHdMasterAudio);
    source.channel_count = 6;
    source.lfe = 1;
    source.sample_rate = 48_000;
    source.bit_depth = 24;
    source.dial_norm = -27;
    source.audio_mode = TsAudioMode::Extended;
    source.has_extensions = true;
    source.ext_data = Some("x".to_owned());
    source.core_stream = core(0);

    let mut expected = source.clone();
    expected.base.set_language_code("jpn");
    expected.sample_rate = 96_000;
    let mut merged = TsStream::Audio(target);
    merge_stream(&mut merged, &TsStream::Audio(source));
    assert_eq!(merged, TsStream::Audio(expected));
}

#[test]
fn merging_keeps_the_lower_dialogue_level_and_an_existing_core() {
    let mut target = audio(TsStreamType::Ac3TrueHdAudio);
    target.dial_norm = -31;
    target.core_stream = core(9);
    target.audio_mode = TsAudioMode::Surround;
    let mut source = audio(TsStreamType::Ac3TrueHdAudio);
    source.dial_norm = -27;
    source.core_stream = core(5);
    let expected = TsStream::Audio(target.clone());
    let mut merged = TsStream::Audio(target);
    merge_stream(&mut merged, &TsStream::Audio(source));
    assert_eq!(merged, expected);
}

#[test]
fn merging_replaces_the_captions_of_graphics() {
    let mut target = TsGraphicsStream::default();
    target.base.stream_type = TsStreamType::PresentationGraphics;
    let source = TsGraphicsStream {
        width: 1920,
        height: 1080,
        captions: 5,
        forced_captions: 1,
        ..target.clone()
    };
    let mut merged = TsStream::Graphics(target);
    merge_stream(&mut merged, &TsStream::Graphics(source.clone()));
    assert_eq!(merged, TsStream::Graphics(source));
}

#[test]
fn merging_text_copies_only_whether_the_rate_varies() {
    let mut target = TsTextStream::default();
    target.base.is_vbr = false;
    let mut merged = TsStream::Text(target);
    merge_stream(&mut merged, &TsStream::Text(TsTextStream::default()));
    assert_eq!(merged, TsStream::Text(TsTextStream::default()));
}

#[test]
fn streams_of_different_types_are_not_merged() {
    let mut source = video(TsStreamType::AvcVideo);
    source.base.bit_rate = 999;
    let mut merged = TsStream::Audio(audio(TsStreamType::Ac3Audio));
    merge_stream(&mut merged, &TsStream::Video(source));
    assert_eq!(merged, TsStream::Audio(audio(TsStreamType::Ac3Audio)));
}

#[test]
fn only_selected_streams_are_merged() {
    let presented = || {
        BTreeMap::from([
            (0x1200, TsStream::Graphics(TsGraphicsStream::default())),
            (0x1011, TsStream::Video(TsVideoStream::default())),
        ])
    };
    let mut streams = presented();
    let captions = TsStream::Graphics(TsGraphicsStream {
        captions: 837,
        width: 1920,
        height: 1080,
        ..TsGraphicsStream::default()
    });
    let mut scanned_video = TsVideoStream::default();
    scanned_video.encoding_profile = Some("High Profile 4.1".to_owned());
    let scanned = BTreeMap::from([
        (0x1200, captions.clone()),
        (0x1011, TsStream::Video(scanned_video)),
        (0x1300, TsStream::Graphics(TsGraphicsStream::default())),
    ]);
    merge_streams(&mut streams, &scanned, |stream| {
        matches!(stream, TsStream::Graphics(_))
    });
    let mut expected = presented();
    expected.insert(0x1200, captions);
    assert_eq!(streams, expected);
}

#[test]
fn backfilling_reaches_the_streams_of_every_angle() {
    let mut clip_video = video(TsStreamType::AvcVideo);
    clip_video.base.pid = Pid::new(0x1011);
    let presented = BTreeMap::from([(0x1011, TsStream::Video(clip_video.clone()))]);
    let mut playlist = ScanPlaylist {
        streams: presented.clone(),
        angle_streams: vec![presented],
        ..ScanPlaylist::default()
    };
    let mut scanned = clip_video;
    scanned.base.is_vbr = true;
    scanned.encoding_profile = Some("High Profile 4.1".to_owned());
    let expected = BTreeMap::from([(0x1011, TsStream::Video(scanned))]);
    let mut streams = expected.clone();
    streams.insert(0x1012, TsStream::Video(video(TsStreamType::MvcVideo)));

    backfill_playlist_detail(&mut playlist, &streams);
    assert_eq!(playlist.streams, expected);
    assert_eq!(playlist.angle_streams, [expected]);
}

#[test]
fn siblings_of_a_stream_file_share_its_stem() {
    assert_eq!(clip_stem("00000.M2TS"), "00000");
    assert_eq!(clip_stem("00000.FMTS"), "00000");
    assert_eq!(clip_stem("noext"), "noext");
    assert_eq!(interleaved_name("00000.M2TS"), "00000.SSIF");
}

fn candidate(streams: &BTreeMap<u16, TsStream>) -> ClipCandidate<'_> {
    ClipCandidate {
        streams,
        scanned: None,
        length: 10.0,
        relative_length: 1.0,
        has_stream_file: true,
        has_interleaved_file: false,
    }
}

fn some_streams(count: u16) -> BTreeMap<u16, TsStream> {
    (0..count)
        .map(|pid| (pid, TsStream::Audio(TsAudioStream::default())))
        .collect()
}

#[test]
fn the_reference_clip_is_long_and_has_many_streams() {
    let (two, five) = (some_streams(2), some_streams(5));
    // The number of streams, the length and the presence of the chosen clip.
    let chosen = |clips: &[ClipCandidate<'_>]| {
        select_reference(clips).map(|clip| (clip.streams.len(), clip.length, clip.has_stream_file))
    };
    let first = candidate(&two);
    assert_eq!(chosen(&[]), None);
    assert_eq!(chosen(&[first]), Some((2, 10.0, true)));

    let missing = ClipCandidate {
        has_stream_file: false,
        ..first
    };
    assert_eq!(chosen(&[missing, first]), Some((2, 10.0, true)));

    let richer = candidate(&five);
    assert_eq!(chosen(&[first, richer]), Some((5, 10.0, true)));
    let short = ClipCandidate {
        relative_length: 0.01,
        ..richer
    };
    assert_eq!(chosen(&[first, short]), Some((2, 10.0, true)));

    let longer = ClipCandidate {
        length: 20.0,
        ..first
    };
    assert_eq!(chosen(&[first, longer]), Some((2, 20.0, true)));
    let longer_missing = ClipCandidate {
        has_stream_file: false,
        ..longer
    };
    assert_eq!(chosen(&[first, longer_missing]), Some((2, 10.0, true)));
}

#[test]
fn a_quick_pass_leaves_no_counts() {
    let clip = |payload_bytes, packet_count, packet_seconds| ScanClip {
        name: "00000.M2TS".to_owned(),
        payload_bytes,
        packet_count,
        packet_seconds,
        ..ScanClip::default()
    };
    let mut playlists = [ScanPlaylist {
        stream_clips: vec![clip(9, 8, 7.0)],
        ..ScanPlaylist::default()
    }];
    clear_measurements(&mut playlists);
    assert_eq!(playlists[0].stream_clips, [clip(0, 0, 0.0)]);
}

fn playlist_with_angles(angle_count: usize) -> ScanPlaylist {
    ScanPlaylist {
        angle_count,
        ..ScanPlaylist::default()
    }
}

/// The streams of a clip with AVC video.
fn video_clip() -> BTreeMap<u16, TsStream> {
    let mut stream = video(TsStreamType::AvcVideo);
    stream.base.pid = Pid::new(0x1011);
    BTreeMap::from([(0x1011, TsStream::Video(stream))])
}

#[test]
fn a_playlist_gets_uncounted_copies_of_the_reference_streams() {
    let mut streams = video_clip();
    let mut english = audio(TsStreamType::Ac3Audio);
    english.base.pid = Pid::new(0x1100);
    english.base.set_language_code("eng");
    streams.insert(0x1100, TsStream::Audio(english.clone()));

    let mut file = TsStreamFile::new("00000.m2ts");
    let mut scanned = video(TsStreamType::AvcVideo);
    scanned.base.pid = Pid::new(0x1011);
    scanned.base.is_vbr = true;
    scanned.base.payload_bytes = 999;
    scanned.encoding_profile = Some("High Profile 4.1".to_owned());
    file.streams
        .insert(0x1011, TsStream::Video(scanned.clone()));
    let reference = ClipCandidate {
        scanned: Some(&file),
        ..candidate(&streams)
    };
    let mut playlist = playlist_with_angles(2);
    resolve_streams(&mut playlist, &reference, false);

    scanned.base.payload_bytes = 0;
    let expected = BTreeMap::from([
        (0x1011, TsStream::Video(scanned.clone())),
        (0x1100, TsStream::Audio(english)),
    ]);
    assert_eq!(playlist.streams, expected);
    let angle = |angle_index| {
        let mut copy = scanned.clone();
        copy.base.angle_index = angle_index;
        BTreeMap::from([(0x1011, TsStream::Video(copy))])
    };
    assert_eq!(playlist.angle_streams, [angle(1), angle(2)]);
}

/// A stream file whose dependent view was found.
fn scanned_with_mvc(interleaved: bool) -> TsStreamFile {
    let mut file = TsStreamFile::new("00000.m2ts");
    file.interleaved_name = interleaved.then(|| "00000.SSIF".to_owned());
    file.streams.insert(MVC_PID, mvc_stream());
    file
}

#[test]
fn a_dependent_view_is_only_taken_from_an_interleaved_file() {
    let streams = video_clip();
    let resolved = |streams, file| {
        let mut playlist = playlist_with_angles(0);
        let reference = ClipCandidate {
            scanned: Some(file),
            ..candidate(streams)
        };
        resolve_streams(&mut playlist, &reference, false);
        playlist.streams.remove(&MVC_PID)
    };
    let (interleaved, plain) = (scanned_with_mvc(true), scanned_with_mvc(false));
    assert_eq!(resolved(&streams, &interleaved), Some(mvc_stream()));
    assert_eq!(resolved(&streams, &plain), None);

    // What the clip information lists under that PID stays.
    let mut own = audio(TsStreamType::Ac3Audio);
    own.base.pid = Pid::new(MVC_PID);
    let own = TsStream::Audio(own);
    let mut declared = streams.clone();
    declared.insert(MVC_PID, own.clone());
    assert_eq!(resolved(&declared, &interleaved), Some(own));
}

#[test]
fn a_dependent_view_is_expected_of_a_clip_with_an_interleaved_file() {
    let streams = video_clip();
    let resolved = |has_interleaved_file, expects_mvc| {
        let mut playlist = playlist_with_angles(1);
        let reference = ClipCandidate {
            has_interleaved_file,
            ..candidate(&streams)
        };
        resolve_streams(&mut playlist, &reference, expects_mvc);
        let angle = playlist.angle_streams[0].contains_key(&MVC_PID);
        assert_eq!(playlist.streams.contains_key(&MVC_PID), angle);
        playlist.streams.remove(&MVC_PID)
    };
    assert_eq!(resolved(true, true), Some(mvc_stream()));
    assert_eq!(resolved(false, true), None);
    assert_eq!(resolved(true, false), None);
}

#[test]
fn an_expected_dependent_view_goes_when_the_file_has_none() {
    let mvc = || BTreeMap::from([(MVC_PID, mvc_stream())]);
    let keeps_mvc = |streams, scanned| {
        let mut playlist = playlist_with_angles(1);
        playlist.streams = mvc();
        playlist.angle_streams = vec![mvc()];
        let reference = ClipCandidate {
            scanned,
            ..candidate(streams)
        };
        remove_absent_mvc(&mut playlist, &reference);
        let is_kept = !playlist.streams.is_empty();
        assert_eq!(!playlist.angle_streams[0].is_empty(), is_kept);
        is_kept
    };
    let nothing = BTreeMap::new();
    let without = TsStreamFile::new("00000.m2ts");
    let with = scanned_with_mvc(true);
    assert!(!keeps_mvc(&nothing, Some(&without)));
    assert!(keeps_mvc(&nothing, Some(&with)));
    // The file could not be read.
    assert!(keeps_mvc(&nothing, None));
    // The clip information lists it.
    assert!(keeps_mvc(&mvc(), Some(&without)));
}
