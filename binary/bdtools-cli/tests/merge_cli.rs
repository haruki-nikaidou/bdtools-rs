//! `bdtools merge` as a program. Other tools say what is in the output.

#[path = "../../../library/bdtools/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use bdtools::time::parse_timestamp;
use common::OUT;
use serde_json::Value;

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn bdtools(args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .args(args)
        .output()
        .expect("run bdtools");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8"),
    }
}

fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

fn out(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

/// The output of a merge.
struct Muxed {
    path: PathBuf,
    json: Value,
}

/// Runs `bdtools merge -o <name> <args>`, which must exit with 0 and print no warning, and checks
/// that the output decodes without complaints.
fn merge(name: &str, args: &[&str]) -> Muxed {
    let path = out(name);
    let run = bdtools(&[&["merge", "-q", "-o", text(&path)], args].concat());
    assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
    assert_eq!((&*run.stdout, &*run.stderr), ("", ""), "{args:?}");
    let decoded = Command::new(common::tool("ffmpeg"))
        .args(["-v", "error", "-nostdin", "-i", text(&path)])
        .args(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"])
        .output()
        .expect("run ffmpeg");
    let messages = String::from_utf8_lossy(&decoded.stderr);
    assert_eq!(messages, "", "{args:?}");
    let json = identify(&path);
    assert_eq!(json["warnings"], Value::Array(vec![]), "{args:?}");
    Muxed { path, json }
}

fn identify(path: &Path) -> Value {
    serde_json::from_str(&common::run("mkvmerge", &["-J", text(path)])).expect("JSON")
}

impl Muxed {
    /// A property of a track.
    fn track(&self, tid: usize, name: &str) -> &Value {
        &self.json["tracks"][tid]["properties"][name]
    }

    fn container(&self, name: &str) -> &Value {
        &self.json["container"]["properties"][name]
    }

    /// A value of all tracks.
    fn each(&self, name: &str) -> Vec<&Value> {
        let tracks = self.json["tracks"].as_array().expect("tracks");
        tracks
            .iter()
            .map(|track| match name {
                "type" | "codec" => &track[name],
                _ => &track["properties"][name],
            })
            .collect()
    }

    /// The timestamps in milliseconds, sizes and checksums of all frames by track.
    fn frames(&self) -> BTreeMap<u64, Vec<(f64, u64, String)>> {
        frames(&self.path)
    }

    fn info(&self) -> String {
        let run = bdtools(&["info", "-a", text(&self.path)]);
        assert_eq!(run.code, Some(0), "{}", run.stderr);
        run.stdout
    }
}

fn frames(path: &Path) -> BTreeMap<u64, Vec<(f64, u64, String)>> {
    let run = bdtools(&["info", "-s", text(path)]);
    let mut frames: BTreeMap<u64, Vec<_>> = BTreeMap::new();
    for line in run
        .stdout
        .lines()
        .filter(|line| !line.starts_with("Track "))
    {
        let fields: Vec<&str> = line.split(", ").collect();
        let [track, timestamp, _, size, adler] = fields[..] else {
            panic!("{line}");
        };
        let track = track.rsplit(' ').next().expect("a number");
        let timestamp = timestamp.strip_prefix("timestamp ").expect("a timestamp");
        frames
            .entry(track.parse().expect("a number"))
            .or_default()
            .push((
                parse_timestamp(timestamp).expect("a timestamp") as f64 / 1e6,
                size.strip_prefix("size ")
                    .expect("a size")
                    .parse()
                    .expect("a size"),
                adler.to_owned(),
            ));
    }
    assert!(!frames.is_empty(), "{}", run.stderr);
    frames
}

fn vp9_opus_webm() -> PathBuf {
    common::avc_aac_mp4();
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-i", "avc_aac.mp4",
        "-c:v", "libvpx-vp9", "-deadline", "realtime", "-c:a", "libopus", OUT,
    ];
    common::media("vp9_opus.webm", "ffmpeg", &args)
}

fn subs_mkv() -> PathBuf {
    common::subs_srt();
    common::media("subs.mkv", "mkvmerge", &["-q", "-o", OUT, "subs.srt"])
}

#[test]
fn a_plain_merge_keeps_everything() {
    let source = common::ref_mkv();
    let muxed = merge("plain.mkv", &[text(&source)]);
    let expected = Muxed {
        json: identify(&source),
        path: source,
    };
    for name in [
        "type",
        "codec",
        "language",
        "language_ietf",
        "uid",
        "number",
        "default_duration",
        "codec_private_data",
        "pixel_dimensions",
        "display_dimensions",
        "default_track",
    ] {
        assert_eq!(muxed.each(name), expected.each(name), "{name}");
    }
    // mkvmerge rounds the duration of the last frame to milliseconds.
    let duration = |muxed: &Muxed| muxed.container("duration").as_u64().expect("a duration");
    let difference = duration(&muxed).abs_diff(duration(&expected));
    assert!(difference < 1_000_000, "{difference}");
    assert_eq!(muxed.frames(), expected.frames());
    let app = concat!("bdtools v", env!("CARGO_PKG_VERSION"));
    assert_eq!(muxed.container("writing_application"), app);
    assert!(muxed.container("date_utc").is_string());
    assert_ne!(
        muxed.container("segment_uid"),
        expected.container("segment_uid")
    );
    // The statistics are those of the frames.
    let bytes: u64 = muxed.frames()[&1].iter().map(|frame| frame.1).sum();
    assert_eq!(*muxed.track(0, "tag_number_of_bytes"), bytes.to_string());
    let expected = expected.track(0, "tag_number_of_frames");
    assert_eq!(muxed.track(0, "tag_number_of_frames"), expected);
}

#[test]
fn a_seed_makes_the_same_bytes() {
    let source = common::rich_mkv();
    let bytes = |name: &str, seed: &str| {
        let args = ["--deterministic", seed, text(&source)];
        let muxed = merge(name, &args);
        assert!(muxed.container("date_utc").is_null());
        assert!(muxed.track(0, "tag__statistics_writing_date_utc").is_null());
        std::fs::read(muxed.path).expect("read the output")
    };
    let first = bytes("seed-1.mkv", "1");
    assert_eq!(first, bytes("seed-2.mkv", "1"));
    assert_ne!(first, bytes("seed-3.mkv", "other"));
}

/// The start times and names in an XML chapter file.
fn chapter_list(xml: &str) -> Vec<String> {
    let mut list = Vec::new();
    for tag in ["ChapterTimeStart", "ChapterString", "ChapterLanguage"] {
        for part in xml.split(&format!("<{tag}>")).skip(1) {
            let (value, _) = part.split_once('<').expect("an end tag");
            list.push(format!("{tag} {value}"));
        }
    }
    list
}

#[test]
fn chapters_come_from_files_and_inputs() {
    let source = common::ref_mkv();
    let xml = common::chapters_xml();
    let extract = |muxed: &Muxed| {
        let xml = common::run("mkvextract", &[text(&muxed.path), "chapters", "-"]);
        chapter_list(&xml)
    };
    let muxed = merge("chapters.mkv", &["--chapters", text(&xml), text(&source)]);
    let expected = chapter_list(&std::fs::read_to_string(&xml).expect("read"));
    assert_eq!(extract(&muxed), expected);
    assert_eq!(expected.len(), 4 + 5 + 5);

    let with_chapters = text(&muxed.path);
    let copied = merge("chapters-2.mkv", &["--chapter-sync", "500", with_chapters]);
    let starts: Vec<String> = extract(&copied).into_iter().take(4).collect();
    let expected = ["00.500", "02.000", "02.750", "03.500"]
        .map(|seconds| format!("ChapterTimeStart 00:00:{seconds}000000"));
    assert_eq!(starts, expected);
    let none = merge("chapters-3.mkv", &["--no-chapters", with_chapters]);
    assert_eq!(none.json["chapters"], Value::Array(vec![]));

    let generated = merge(
        "chapters-4.mkv",
        &[
            "--generate-chapters",
            "interval:2s",
            "--chapter-language",
            "ja",
            text(&source),
        ],
    );
    assert_eq!(
        extract(&generated),
        [
            "ChapterTimeStart 00:00:00.000000000",
            "ChapterTimeStart 00:00:02.000000000",
            "ChapterTimeStart 00:00:04.000000000",
            "ChapterString Chapter 01",
            "ChapterString Chapter 02",
            "ChapterString Chapter 03",
            "ChapterLanguage jpn",
            "ChapterLanguage jpn",
            "ChapterLanguage jpn",
        ]
    );
}

#[test]
fn tracks_are_selected_and_ordered() {
    let (av, subs) = (common::ref_mkv(), subs_mkv());
    let (av, subs) = (text(&av), text(&subs));
    let types = |name: &str, args: &[&str]| -> String {
        let muxed = merge(name, args);
        let numbers = muxed.each("number");
        let expected: Vec<u64> = (1..=numbers.len() as u64).collect();
        assert_eq!(numbers, expected);
        let types = muxed.each("type").into_iter();
        let types: Vec<&str> = types.map(|kind| kind.as_str().expect("a type")).collect();
        types.join(" ")
    };
    assert_eq!(types("s1.mkv", &[subs, av]), "video audio subtitles");
    assert_eq!(types("s2.mkv", &["-A", av, subs]), "video subtitles");
    assert_eq!(types("s3.mkv", &["-d", "!0", av]), "audio");
    assert_eq!(types("s4.mkv", &["-S", subs, av]), "video audio");
    assert_eq!(types("s5.mkv", &["-D", "-a", "1", av]), "audio");
    assert_eq!(types("s6.mkv", &["-a", "ja", av]), "video");
    let order = ["--track-order", "1:0,0:1", av, subs];
    assert_eq!(types("s7.mkv", &order), "subtitles audio video");
    // Options are for the next input only.
    assert_eq!(types("s8.mkv", &["-A", av, av]), "video video audio");
}

#[test]
fn names_languages_and_flags() {
    let source = common::ref_mkv();
    #[rustfmt::skip]
    let muxed = merge("flags.mkv", &[
        "--track-name", "0:Main: 1", "--language", "0:zh-yue-HK", "--language", "1:ger",
        "--default-track-flag", "0:0", "--track-enabled-flag", "1:no",
        "--forced-display-flag", "-1", "--hearing-impaired-flag", "1",
        "--visual-impaired-flag", "1:1", "--text-descriptions-flag", "1:yes",
        "--original-flag", "0", "--commentary-flag", "1:0",
        text(&source),
    ]);
    assert_eq!(muxed.track(0, "track_name"), "Main: 1");
    assert_eq!(muxed.track(0, "language_ietf"), "yue-HK");
    assert_eq!(muxed.track(1, "language_ietf"), "de");
    assert_eq!(muxed.track(1, "language"), "ger");
    for (tid, name, expected) in [
        (0, "default_track", false),
        (1, "default_track", true),
        (0, "enabled_track", true),
        (1, "enabled_track", false),
        (0, "forced_track", true),
        (1, "forced_track", true),
        (1, "flag_hearing_impaired", true),
        (1, "flag_visual_impaired", true),
        (1, "flag_text_descriptions", true),
        (0, "flag_original", true),
        (1, "flag_commentary", false),
    ] {
        assert_eq!(*muxed.track(tid, name), expected, "{tid} {name}");
    }
    assert!(muxed.track(0, "flag_commentary").is_null());

    let args = [
        "--disable-language-ietf",
        "--language",
        "0:ja",
        text(&source),
    ];
    let legacy = merge("legacy.mkv", &args);
    assert_eq!(legacy.track(0, "language"), "jpn");
    assert!(legacy.track(0, "language_ietf").is_null());
    let args = [
        "--normalize-language-ietf",
        "extlang",
        "--language",
        "0:yue",
        text(&source),
    ];
    let extlang = merge("extlang.mkv", &args);
    // mkvmerge itself shows the canonical form.
    assert!(extlang.info().contains("+ LanguageBCP47: zh-yue\n"));
}

#[test]
fn video_and_audio_properties() {
    let source = common::ref_mkv();
    #[rustfmt::skip]
    let muxed = merge("video.mkv", &[
        "--aspect-ratio", "0:16/9", "--cropping", "0:2,4,6,8", "--stereo-mode", "0:mono",
        "--color-matrix-coefficients", "0:9", "--color-bits-per-channel", "0:10",
        "--chroma-subsample", "0:1,1", "--cb-subsample", "0:0,1", "--chroma-siting", "0:1,2",
        "--color-range", "0:1", "--color-transfer-characteristics", "0:16",
        "--color-primaries", "0:9", "--max-content-light", "0:1000",
        "--max-frame-light", "0:400",
        "--chromaticity-coordinates", "0:0.708,0.292,0.17,0.797,0.131,0.046",
        "--white-color-coordinates", "0:0.3127,0.329",
        "--max-luminance", "0:1000", "--min-luminance", "0:0.005",
        "--projection-type", "0:1", "--projection-private", "0:0x01 02",
        "--projection-pose-yaw", "0:-90", "--projection-pose-pitch", "0:1.5",
        "--projection-pose-roll", "0:2", "--field-order", "0:1",
        "--audio-emphasis", "1:fm_50", "--default-duration", "0:50p",
        text(&source),
    ]);
    assert_eq!(muxed.track(0, "display_dimensions"), "427x240");
    assert_eq!(muxed.track(0, "cropping"), "2,4,6,8");
    assert_eq!(*muxed.track(0, "stereo_mode"), 0);
    assert_eq!(*muxed.track(0, "color_matrix_coefficients"), 9);
    assert_eq!(*muxed.track(0, "color_bits_per_channel"), 10);
    assert_eq!(muxed.track(0, "chroma_subsample"), "1,1");
    assert_eq!(muxed.track(0, "cb_subsample"), "0,1");
    assert_eq!(muxed.track(0, "chroma_siting"), "1,2");
    assert_eq!(*muxed.track(0, "color_range"), 1);
    assert_eq!(*muxed.track(0, "color_transfer_characteristics"), 16);
    assert_eq!(*muxed.track(0, "color_primaries"), 9);
    assert_eq!(*muxed.track(0, "max_content_light"), 1000);
    assert_eq!(*muxed.track(0, "max_frame_light"), 400);
    let coordinates = muxed.track(0, "chromaticity_coordinates");
    assert_eq!(coordinates, "0.708,0.292,0.17,0.797,0.131,0.046");
    assert_eq!(muxed.track(0, "white_color_coordinates"), "0.3127,0.329");
    assert_eq!(*muxed.track(0, "max_luminance"), 1000.0);
    assert_eq!(*muxed.track(0, "min_luminance"), 0.005);
    assert_eq!(*muxed.track(0, "projection_type"), 1);
    assert_eq!(muxed.track(0, "projection_private"), "0102");
    assert_eq!(*muxed.track(0, "projection_pose_yaw"), -90.0);
    assert_eq!(*muxed.track(0, "projection_pose_pitch"), 1.5);
    assert_eq!(*muxed.track(0, "projection_pose_roll"), 2.0);
    assert_eq!(*muxed.track(0, "default_duration"), 20_000_000);
    let info = muxed.info();
    assert!(info.contains("+ FieldOrder: 1\n"), "{info}");
    assert!(info.contains("+ Emphasis: 4\n"), "{info}");

    let factor = merge(
        "factor.mkv",
        &["--aspect-ratio-factor", "0:2", text(&source)],
    );
    assert_eq!(factor.track(0, "display_dimensions"), "640x240");
    let size = merge(
        "size.mkv",
        &["--display-dimensions", "-1:100x50", text(&source)],
    );
    assert_eq!(size.track(0, "display_dimensions"), "100x50");
}

#[test]
fn timestamps_can_be_changed() {
    let source = common::ref_mkv();
    let source = text(&source);
    let original = frames(Path::new(source));
    let times = |frames: &[(f64, u64, String)]| -> Vec<f64> {
        frames.iter().map(|frame| frame.0).collect()
    };
    let assert_near = |actual: &[f64], expected: &[f64]| {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert!((actual - expected).abs() <= 1.0, "{actual} {expected}");
        }
    };

    let synced = merge("sync.mkv", &["-y", "1:250,3/2", source]);
    let expected: Vec<f64> = times(&original[&2])
        .iter()
        .map(|ms| ms * 1.5 + 250.0)
        .collect();
    assert_near(&times(&synced.frames()[&2]), &expected);
    assert_eq!(synced.frames()[&1], original[&1]);

    // Frames that would come before the start are left out with a warning.
    let path = out("early.mkv");
    let run = bdtools(&["merge", "-q", "-o", text(&path), "-y", "1:-100", source]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert_eq!(run.stderr.matches("Warning: ").count(), 1, "{}", run.stderr);
    let expected: Vec<f64> = times(&original[&2])
        .iter()
        .map(|ms| ms - 100.0)
        .filter(|&ms| ms >= 0.0)
        .collect();
    assert_near(&times(&frames(&path)[&2]), &expected);

    let v1 = common::text_file("v1.txt", "# timestamp format v1\nassume 50\n10,19,25\n");
    let muxed = merge(
        "v1.mkv",
        &["--timestamps", &format!("1:{}", text(&v1)), source],
    );
    let expected: Vec<f64> = (0..original[&2].len())
        .map(|i| {
            let slow = i.clamp(10, 20) - 10;
            (i as f64) * 20.0 + slow as f64 * 20.0
        })
        .collect();
    assert_near(&times(&muxed.frames()[&2]), &expected);

    let count = original[&2].len();
    let lines: String = (0..count).map(|i| format!("{}\n", i * 33)).collect();
    let v2 = common::text_file("v2.txt", &format!("# timestamp format v2\n{lines}"));
    let muxed = merge(
        "v2.mkv",
        &["--timestamps", &format!("1:{}", text(&v2)), source],
    );
    let expected: Vec<f64> = (0..count).map(|i| (i * 33) as f64).collect();
    assert_near(&times(&muxed.frames()[&2]), &expected);
    // The end of the last frame is the end of the file.
    let duration = muxed.container("duration").as_f64().expect("a duration") / 1e6;
    assert!((duration - (count * 33) as f64).abs() < 1.0, "{duration}");
}

/// The number of cues for a track.
fn cues(muxed: &Muxed, tid: u64) -> usize {
    let line = format!("+ CueTrack: {}\n", tid + 1);
    muxed.info().matches(&line).count()
}

#[test]
fn the_index_follows_the_options() {
    let (av, subs) = (common::ref_mkv(), subs_mkv());
    let (av, subs) = (text(&av), text(&subs));
    let default = merge("cues-1.mkv", &[av, subs]);
    // One keyframe per second; audio is not indexed next to video.
    assert_eq!([0, 1, 2].map(|tid| cues(&default, tid)), [4, 0, 2]);
    let changed = merge(
        "cues-2.mkv",
        &["--cues", "0:none", "--cues", "1:all", av, subs],
    );
    let audio = changed.frames()[&2].len();
    assert_eq!([0, 1].map(|tid| cues(&changed, tid)), [0, audio]);
    let audio_only = merge("cues-3.mkv", &["-D", "--cluster-length", "1000ms", av]);
    let clusters = audio_only.info().matches("|+ Cluster").count();
    assert!(clusters >= 4);
    assert_eq!(cues(&audio_only, 0), clusters);
    let none = merge("cues-4.mkv", &["--no-cues", av]);
    assert!(!none.info().contains("|+ Cues"));
}

#[test]
fn blocks_and_clusters_follow_the_options() {
    let source = common::ref_mkv();
    let source = text(&source);
    let all = frames(Path::new(source))
        .values()
        .map(Vec::len)
        .sum::<usize>();
    let clusters = |muxed: &Muxed| muxed.info().matches("|+ Cluster").count();
    let short = merge("cluster-1.mkv", &["--cluster-length", "7", source]);
    assert!(clusters(&short) >= all.div_ceil(7), "{}", clusters(&short));

    let seek = merge("cluster-2.mkv", &["--clusters-in-meta-seek", source]);
    assert_eq!(seek.info().matches("|+ SeekHead").count(), 2);

    let durations = merge("durations.mkv", &["--enable-durations", source]);
    assert_eq!(durations.info().matches("+ BlockDuration").count(), all);

    let laced = merge("laced-auto.mkv", &["--lacing", "1:auto", source]);
    assert!(laced.info().contains("8 frame(s)"));
    let sizes = |frames: &[(f64, u64, String)]| -> Vec<(u64, String)> {
        frames
            .iter()
            .map(|frame| (frame.1, frame.2.clone()))
            .collect()
    };
    let original = frames(Path::new(source));
    assert_eq!(sizes(&laced.frames()[&2]), sizes(&original[&2]));

    let zlib = merge("zlib.mkv", &["--compression", "0:zlib", source]);
    assert_eq!(zlib.track(0, "content_encoding_algorithms"), "0");
    assert!(zlib.track(1, "content_encoding_algorithms").is_null());

    let samples = merge("samples.mkv", &["--timestamp-scale", "-1", source]);
    assert_eq!(*samples.container("timestamp_scale"), 20_833);
    let scaled = merge("scaled.mkv", &["--timestamp-scale", "100000", source]);
    assert_eq!(*scaled.container("timestamp_scale"), 100_000);
    assert_eq!(scaled.frames()[&1], original[&1]);
}

#[test]
fn segment_information_comes_from_options_files_and_inputs() {
    let source = common::ref_mkv();
    let source = text(&source);
    let xml = common::text_file(
        "segment_info.xml",
        "<?xml version=\"1.0\"?>\n<Info>\
         <SegmentUID format=\"hex\">000102030405060708090a0b0c0d0e0f</SegmentUID>\
         <NextSegmentFilename>next.mkv</NextSegmentFilename></Info>\n",
    );
    #[rustfmt::skip]
    let first = merge("info-1.mkv", &[
        "--title", "-A title-", "--segmentinfo", text(&xml), "--date", "2020-02-03T04:05:06Z", source,
    ]);
    assert_eq!(first.container("title"), "-A title-");
    let uid = "000102030405060708090a0b0c0d0e0f";
    assert_eq!(first.container("segment_uid"), uid);
    assert_eq!(first.container("date_utc"), "2020-02-03T04:05:06Z");
    assert!(first.info().contains("+ NextFilename: next.mkv"));

    // The title is taken over, and the UID on request.
    let first = text(&first.path);
    let of_first = format!("={first}");
    let second = merge(
        "info-2.mkv",
        &["--segment-uid", &of_first, "--no-date", first],
    );
    assert_eq!(second.container("title"), "-A title-");
    assert_eq!(second.container("segment_uid"), uid);
    assert!(second.container("date_utc").is_null());
    let third = merge("info-3.mkv", &["--title", "", first]);
    assert!(third.container("title").is_null());
    assert_ne!(third.container("segment_uid"), uid);
}

#[test]
fn tags_come_from_files_and_inputs() {
    let xml = |file: &str, value: &str| {
        let text = format!(
            "<?xml version=\"1.0\"?>\n<Tags><Tag><Simple><Name>MOOD</Name>\
             <String>{value}</String></Simple></Tag></Tags>\n"
        );
        common::text_file(file, &text)
    };
    let (global, track) = (
        xml("merge_global.xml", "calm"),
        xml("merge_track.xml", "loud"),
    );
    let source = common::ref_mkv();
    let for_track = format!("1:{}", text(&track));
    let first = merge(
        "tags-1.mkv",
        &[
            "--global-tags",
            text(&global),
            "-t",
            &for_track,
            text(&source),
        ],
    );
    let moods = |muxed: &Muxed| -> Vec<bool> {
        let xml = common::run("mkvextract", &[text(&muxed.path), "tags", "-"]);
        ["calm", "loud"].map(|mood| xml.contains(mood)).to_vec()
    };
    assert_eq!(moods(&first), [true, true]);
    assert_eq!(first.track(1, "tag_mood"), "loud");
    let first = text(&first.path);
    let options = [
        (&["--no-global-tags"][..], [false, true]),
        (&["-T"], [true, false]),
        (&["--track-tags", "0"], [true, false]),
        (&["--track-tags", "!0"], [true, true]),
        (&["-A"], [true, false]),
    ];
    for (args, expected) in options {
        let muxed = merge("tags-2.mkv", &[args, &[first]].concat());
        assert_eq!(moods(&muxed), expected, "{args:?}");
    }
    let without = merge(
        "tags-3.mkv",
        &["--disable-track-statistics-tags", text(&source)],
    );
    // The old statistics are kept.
    let app = without.track(0, "tag__statistics_writing_app");
    assert!(app.as_str().expect("an app").starts_with("mkvmerge"));
}

#[test]
fn attachments_come_from_files_and_inputs() {
    let source = common::ref_mkv();
    let file = common::subs_srt();
    let font = common::text_file("fake.ttf", "not really a font");
    #[rustfmt::skip]
    let first = merge("files-1.mkv", &[
        "--attachment-name", "renamed.txt", "--attachment-mime-type", "text/x-test",
        "--attachment-description", "about it", "--attach-file", text(&file),
        "--attach-file-once", text(&font), text(&source),
    ]);
    let files = &first.json["attachments"];
    assert_eq!(files[0]["file_name"], "renamed.txt");
    assert_eq!(files[0]["content_type"], "text/x-test");
    assert_eq!(files[0]["description"], "about it");
    assert_eq!(files[0]["size"], file.metadata().expect("metadata").len());
    assert_eq!(files[1]["file_name"], "fake.ttf");
    assert_eq!(files[1]["content_type"], "font/ttf");
    let copy = out("copy.srt");
    let target = format!("1:{}", text(&copy));
    common::run("mkvextract", &[text(&first.path), "attachments", &target]);
    let read = |path: &Path| std::fs::read(path).expect("read a file");
    assert_eq!(read(&copy), read(&file));

    let input = text(&first.path);
    let names = |args: &[&str]| -> Vec<String> {
        let muxed = merge("files-2.mkv", &[args, &[input]].concat());
        let files = muxed.json["attachments"].as_array().expect("a list").iter();
        files
            .map(|file| file["file_name"].as_str().expect("a name").to_owned())
            .collect()
    };
    assert_eq!(names(&[]), ["renamed.txt", "fake.ttf"]);
    assert_eq!(names(&["-m", "2:first"]), ["fake.ttf"]);
    assert_eq!(names(&["-m", "!2"]), ["renamed.txt"]);
    assert!(names(&["-M"]).is_empty());
    let own_first = names(&["--attach-file", text(&source), "-m", "1"]);
    assert_eq!(own_first, ["ref.mkv", "renamed.txt"]);
    let legacy = merge("files-3.mkv", &["--enable-legacy-font-mime-types", input]);
    // mkvmerge itself always shows the new type.
    let info = legacy.info();
    assert!(info.contains("+ FileMediaType: application/x-truetype-font\n"));
}

#[test]
fn webm_files_are_written_and_other_codecs_refused() {
    let source = vp9_opus_webm();
    let source = text(&source);
    let doc_type = |muxed: &Muxed| {
        let info = muxed.info();
        let (_, rest) = info.split_once("+ DocType: ").expect("a DocType");
        rest.lines().next().expect("a line").to_owned()
    };
    let by_name = merge("vp9.webm", &[source]);
    assert_eq!(doc_type(&by_name), "webm");
    assert_eq!(by_name.frames(), frames(Path::new(source)));
    assert_eq!(doc_type(&merge("vp9-w.mkv", &["-w", source])), "webm");
    assert_eq!(doc_type(&merge("vp9.mkv", &[source])), "matroska");

    let path = out("avc.webm");
    let _ = std::fs::remove_file(&path);
    let run = bdtools(&["merge", "-o", text(&path), text(&common::ref_mkv())]);
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("V_MPEG4/ISO/AVC"), "{}", run.stderr);
    assert!(!path.exists());
}

#[test]
fn the_end_of_the_video_can_end_the_output() {
    let long = common::media(
        "long.mka",
        "ffmpeg",
        &[
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=9",
            "-c:a",
            "ac3",
            OUT,
        ],
    );
    let source = common::ref_mkv();
    let inputs = ["-A", text(&source), text(&long)];
    let end = |muxed: &Muxed| muxed.container("duration").as_u64().expect("a duration") / 1_000_000;
    assert!(end(&merge("long-1.mkv", &inputs)) >= 9000);
    let stopped = merge(
        "long-2.mkv",
        &[&["--stop-after-video-ends"], &inputs[..]].concat(),
    );
    let end = end(&stopped);
    assert!((3900..4200).contains(&end), "{end}");
}

#[test]
fn messages_go_where_the_options_say() {
    let source = common::ref_mkv();
    let source = text(&source);
    let path = out("messages.mkv");
    let base = ["merge", "-o", text(&path)];
    let run = bdtools(&[&base[..], &[source]].concat());
    assert_eq!(run.code, Some(0));
    assert!(run.stdout.contains("Progress: 100%"), "{}", run.stdout);
    let run = bdtools(&[&base[..], &["-q", "-v", source]].concat());
    assert_eq!((&*run.stdout, &*run.stderr), ("", ""));
    let run = bdtools(&[&base[..], &["-v", source]].concat());
    assert!(run.stdout.contains("becomes track 2"), "{}", run.stdout);

    let log = out("messages.txt");
    let warning = ["-r", text(&log), "--track-name", "9:x", source];
    let run = bdtools(&[&base[..], &warning].concat());
    assert_eq!(run.code, Some(1));
    assert_eq!((&*run.stdout, &*run.stderr), ("", ""));
    let log = std::fs::read_to_string(&log).expect("read the messages");
    assert!(
        log.contains("Warning: ") && log.contains("Progress: 100%"),
        "{log}"
    );

    let run = bdtools(&[&base[..], &["--abort-on-warnings"], &warning[2..]].concat());
    assert_eq!(run.code, Some(1));
    assert!(!run.stdout.contains("100%"), "{}", run.stdout);
}

#[test]
fn wrong_usage_exits_with_2() {
    let source = common::ref_mkv();
    let source = text(&source);
    let path = out("usage.mkv");
    let _ = std::fs::remove_file(&path);
    for args in [
        &[source, "--track-name", "0:x"][..],
        &[source, "-A"],
        &["-A", "-a", "1", source],
        &["--language", "0:nonsense", source],
        &["--split", "nonsense", source],
        &["+", source],
        &[],
        // Not possible yet.
        &["--split", "2s", source],
        &["--link", source],
        &[source, "+", source],
        &["[", source, source, "]"],
        // Not a file.
        &["no-such-file.mkv"],
    ] {
        let run = bdtools(&[&["merge", "-o", text(&path)], args].concat());
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.stderr);
        assert!(!run.stderr.is_empty(), "{args:?}");
        assert!(!path.exists(), "{args:?}");
    }
    // Pieces of one file are read as one.
    let data = std::fs::read(source).expect("read the sample");
    let (first, second) = data.split_at(data.len() / 3);
    let parts = [("piece-1", first), ("piece-2", second)].map(|(name, part)| {
        let path = out(name);
        std::fs::write(&path, part).expect("write a part");
        path
    });
    let muxed = merge("pieces.mkv", &["(", text(&parts[0]), text(&parts[1]), ")"]);
    assert_eq!(muxed.frames(), frames(Path::new(source)));
}
