use super::playlists::{
    build_item, build_item_codec, build_mpls, build_mpls_with_sub_paths, chapter_entry, comb_info,
    pl_stream, sub_path, sub_play_item,
};
use super::*;
use crate::stream::{
    TsAspectRatio, TsChannelLayout, TsFrameRate, TsStream, TsStreamType, TsVideoFormat,
    coded_stream,
};

const EOF: &str = "unexpected end of input";

fn m2ts(stem: &str) -> ClipRef {
    ClipRef {
        stem: stem.to_owned(),
        codec: ClipCodec::M2ts,
    }
}

fn entry(pid: u16, coding_type: u8, format: u8, rate: u8, language: Option<&str>) -> StnStream {
    StnStream {
        pid,
        sub_path_id: None,
        sub_clip_id: None,
        coding_type,
        format,
        rate,
        char_code: 0,
        language: language.map(str::to_owned),
    }
}

fn chapter(play_item: u16, time: u32) -> Mark {
    Mark {
        kind: 1,
        play_item,
        time,
        entry_es_pid: 0,
        duration: 0,
    }
}

fn built(stream: &StnStream) -> Option<TsStream> {
    coded_stream(
        stream.pid,
        stream.coding_type,
        stream.format,
        stream.rate,
        None,
        stream.language.as_deref(),
    )
}

fn built_video(stream: &StnStream) -> (TsStreamType, TsVideoFormat, TsFrameRate, TsAspectRatio) {
    let Some(TsStream::Video(video)) = built(stream) else {
        panic!("not a video stream: {stream:?}");
    };
    assert_eq!(video.base.pid.get(), stream.pid);
    (
        video.base.stream_type,
        video.video_format(),
        video.frame_rate(),
        video.aspect_ratio,
    )
}

fn stream_type(stream: &StnStream) -> Option<TsStreamType> {
    built(stream).map(|stream| stream.stream_type())
}

fn pids(streams: &[StnStream]) -> Vec<u16> {
    streams.iter().map(|stream| stream.pid).collect()
}

/// Two play items. The first has every kind of stream and every type of entry;
/// the second declares PID 0x1011 again with other attributes.
fn comprehensive_mpls() -> Vec<u8> {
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
    let first = build_item(
        "00000",
        2_700_000,
        4_500_000,
        None,
        [1, 1, 2, 1, 1, 1, 0],
        &streams,
    );
    let streams = pl_stream(1, 0x1011, 0x1B, [0x24, 0x20, 0, 0]); // 576i, 29.97 fps
    let second = build_item(
        "00017",
        2_700_000,
        3_600_000,
        None,
        [1, 0, 0, 0, 0, 0, 0],
        &streams,
    );
    let marks = [
        chapter_entry(1, 0, 2_700_000),
        chapter_entry(1, 1, 2_700_000),
        chapter_entry(2, 0, 0),
        chapter_entry(1, 1, 3_555_000),
        chapter_entry(1, 99, 2_700_000),
    ];
    build_mpls(0x10, &[first, second], &marks)
}

#[test]
fn parses_a_full_playlist() {
    let playlist = parse("00000.mpls", &comprehensive_mpls()).unwrap();

    assert_eq!(playlist.version, *b"0300");
    assert_eq!(playlist.name, "00000.MPLS");
    assert!(playlist.mvc_base_view_r);
    assert!(playlist.sub_paths.is_empty());

    let [first, second] = playlist.items.as_slice() else {
        panic!("{} play items", playlist.items.len());
    };
    assert_eq!(first.clip, m2ts("00000"));
    assert_eq!((first.in_time, first.out_time), (2_700_000, 4_500_000));
    assert!(!first.is_multi_angle);
    assert!(first.angles.is_empty());
    assert_eq!(second.clip, m2ts("00017"));
    assert_eq!((second.in_time, second.out_time), (2_700_000, 3_600_000));

    assert_eq!(
        first.streams,
        StnTable {
            video: vec![entry(0x1011, 0x1B, 6, 2, None)],
            audio: vec![entry(0x1100, 0x86, 6, 1, Some("deu"))],
            pg: vec![
                StnStream {
                    sub_path_id: Some(0),
                    ..entry(0x1200, 0x90, 0, 0, Some("eng"))
                },
                entry(0x1A00, 0x92, 0, 0, Some("jpn")),
            ],
            ig: vec![StnStream {
                sub_path_id: Some(0),
                sub_clip_id: Some(0),
                ..entry(0x1300, 0x91, 0, 0, Some("deu"))
            }],
            secondary_audio: vec![StnStream {
                sub_path_id: Some(0),
                ..entry(0x1101, 0x81, 3, 1, Some("fra"))
            }],
            secondary_video: vec![entry(0x1B01, 0x20, 0, 0, None)],
        }
    );
    assert_eq!(
        second.streams,
        StnTable {
            video: vec![entry(0x1011, 0x1B, 2, 4, None)],
            ..StnTable::default()
        }
    );
    assert_eq!(
        playlist.marks,
        [
            chapter(0, 2_700_000),
            chapter(1, 2_700_000),
            Mark {
                kind: 2,
                ..chapter(0, 0)
            },
            chapter(1, 3_555_000),
            chapter(99, 2_700_000),
        ]
    );
}

#[test]
fn entries_build_the_streams_they_describe() {
    let playlist = parse("00000.mpls", &comprehensive_mpls()).unwrap();
    let streams = &playlist.items[0].streams;

    assert_eq!(
        built_video(&streams.video[0]),
        (
            TsStreamType::AvcVideo,
            TsVideoFormat::Videoformat1080p,
            TsFrameRate::Framerate24,
            TsAspectRatio::Unknown,
        )
    );
    assert_eq!(
        built_video(&playlist.items[1].streams.video[0]),
        (
            TsStreamType::AvcVideo,
            TsVideoFormat::Videoformat576i,
            TsFrameRate::Framerate29_97,
            TsAspectRatio::Unknown,
        )
    );
    let Some(TsStream::Audio(audio)) = built(&streams.audio[0]) else {
        panic!("not an audio stream");
    };
    assert_eq!(audio.base.stream_type, TsStreamType::DtsHdMasterAudio);
    assert_eq!(audio.channel_layout, TsChannelLayout::ChannellayoutMulti);
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(audio.base.language_code(), Some("deu"));
    assert_eq!(
        stream_type(&streams.pg[0]),
        Some(TsStreamType::PresentationGraphics)
    );
    assert_eq!(stream_type(&streams.pg[1]), Some(TsStreamType::Subtitle));
    assert_eq!(
        stream_type(&streams.ig[0]),
        Some(TsStreamType::InteractiveGraphics)
    );
    assert_eq!(
        stream_type(&streams.secondary_audio[0]),
        Some(TsStreamType::Ac3Audio)
    );
    assert_eq!(stream_type(&streams.secondary_video[0]), None);
}

/// A playlist with one play item that has one video stream.
fn one_item(in_time: u32, out_time: u32, marks: &[Vec<u8>]) -> Vec<u8> {
    let streams = pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0]);
    let item = build_item(
        "00000",
        in_time,
        out_time,
        None,
        [1, 0, 0, 0, 0, 0, 0],
        &streams,
    );
    build_mpls(0, &[item], marks)
}

#[test]
fn times_are_masked_to_31_bits() {
    let mark = chapter_entry(1, 0, 0x8000_0000 | 2_700_000);
    let file = one_item(0x8000_0000 | 2_700_000, 0x8000_0000 | 4_500_000, &[mark]);
    let playlist = parse("p.mpls", &file).unwrap();
    assert_eq!(playlist.items[0].in_time, 2_700_000);
    assert_eq!(playlist.items[0].out_time, 4_500_000);
    assert_eq!(playlist.marks, [chapter(0, 2_700_000)]);
}

/// Two play items with two and one further angles.
fn multi_angle_mpls() -> Vec<u8> {
    let streams = pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0]);
    let counts = [1, 0, 0, 0, 0, 0, 0];
    let first = build_item(
        "00000",
        2_700_000,
        4_500_000,
        Some(&["00010", "00021"]),
        counts,
        &streams,
    );
    let second = build_item(
        "00017",
        2_700_000,
        3_600_000,
        Some(&["00030"]),
        counts,
        &streams,
    );
    build_mpls(0, &[first, second], &[])
}

#[test]
fn parses_multi_angle_items() {
    let playlist = parse("p.mpls", &multi_angle_mpls()).unwrap();
    let [first, second] = playlist.items.as_slice() else {
        panic!("{} play items", playlist.items.len());
    };
    assert!(first.is_multi_angle);
    assert_eq!(first.clip, m2ts("00000"));
    assert_eq!(first.angles, [m2ts("00010"), m2ts("00021")]);
    assert!(second.is_multi_angle);
    assert_eq!(second.clip, m2ts("00017"));
    assert_eq!(second.angles, [m2ts("00030")]);
    assert_eq!((second.in_time, second.out_time), (2_700_000, 3_600_000));
    // The stream number table behind the angles is still found.
    assert_eq!(pids(&first.streams.video), [0x1011]);
    assert_eq!(pids(&second.streams.video), [0x1011]);
    assert!(!playlist.mvc_base_view_r);
}

#[test]
fn an_angle_table_with_only_the_first_angle_adds_no_clip() {
    let item = build_item("00000", 0, 45_000, Some(&[]), [0; 7], &[]);
    let mut file = build_mpls(0, &[item], &[]);
    for angle_count in [1, 0] {
        file[0x3C + 10 + 34] = angle_count;
        let playlist = parse("p.mpls", &file).unwrap();
        assert!(playlist.items[0].is_multi_angle);
        assert!(playlist.items[0].angles.is_empty());
    }
}

#[test]
fn the_codec_identifier_selects_the_stream_file() {
    let fmts = build_item_codec(
        "00000",
        *b"FMTS",
        0,
        4_500_000,
        Some(&["00009"]),
        [0; 7],
        &[],
    );
    let other = build_item("00100", 0, 4_500_000, None, [0; 7], &[]);
    let playlist = parse("00000.mpls", &build_mpls(0, &[fmts, other], &[])).unwrap();
    let fmts = |stem: &str| ClipRef {
        stem: stem.to_owned(),
        codec: ClipCodec::Fmts,
    };
    assert_eq!(playlist.items[0].clip, fmts("00000"));
    assert_eq!(playlist.items[0].angles, [fmts("00009")]);
    assert_eq!(playlist.items[1].clip, m2ts("00100"));
}

#[test]
fn a_pid_declared_by_two_items_is_kept_in_both() {
    let first = pl_stream(1, 0x1011, 0x1B, [0x62, 0x30, 0, 0]);
    let second = pl_stream(1, 0x1011, 0x1B, [0x24, 0x20, 0, 0]);
    let counts = [1, 0, 0, 0, 0, 0, 0];
    let items = [
        build_item("00000", 0, 4_455_000, None, counts, &first),
        build_item("00017", 0, 45_000, None, counts, &second),
    ];
    let playlist = parse("p.mpls", &build_mpls(0, &items, &[])).unwrap();
    assert_eq!(playlist.items[0].out_time, 4_455_000);
    assert_eq!(playlist.items[1].out_time, 45_000);
    assert_eq!(
        playlist.items[0].streams.video,
        [entry(0x1011, 0x1B, 6, 2, None)]
    );
    assert_eq!(
        playlist.items[1].streams.video,
        [entry(0x1011, 0x1B, 2, 4, None)]
    );
}

/// Parses a playlist whose one play item has `streams`.
fn parse_streams(counts: [u8; 7], streams: &[u8]) -> StnTable {
    let item = build_item("00000", 2_700_000, 4_500_000, None, counts, streams);
    let mut playlist = parse("p.mpls", &build_mpls(0, &[item], &[])).unwrap();
    playlist.items.remove(0).streams
}

#[test]
fn the_entry_type_selects_the_pid_offset() {
    let mut streams = Vec::new();
    for (entry_type, pid) in [(1, 0x1001), (2, 0x1002), (3, 0x1003), (4, 0x1004), (7, 0)] {
        streams.extend(pl_stream(entry_type, pid, 0x1B, [0x62, 0x30, 0, 0]));
    }
    let table = parse_streams([5, 0, 0, 0, 0, 0, 0], &streams);
    assert_eq!(pids(&table.video), [0x1001, 0x1002, 0x1003, 0x1004, 0]);
}

#[test]
fn entries_name_their_sub_path_and_clip() {
    let mut in_sub_clip = pl_stream(2, 0x1200, 0x90, [b'e', b'n', b'g', 0]);
    in_sub_clip.splice(2..4, [5, 6]);
    let mut in_sub_path = pl_stream(3, 0x1A00, 0x92, [2, b'j', b'p', b'n']);
    in_sub_path[2] = 7;
    let table = parse_streams([0, 0, 2, 0, 0, 0, 0], &[in_sub_clip, in_sub_path].concat());
    assert_eq!(
        table.pg,
        [
            StnStream {
                sub_path_id: Some(5),
                sub_clip_id: Some(6),
                ..entry(0x1200, 0x90, 0, 0, Some("eng"))
            },
            StnStream {
                sub_path_id: Some(7),
                char_code: 2,
                ..entry(0x1A00, 0x92, 0, 0, Some("jpn"))
            },
        ]
    );
}

/// The picture-in-picture subtitle entry lies between the PG and IG entries.
fn pip_pg_streams() -> Vec<u8> {
    let mut streams = Vec::new();
    streams.extend(pl_stream(1, 0x1200, 0x90, [b'e', b'n', b'g', 0]));
    streams.extend(pl_stream(1, 0x1210, 0x90, [b'f', b'r', b'a', 0]));
    streams.extend(pl_stream(1, 0x1300, 0x91, [b'd', b'e', b'u', 0]));
    streams
}

const PIP_PG_COUNTS: [u8; 7] = [0, 0, 1, 1, 0, 0, 1];

#[test]
fn picture_in_picture_subtitles_are_stepped_over() {
    let table = parse_streams(PIP_PG_COUNTS, &pip_pg_streams());
    assert_eq!(table.pg, [entry(0x1200, 0x90, 0, 0, Some("eng"))]);
    assert_eq!(table.ig, [entry(0x1300, 0x91, 0, 0, Some("deu"))]);
}

#[test]
fn secondary_entries_skip_their_reference_lists() {
    let mut streams = Vec::new();
    streams.extend(pl_stream(1, 0x1A10, 0xA1, [0x31, b'e', b'n', b'g']));
    streams.extend(comb_info(&[1])); // padded
    streams.extend(pl_stream(1, 0x1A11, 0xA2, [0x31, b'f', b'r', b'a']));
    streams.extend(comb_info(&[]));
    streams.extend(pl_stream(1, 0x1B10, 0x1B, [0x62, 0x30, 0, 0]));
    streams.extend(comb_info(&[1, 2]));
    streams.extend(comb_info(&[3])); // padded
    streams.extend(pl_stream(1, 0x1B11, 0x1B, [0x62, 0x30, 0, 0]));
    streams.extend(comb_info(&[]));
    streams.extend(comb_info(&[]));
    let table = parse_streams([0, 0, 0, 0, 2, 2, 0], &streams);
    assert_eq!(
        table,
        StnTable {
            secondary_audio: vec![
                entry(0x1A10, 0xA1, 3, 1, Some("eng")),
                entry(0x1A11, 0xA2, 3, 1, Some("fra")),
            ],
            secondary_video: vec![
                entry(0x1B10, 0x1B, 6, 2, None),
                entry(0x1B11, 0x1B, 6, 2, None),
            ],
            ..StnTable::default()
        }
    );
    assert_eq!(
        stream_type(&table.secondary_audio[0]),
        Some(TsStreamType::Ac3PlusSecondaryAudio)
    );
    assert_eq!(
        stream_type(&table.secondary_audio[1]),
        Some(TsStreamType::DtsHdSecondaryAudio)
    );
}

#[test]
fn entries_of_unknown_kind_are_kept_without_coding_info() {
    let mut streams = pl_stream(1, 0x1500, 0x99, [0x62, 0x30, 0, 0]);
    streams.extend(pl_stream(1, 0x1600, 0x20, [0x62, 0x30, 0, 0])); // MVC
    let table = parse_streams([2, 0, 0, 0, 0, 0, 0], &streams);
    assert_eq!(
        table.video,
        [
            entry(0x1500, 0x99, 0, 0, None),
            entry(0x1600, 0x20, 0, 0, None)
        ]
    );
    assert!(table.video.iter().all(|stream| built(stream).is_none()));
}

#[test]
fn video_entries_have_no_aspect_ratio() {
    // The byte behind the format holds the dynamic range of HEVC, here 2, which
    // would be 4:3 as an aspect ratio.
    let streams = pl_stream(1, 0x1011, 0x24, [0x62, 0x20, 0, 0]);
    let table = parse_streams([1, 0, 0, 0, 0, 0, 0], &streams);
    assert_eq!(
        built_video(&table.video[0]),
        (
            TsStreamType::HevcVideo,
            TsVideoFormat::Videoformat1080p,
            TsFrameRate::Framerate24,
            TsAspectRatio::Unknown,
        )
    );
}

#[test]
fn accepts_all_four_versions_and_rejects_others() {
    let mut file = comprehensive_mpls();
    for version in [*b"0100", *b"0200", *b"0240", *b"0300"] {
        file.splice(4..8, version);
        assert_eq!(parse("p.mpls", &file).unwrap().version, version);
    }
    file.splice(4..8, *b"XXXX");
    assert_eq!(
        parse("p.mpls", &file).unwrap_err().to_string(),
        "unknown file type: MPLSXXXX"
    );
}

#[test]
fn rejects_truncated_files() {
    let pip_pg = build_item(
        "00000",
        2_700_000,
        4_500_000,
        None,
        PIP_PG_COUNTS,
        &pip_pg_streams(),
    );
    let mark = chapter_entry(1, 0, 2_700_000);
    // A chapter needs its first 8 bytes only; the rest of the entry is optional.
    let files = [
        (multi_angle_mpls(), 0),
        (build_mpls(0, &[pip_pg], &[mark]), 6),
    ];
    for (file, optional) in files {
        for length in 0..=file.len() {
            let result = parse("t.mpls", &file[..length]);
            if length < file.len() - optional {
                assert_eq!(result.unwrap_err().to_string(), EOF, "length {length}");
            } else {
                assert!(result.is_ok(), "length {length}");
            }
        }
    }
}

#[test]
fn a_mark_that_is_no_chapter_may_be_cut_off() {
    let file = one_item(0, 4_500_000, &[chapter_entry(2, 3, 90_000)]);
    let mark = |length: usize| parse("p.mpls", &file[..length]).unwrap().marks.remove(0);
    assert_eq!(
        mark(file.len()),
        Mark {
            kind: 2,
            ..chapter(3, 90_000)
        }
    );
    assert_eq!(
        mark(file.len() - 12),
        Mark {
            kind: 2,
            ..chapter(0, 0)
        }
    );
    assert_eq!(
        parse("p.mpls", &file[..file.len() - 13])
            .unwrap_err()
            .to_string(),
        EOF
    );
}

#[test]
fn marks_carry_their_stream_and_duration() {
    let mut mark = chapter_entry(1, 0, 90_000);
    mark.splice(8..14, [0xFF, 0xFF, 0, 0, 0xAF, 0xC8]);
    let playlist = parse("p.mpls", &one_item(0, 4_500_000, &[mark])).unwrap();
    assert_eq!(playlist.marks[0].entry_es_pid, 0xFFFF);
    assert_eq!(playlist.marks[0].duration, 45_000);
}

#[test]
fn play_items_carry_their_connection_and_clock() {
    let mut item = build_item("00000", 0, 45_000, Some(&[]), [0; 7], &[]);
    item[12] |= 5;
    item[13] = 3;
    let playlist = parse("p.mpls", &build_mpls(0, &[item], &[])).unwrap();
    assert!(playlist.items[0].is_multi_angle);
    assert_eq!(playlist.items[0].connection_condition, 5);
    assert_eq!(playlist.items[0].stc_id, 3);
}

fn sub_path_mpls() -> Vec<u8> {
    let item = build_item("00000", 0, 4_500_000, None, [0; 7], &[]);
    let mut several_clips = sub_play_item("00003", 45_000, 90_000, 1, 135_000);
    several_clips.extend_from_slice(&[2, 0]); // clip count, then the second clip
    several_clips.extend_from_slice(b"00004M2TS\0");
    several_clips[1] += 12;
    let text = sub_path(
        4,
        false,
        &[sub_play_item("00001", 27_000_000, 27_045_000, 0, 90_000)],
    );
    let menu = sub_path(
        3,
        true,
        &[several_clips, sub_play_item("00005", 0, 45_000, 2, 180_000)],
    );
    build_mpls_with_sub_paths(0, &[item], &[text, menu], &[chapter_entry(1, 0, 90_000)])
}

#[test]
fn parses_sub_paths() {
    let playlist = parse("p.mpls", &sub_path_mpls()).unwrap();
    assert_eq!(playlist.items.len(), 1);
    assert_eq!(playlist.marks, [chapter(0, 90_000)]);
    let item = |stem, in_time, out_time, sync_play_item, sync_start_pts| SubPlayItem {
        clip: m2ts(stem),
        in_time,
        out_time,
        sync_play_item,
        sync_start_pts,
    };
    assert_eq!(
        playlist.sub_paths,
        [
            SubPath {
                kind: 4,
                is_repeat: false,
                items: vec![item("00001", 27_000_000, 27_045_000, 0, 90_000)],
            },
            SubPath {
                kind: 3,
                is_repeat: true,
                items: vec![
                    item("00003", 45_000, 90_000, 1, 135_000),
                    item("00005", 0, 45_000, 2, 180_000),
                ],
            },
        ]
    );
}

#[test]
fn damaged_sub_paths_end_the_list_without_failing_the_file() {
    let intact = sub_path_mpls();
    // Play item: 2 + 32 bytes and an empty stream number table of 16.
    let first = 0x3C + 10 + 50;
    let second = first + 4 + 6 + 30;
    let parsed = |offset: usize, value: u8| {
        let mut file = intact.clone();
        file[offset] = value;
        let playlist = parse("p.mpls", &file).unwrap();
        assert_eq!(playlist.marks, [chapter(0, 90_000)]);
        playlist.sub_paths
    };

    // Lengths that point past the end of the file.
    assert_eq!(parsed(first, 0xFF).len(), 0);
    assert_eq!(parsed(second, 0xFF).len(), 1);
    // A length too short for the sub-path's own fields.
    assert_eq!(parsed(second + 3, 5).len(), 1);
    // More sub-paths announced than there are: the marks are not one.
    assert_eq!(parsed(0x3C + 9, 200).len(), 2);
    // A play item whose length leaves its sub-path, and one too short to be one.
    assert_eq!(parsed(first + 10, 0xFF)[0].items.len(), 0);
    assert_eq!(parsed(first + 11, 27)[0].items.len(), 0);
    // More play items announced than there are.
    assert_eq!(parsed(first + 9, 200)[0].items.len(), 1);
}

#[test]
fn normalizes_playlist_names() {
    assert_eq!(normalize_playlist_name("00800"), "00800.MPLS");
    assert_eq!(normalize_playlist_name("00800.mpls"), "00800.MPLS");
    assert_eq!(normalize_playlist_name("00800.MPLS"), "00800.MPLS");
    assert_eq!(normalize_playlist_name("feature.m2ts"), "FEATURE.M2TS");
}

#[test]
fn parses_the_big_buck_bunny_playlist() {
    let playlist = parse(
        "00000.mpls",
        include_bytes!("../../tests/fixtures/BigBuckBunny/BDMV/PLAYLIST/00000.mpls"),
    )
    .unwrap();
    assert_eq!(
        playlist,
        Playlist {
            name: "00000.MPLS".to_owned(),
            version: *b"0200",
            items: vec![PlayItem {
                clip: m2ts("00000"),
                angles: Vec::new(),
                is_multi_angle: false,
                connection_condition: 1,
                stc_id: 0,
                in_time: 27_000_000,
                out_time: 28_355_103,
                streams: StnTable {
                    video: vec![entry(0x1011, 0x1B, 6, 1, None)],
                    audio: vec![entry(0x1100, 0x80, 3, 1, Some("\0\0\0"))],
                    ..StnTable::default()
                },
            }],
            sub_paths: Vec::new(),
            marks: vec![Mark {
                entry_es_pid: 0xFFFF,
                ..chapter(0, 27_000_000)
            }],
            mvc_base_view_r: false,
        }
    );
}

#[test]
fn parses_the_multi_playlist_fixtures() {
    let files: [(&str, &[u8]); 3] = [
        (
            "00000.mpls",
            include_bytes!("../../tests/fixtures/MultiPlaylist/BDMV/PLAYLIST/00000.mpls"),
        ),
        (
            "00001.mpls",
            include_bytes!("../../tests/fixtures/MultiPlaylist/BDMV/PLAYLIST/00001.mpls"),
        ),
        (
            "00002.mpls",
            include_bytes!("../../tests/fixtures/MultiPlaylist/BDMV/PLAYLIST/00002.mpls"),
        ),
    ];
    let playlists = files.map(|(name, data)| parse(name, data).unwrap());
    for (playlist, (name, _)) in playlists.iter().zip(files) {
        assert_eq!(playlist.name, name.to_ascii_uppercase());
        assert_eq!(playlist.version, *b"0200");
        assert!(playlist.sub_paths.is_empty());
        for item in &playlist.items {
            assert_eq!(item.in_time, 0);
            assert_eq!(item.streams.video, [entry(0x1011, 0x1B, 6, 2, None)]);
            assert_eq!(item.streams.audio, [entry(0x1100, 0x81, 6, 1, Some("eng"))]);
        }
    }
    let clips = |playlist: &Playlist| -> Vec<(String, u32)> {
        let items = playlist.items.iter();
        items
            .map(|item| (item.clip.stem.clone(), item.out_time))
            .collect()
    };
    assert_eq!(clips(&playlists[0]), [("00011".to_owned(), 73_800_000)]);
    assert_eq!(clips(&playlists[1]), [("00022".to_owned(), 1_125_000)]);
    assert_eq!(
        clips(&playlists[2]),
        [
            ("00033".to_owned(), 900_000),
            ("00011".to_owned(), 73_800_000)
        ]
    );
    assert_eq!(
        playlists[0].marks,
        [
            chapter(0, 0),
            chapter(0, 27_000_000),
            chapter(0, 54_000_000),
            chapter(0, 67_500_000),
        ]
    );
    assert_eq!(
        playlists[1].marks,
        [chapter(0, 0), chapter(0, 360_000), chapter(0, 720_000)]
    );
    assert_eq!(
        playlists[2].marks,
        [
            chapter(0, 0),
            chapter(0, 450_000),
            chapter(1, 0),
            chapter(1, 27_000_000),
            chapter(1, 54_000_000),
            chapter(1, 67_500_000),
        ]
    );
}
