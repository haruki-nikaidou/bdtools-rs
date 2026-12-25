use super::*;
use crate::lang::Tables;

const S: u64 = 1_000_000_000;
const MS: i64 = 1_000_000;

fn option(flag: &str, text: &str) -> Result<TrackOptions, Error> {
    let tables = Tables::builtin();
    let (selection, options) = parse::track_option(flag, text, &tables, Normalize::Canonical)?;
    assert_eq!(selection, TrackSel::Id(3));
    Ok(options)
}

fn assert_invalid<T: std::fmt::Debug>(result: Result<T, Error>, text: &str) {
    assert!(
        matches!(result, Err(Error::Invalid(_))),
        "{text}: {result:?}"
    );
}

#[test]
fn a_track_option_applies_to_one_track_or_all() {
    assert_eq!(
        parse::track_selection("-1:a:b").unwrap(),
        (TrackSel::All, Some("a:b"))
    );
    assert_eq!(
        parse::track_selection("7").unwrap(),
        (TrackSel::Id(7), None)
    );
    for text in ["-2:1", "", ":1", "x:1", "+1:1"] {
        assert_invalid(parse::track_selection(text), text);
    }
}

#[test]
fn sync_moves_and_scales() {
    let sync = parse::sync("-1500,2").unwrap();
    assert_eq!(sync.timestamp(1000 * MS), 500 * MS);
    assert_eq!(sync.duration(40), 80);
    let sync = parse::sync("0.5,25/23.976").unwrap();
    assert_eq!(sync.offset, 500_000);
    assert_eq!((sync.ratio.num(), sync.ratio.den()), (3125, 2997));
    assert_eq!(sync.timestamp(2997), 503_125);
    // Halves are rounded up on both sides of zero, so that distances stay.
    let half = parse::sync("0,1/2").unwrap();
    assert_eq!([-3, -1, 1, 3].map(|ts| half.timestamp(ts)), [-1, 0, 1, 2]);
    assert_eq!(parse::sync("+200").unwrap().offset, 200 * MS);
    for text in ["", "x", "1/2", "1,", "1,0", "1,1/0", "1,-1", "--1", "1,2,3"] {
        assert_invalid(parse::sync(text), text);
    }
}

#[test]
fn track_options_are_parsed_by_flag() {
    type Change = fn(&mut TrackOptions);
    let cases: [(&str, &str, Change); 44] = [
        ("sync", "3:10", |o| o.sync = parse::sync("10").ok()),
        ("cues", "3:none", |o| o.cues = Some(CueMode::None)),
        ("cues", "3:iframes", |o| o.cues = Some(CueMode::Keyframes)),
        ("default-track-flag", "3", |o| {
            o.default_track_flag = Some(true)
        }),
        ("track-enabled-flag", "3:0", |o| {
            o.track_enabled_flag = Some(false)
        }),
        ("forced-display-flag", "3:yes", |o| {
            o.forced_display_flag = Some(true)
        }),
        ("hearing-impaired-flag", "3:1", |o| {
            o.hearing_impaired_flag = Some(true)
        }),
        ("visual-impaired-flag", "3:true", |o| {
            o.visual_impaired_flag = Some(true)
        }),
        ("text-descriptions-flag", "3:no", |o| {
            o.text_descriptions_flag = Some(false)
        }),
        ("original-flag", "3:false", |o| {
            o.original_flag = Some(false)
        }),
        ("commentary-flag", "3", |o| o.commentary_flag = Some(true)),
        ("track-name", "3:a: b", |o| {
            o.track_name = Some("a: b".into())
        }),
        ("track-name", "3:", |o| o.track_name = Some(String::new())),
        ("tags", "3:c:/x.xml", |o| o.tags = Some("c:/x.xml".into())),
        ("timestamps", "3:x", |o| o.timestamps = Some("x".into())),
        ("default-duration", "3:25p", |o| {
            o.default_duration = Some(40_000_000)
        }),
        ("compression", "3:zlib", |o| {
            o.compression = Some(Compression::Zlib)
        }),
        ("lacing", "3:auto", |o| o.lacing = Some(LacingMode::Auto)),
        ("aac-is-sbr", "3:0", |o| o.aac_is_sbr = Some(false)),
        ("audio-emphasis", "3:fm_75", |o| o.audio_emphasis = Some(5)),
        ("reduce-to-core", "3", |o| o.reduce_to_core = true),
        ("remove-dialog-normalization-gain", "3", |o| {
            o.remove_dialog_normalization_gain = true
        }),
        ("fourcc", "3:XVID", |o| o.fourcc = Some(*b"XVID")),
        ("display-dimensions", "3:640x480", |o| {
            o.display_dimensions = Some((640, 480))
        }),
        ("aspect-ratio", "3:16/9", |o| {
            o.aspect_ratio = Ratio::parse("16/9")
        }),
        ("aspect-ratio-factor", "3:1.5", |o| {
            o.aspect_ratio_factor = Ratio::parse("3/2")
        }),
        ("cropping", "3:1,2,3,4", |o| o.cropping = Some([1, 2, 3, 4])),
        ("color-matrix-coefficients", "3:9", |o| {
            o.color_matrix_coefficients = Some(9)
        }),
        ("color-bits-per-channel", "3:10", |o| {
            o.color_bits_per_channel = Some(10)
        }),
        ("chroma-subsample", "3:1,0", |o| {
            o.chroma_subsample = Some((1, 0))
        }),
        ("cb-subsample", "3:1,1", |o| o.cb_subsample = Some((1, 1))),
        ("chroma-siting", "3:1,2", |o| o.chroma_siting = Some((1, 2))),
        ("color-range", "3:3", |o| o.color_range = Some(3)),
        ("color-transfer-characteristics", "3:16", |o| {
            o.color_transfer_characteristics = Some(16)
        }),
        ("color-primaries", "3:22", |o| o.color_primaries = Some(22)),
        ("max-content-light", "3:1000", |o| {
            o.max_content_light = Some(1000)
        }),
        ("max-frame-light", "3:400", |o| {
            o.max_frame_light = Some(400)
        }),
        (
            "chromaticity-coordinates",
            "3:0.1,0.2,0.3,0.4,0.5,0.6",
            |o| o.chromaticity_coordinates = Some([0.1, 0.2, 0.3, 0.4, 0.5, 0.6]),
        ),
        ("white-color-coordinates", "3:0.3,0.4", |o| {
            o.white_color_coordinates = Some([0.3, 0.4])
        }),
        ("projection-private", "3:0x01 ff", |o| {
            o.projection_private = Some(vec![1, 255])
        }),
        ("projection-pose-yaw", "3:-1.5", |o| {
            o.projection_pose_yaw = Some(-1.5)
        }),
        ("field-order", "3:9", |o| o.field_order = Some(9)),
        ("stereo-mode", "3:anaglyph_cyan_red", |o| {
            o.stereo_mode = Some(10)
        }),
        ("sub-charset", "3:cp1252", |o| {
            o.sub_charset = Some("cp1252".into())
        }),
    ];
    for (flag, text, change) in cases {
        let mut expected = TrackOptions::default();
        change(&mut expected);
        assert_eq!(option(flag, text).unwrap(), expected, "--{flag} {text}");
    }
    let language = option("language", "3:ger").unwrap().language.unwrap();
    assert_eq!((&*language.ietf, &*language.iso639_2), ("de", "ger"));
}

#[test]
fn bad_track_options_are_refused() {
    let cases = [
        ("cues", "3"),
        ("cues", "3:keyframes"),
        ("default-track-flag", "3:2"),
        ("track-name", "3"),
        ("language", "3:xx-nonsense"),
        ("language", "3"),
        ("tags", "3:"),
        ("default-duration", "3:25"),
        ("compression", "3:mpeg4_p2"),
        ("audio-emphasis", "3:2"),
        ("reduce-to-core", "3:1"),
        ("fourcc", "3:XVI"),
        ("fourcc", "3:X\u{E9}D"),
        ("display-dimensions", "3:640x0"),
        ("aspect-ratio", "3:16/0"),
        ("cropping", "3:1,2,3"),
        ("chroma-siting", "3:3,0"),
        ("color-range", "3:4"),
        ("max-luminance", "3:-1"),
        ("max-luminance", "3:inf"),
        ("projection-type", "3:4"),
        ("projection-private", "3:123"),
        ("field-order", "3:3"),
        ("stereo-mode", "3:15"),
        ("no-such-flag", "3:1"),
    ];
    for (flag, text) in cases {
        assert_invalid(option(flag, text), &format!("--{flag} {text}"));
    }
}

#[test]
fn options_of_a_track_win_over_those_of_all_tracks() {
    let tables = Tables::builtin();
    let mut input = InputSpec::default();
    for (flag, text) in [
        ("track-name", "2:first"),
        ("track-name", "2:second"),
        ("track-name", "-1:all"),
        ("aspect-ratio", "-1:4/3"),
        ("display-dimensions", "2:10x10"),
        ("compression", "-1:none"),
    ] {
        let option = parse::track_option(flag, text, &tables, Normalize::Off);
        input.tracks.push(option.unwrap());
    }
    let two = input.track_options(2);
    assert_eq!(two.track_name.as_deref(), Some("second"));
    assert_eq!(two.compression, Some(Compression::None));
    assert_eq!(two.display_dimensions, Some((10, 10)));
    assert_eq!(two.aspect_ratio, None);
    let other = input.track_options(0);
    assert_eq!(other.track_name.as_deref(), Some("all"));
    assert_eq!(other.aspect_ratio, Ratio::parse("4/3"));
}

#[test]
fn options_for_the_ffmpeg_reader_are_reported() {
    for (flag, text) in [
        ("reduce-to-core", "3"),
        ("remove-dialog-normalization-gain", "3"),
        ("fix-bitstream-timing-information", "3"),
        ("aac-is-sbr", "3"),
        ("fourcc", "3:XVID"),
        ("sub-charset", "3:cp1252"),
    ] {
        let mut input = InputSpec::default();
        assert_eq!(input.ffmpeg_only_flag(), None);
        let options = option(flag, text).unwrap();
        input.tracks.push((TrackSel::Id(3), options));
        assert_eq!(input.ffmpeg_only_flag(), Some(&*format!("--{flag}")));
    }
    let off = option("fix-bitstream-timing-information", "3:0").unwrap();
    assert_eq!(off.ffmpeg_only_flag(), None);
}

#[test]
fn tracks_are_selected_by_id_and_language() {
    let tables = Tables::builtin();
    let list = |text: &str| parse::track_list(text, &tables, Normalize::Canonical);
    let language = |tag| lang_of(tag, &tables);
    let selected = |text: &str| -> Vec<u64> {
        let options = FileOptions {
            audio_tracks: Some(list(text).unwrap()),
            no_video: true,
            ..FileOptions::default()
        };
        assert!(!options.selects_track(TrackKind::Video, 1, None));
        assert!(options.selects_track(TrackKind::Subtitle, 1, None));
        let tracks = [Some("en"), Some("en-GB"), Some("ja"), None];
        (0..4)
            .filter(|&tid| {
                let language = tracks[tid as usize].map(language);
                options.selects_track(TrackKind::Audio, tid, language.as_ref())
            })
            .collect()
    };
    assert_eq!(selected("2,3"), [2, 3]);
    assert_eq!(selected("!2,0"), [1, 3]);
    assert_eq!(selected("eng"), [0, 1]);
    assert_eq!(selected("en-GB,2"), [1, 2]);
    assert_eq!(selected("!jpn"), [0, 1, 3]);
    for text in ["", "!", "1,,2", "1 2", "-1", "qqqq"] {
        assert_invalid(list(text), text);
    }

    let mut options = FileOptions {
        audio_tracks: Some(list("!2").unwrap()),
        ..FileOptions::default()
    };
    assert!(!options.names_track(TrackKind::Audio, 2));
    options.audio_tracks = Some(list("2,ja").unwrap());
    assert!(options.names_track(TrackKind::Audio, 2));
    assert!(!options.names_track(TrackKind::Audio, 3));
    options.check().unwrap();
    options.no_audio = true;
    assert_invalid(options.check(), "--no-audio with a list");
}

fn lang_of(tag: &str, tables: &Tables) -> Language {
    crate::lang::parse(tag, tables, Normalize::Off).unwrap()
}

#[test]
fn attachments_are_selected_by_id() {
    let scopes = |text: &str| {
        let options = FileOptions {
            attachments: Some(parse::attachment_list(text).unwrap()),
            ..FileOptions::default()
        };
        [1, 2, 3].map(|id| options.attachment_scope(id))
    };
    let (all, first) = (Some(AttachmentScope::All), Some(AttachmentScope::First));
    assert_eq!(scopes("1:first,3"), [first, None, all]);
    assert_eq!(scopes("!1,2:all"), [None, None, all]);
    for text in ["", "1:last", "a", "1,"] {
        assert_invalid(parse::attachment_list(text), text);
    }
    let mut options = FileOptions::default();
    assert_eq!(options.attachment_scope(9), all);
    options.no_attachments = true;
    assert_eq!(options.attachment_scope(9), None);
}

#[test]
fn split_specifications() {
    let range = |start, end, join_previous| PartRange {
        start,
        end,
        join_previous,
    };
    let cases = [
        ("150000000", SplitSpec::Size(150_000_000)),
        ("700M", SplitSpec::Size(700 << 20)),
        ("size:3g", SplitSpec::Size(3 << 30)),
        ("size:1k", SplitSpec::Size(1024)),
        ("3600s", SplitSpec::Duration(3600 * S)),
        ("00:01:00.5", SplitSpec::Duration(60 * S + S / 2)),
        ("duration:01:30", SplitSpec::Duration(90 * S)),
        (
            "timestamps:01:20:00,45s,45s",
            SplitSpec::Timestamps(vec![45 * S, 4800 * S]),
        ),
        ("frames:237,120", SplitSpec::Frames(vec![120, 237])),
        ("chapters:all", SplitSpec::Chapters(ChapterSplit::All)),
        (
            "chapters:5,8",
            SplitSpec::Chapters(ChapterSplit::Numbers(vec![5, 8])),
        ),
        (
            "parts:00:01:20-00:02:45,+350s-",
            SplitSpec::Parts(vec![
                range(Some(80 * S), Some(165 * S), false),
                range(Some(350 * S), None, true),
            ]),
        ),
        // A missing start is the end of the range before.
        (
            "parts-frames:-430,-500,2512-",
            SplitSpec::PartsFrames(vec![
                range(None, Some(430), false),
                range(Some(430), Some(500), false),
                range(Some(2512), None, false),
            ]),
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(parse::split(text).unwrap(), expected, "{text}");
    }
    for text in [
        "",
        "0",
        "k",
        "size:",
        "1.5g",
        "0s",
        "duration:5",
        "timestamps:",
        "frames:0",
        "chapters:0",
        "chapters:some",
        "parts:10s",
        "parts:+0s-1s",
        "parts:5s-5s",
        "parts:5s-,6s-7s",
        "parts:5s-9s,8s-10s",
        "nonsense:1",
    ] {
        assert_invalid(parse::split(text), text);
    }
}

#[test]
fn numbers_of_tracks_and_inputs() {
    assert_eq!(parse::track_order("0:1,1:0").unwrap(), [(0, 1), (1, 0)]);
    assert_invalid(parse::track_order("0"), "0");
    assert_eq!(
        parse::append_to("1:2:0:3").unwrap(),
        [AppendMapping {
            src_input: 1,
            src_tid: 2,
            dst_input: 0,
            dst_tid: 3,
        }]
    );
    for text in ["1:2:0", "1:2:0:3:4", ""] {
        assert_invalid(parse::append_to(text), text);
    }
}

#[test]
fn values_of_global_options() {
    use parse::{cluster_length, date, probe_range_percentage, seed, timestamp_scale};
    assert_eq!(cluster_length("7").unwrap(), ClusterLength::Blocks(7));
    assert_eq!(
        cluster_length("100ms").unwrap(),
        ClusterLength::Duration(S / 10)
    );
    for text in ["0", "65536", "99ms", "32001ms", "5s"] {
        assert_invalid(cluster_length(text), text);
    }
    assert_eq!(timestamp_scale("-1").unwrap(), TimestampScale::AudioSample);
    assert_eq!(
        timestamp_scale("1000").unwrap(),
        TimestampScale::Nanoseconds(1000)
    );
    assert_invalid(timestamp_scale("999"), "999");

    let utc = date("2017-03-28T15:28:00Z").unwrap();
    assert_eq!(date("2017-03-28 17:28:00+02:00").unwrap(), utc);
    assert_invalid(date("2017-03-28T15:28:00"), "no offset");

    assert_eq!(seed("42"), 42);
    // The published FNV-1a hash of "foobar".
    assert_eq!(seed("foobar"), 0x8594_4171_F739_67E8);

    assert_eq!(probe_range_percentage("0.3").unwrap(), 0.3);
    assert_invalid(probe_range_percentage("0"), "0");
    assert_invalid(probe_range_percentage("101"), "101");

    assert_eq!(parse::append_mode("track").unwrap(), AppendMode::Track);
    assert_invalid(parse::append_mode("x"), "x");
    assert_eq!(parse::normalize("extlang").unwrap(), Normalize::Extlang);
    assert_invalid(parse::normalize("x"), "x");
}

#[test]
fn segment_uids_are_numbers_or_files() {
    let uid = "0x00 0x01 0x02 03 04050607 08090a0b0c0d0e0f";
    let expected = SegmentUidSource::Uid(std::array::from_fn(|i| i as u8));
    let uids = parse::segment_uids(&format!("{uid},=a.mkv")).unwrap();
    assert_eq!(uids[0].resolve().unwrap()[15], 15);
    assert_eq!(uids, [expected, SegmentUidSource::File("a.mkv".into())]);
    for text in ["", "=", "00", "zz"] {
        assert_invalid(parse::segment_uid(text), text);
    }
}

#[test]
fn the_output_name_can_ask_for_webm() {
    let mut job = MergeJob {
        output: "x.WebM".into(),
        ..MergeJob::default()
    };
    assert!(job.is_webm());
    job.output = "webm".into();
    assert!(!job.is_webm());
    job.global.webm = true;
    assert!(job.is_webm());
}

/// Options as a command line gives them: flag and argument.
fn input(options: &[(&str, &str)]) -> InputSpec {
    let tables = Tables::builtin();
    let parse = |&(flag, text): &(&str, &str)| {
        parse::track_option(flag, text, &tables, Normalize::Canonical).unwrap()
    };
    InputSpec {
        tracks: options.iter().map(parse).collect(),
        ..InputSpec::default()
    }
}

#[test]
fn encoding_options_of_a_track_are_collected() {
    let input = input(&[
        ("crf", "-1:30"),
        ("video-codec", "-1:libx265"),
        ("audio-codec", "-1:flac"),
        ("crf", "0:18"),
        ("codec-option", "0:x265-params=aq-mode=3:hdr10=1"),
        ("preset", "0:slow"),
        ("video-codec", "0:libx264"),
        ("bitrate", "0:1.5M"),
        ("pix-fmt", "0:yuv420p10le"),
        ("video-filter", "0:crop=10:20,scale=-2:720"),
        ("audio-filter", "-1:aresample=44100"),
        ("audio-codec", "2:copy"),
    ]);
    let option = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let video = EncodeSpec {
        threads: None,
        encoder: "libx264".into(),
        // The last value of a name counts, so the one for all tracks comes first.
        options: vec![
            option("crf", "30"),
            option("crf", "18"),
            option("x265-params", "aq-mode=3:hdr10=1"),
            option("preset", "slow"),
        ],
        bit_rate: Some(1_500_000),
        pix_fmt: Some("yuv420p10le".into()),
        filter: Some("crop=10:20,scale=-2:720".into()),
    };
    assert_eq!(input.encode_spec(0, TrackKind::Video).unwrap(), Some(video));
    let audio = EncodeSpec {
        encoder: "flac".into(),
        options: vec![option("crf", "30")],
        filter: Some("aresample=44100".into()),
        ..EncodeSpec::default()
    };
    assert_eq!(input.encode_spec(1, TrackKind::Audio).unwrap(), Some(audio));
    assert_eq!(input.encode_spec(2, TrackKind::Audio).unwrap(), None);
    assert_eq!(input.encode_spec(3, TrackKind::Subtitle).unwrap(), None);
    assert_eq!(input.ffmpeg_only_flag(), Some("--video-codec"));
}

#[test]
fn copying_needs_no_encoder() {
    let input = input(&[("video-codec", "0:copy"), ("audio-codec", "-1:copy")]);
    assert_eq!(input.encode_spec(0, TrackKind::Video).unwrap(), None);
    assert_eq!(input.encode_spec(1, TrackKind::Audio).unwrap(), None);
    assert_eq!(input.ffmpeg_only_flag(), None);
}

#[test]
fn encoding_options_must_fit_the_track() {
    let cases = [
        (
            "video-codec",
            "0:libx264",
            TrackKind::Audio,
            "--video-codec",
        ),
        (
            "video-codec",
            "0:copy",
            TrackKind::Subtitle,
            "--video-codec",
        ),
        ("audio-codec", "0:flac", TrackKind::Video, "--audio-codec"),
        ("pix-fmt", "0:yuv420p", TrackKind::Audio, "--pix-fmt"),
        ("crf", "0:20", TrackKind::Subtitle, "--codec-option"),
        // Without an encoder the option would have no effect.
        ("crf", "0:20", TrackKind::Video, "not encoded"),
    ];
    for (flag, text, kind, message) in cases {
        let result = input(&[(flag, text)]).encode_spec(0, kind);
        let error = result.unwrap_err().to_string();
        assert!(error.contains(message), "{flag}: {error}");
    }
}

#[test]
fn encoding_values_are_checked() {
    for (flag, text) in [
        ("video-codec", "3:"),
        ("codec-option", "3:crf"),
        ("codec-option", "3:=5"),
        ("crf", "3:"),
        ("bitrate", "3:0"),
        ("bitrate", "3:5G"),
        ("bitrate", "3:-5k"),
        ("pix-fmt", "3"),
        ("audio-filter", "3:"),
    ] {
        assert_invalid(option(flag, text), text);
    }
    let bit_rate = |text| option("bitrate", text).unwrap().encode.bit_rate;
    assert_eq!(bit_rate("3:640k"), Some(640_000));
    assert_eq!(bit_rate("3:4000"), Some(4000));
    assert_eq!(parse::threads("8").unwrap(), 8);
    for text in ["", "-1", "x", "1025"] {
        assert_invalid(parse::threads(text), text);
    }
}
