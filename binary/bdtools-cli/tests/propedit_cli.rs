//! `bdtools propedit` as a program, next to mkvpropedit doing the same.

#[path = "../../../library/bdtools/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use bdtools::time::parse_timestamp;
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

/// A copy of a sample that is removed at the end of the test.
struct Copy(PathBuf);

impl Copy {
    fn new(sample: &Path, name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::copy(sample, &path).expect("copy a sample");
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("UTF-8")
    }

    /// Runs `bdtools propedit` with the file and expects exit code 0.
    fn edit(&self, args: &[&str]) -> Run {
        let run = bdtools(&[&["propedit", self.path()], args].concat());
        assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
        assert_eq!(run.stderr, "", "{args:?}");
        run
    }

    /// What mkvmerge knows about the file, without its name.
    fn identify(&self) -> Value {
        let mut json: Value =
            serde_json::from_str(&common::run("mkvmerge", &["-J", self.path()])).expect("JSON");
        json.as_object_mut().expect("an object").remove("file_name");
        json
    }

    fn len(&self) -> u64 {
        std::fs::metadata(&self.0).expect("metadata").len()
    }

    /// Other programs must read the file without complaint.
    fn assert_sound(&self) {
        let remuxed = self.0.with_extension("remuxed");
        let out = remuxed.to_str().expect("UTF-8");
        common::run("mkvmerge", &["-q", "-o", out, self.path()]);
        std::fs::remove_file(remuxed).expect("remove the output");
        let decoder = Command::new(common::tool("ffmpeg"))
            .args(["-nostdin", "-v", "error", "-i", self.path()])
            .args(["-map", "0:v", "-map", "0:a", "-f", "null", "-"])
            .output()
            .expect("run ffmpeg");
        assert!(decoder.status.success());
        assert_eq!(String::from_utf8_lossy(&decoder.stderr), "");
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn track_property(json: &Value, track: usize, name: &str) -> Value {
    json["tracks"][track]["properties"][name].clone()
}

#[test]
fn headers_are_edited_in_place() {
    let file = Copy::new(&common::ref_mkv(), "propedit-cli-headers.mkv");
    let len = file.len();
    let run = file.edit(&[
        "--edit",
        "info",
        "--set",
        "title=X",
        "--edit",
        "track:a1",
        "--set",
        "language=ja",
        "--set",
        "flag-default=0",
    ]);
    assert_eq!(
        run.stdout,
        "Analyzing the file.\nWriting the changes.\nDone.\n"
    );
    let json = file.identify();
    assert_eq!(json["container"]["properties"]["title"], "X");
    assert_eq!(track_property(&json, 1, "language"), "jpn");
    assert_eq!(track_property(&json, 1, "language_ietf"), "ja");
    assert_eq!(track_property(&json, 1, "default_track"), false);
    assert_eq!(track_property(&json, 0, "language"), "und");
    // The space that mkvmerge reserves was enough.
    assert_eq!(file.len(), len);
    file.assert_sound();

    // This does not fit in front of the frames any more.
    let title = "t".repeat(6000);
    file.edit(&["--set", &format!("title={title}")]);
    assert!(file.len() > len);
    assert_eq!(
        file.identify()["container"]["properties"]["title"],
        title.as_str()
    );
    file.assert_sound();

    common::run("mkvpropedit", &[file.path(), "--set", "title=Y"]);
    assert_eq!(file.identify()["container"]["properties"]["title"], "Y");
    let run = file.edit(&["--set", "title=Y"]);
    assert_eq!(run.stdout, "Analyzing the file.\nNothing to change.\n");
}

#[test]
fn a_change_belongs_to_the_edit_in_front_of_it() {
    let file = Copy::new(&common::ref_mkv(), "propedit-cli-order.mkv");
    file.edit(&[
        "--edit", "track:1", "--set", "name=one", "--edit", "track:2", "--set", "name=two",
    ]);
    let names = |json: &Value| [0, 1].map(|track| track_property(json, track, "track_name"));
    assert_eq!(names(&file.identify()), ["one", "two"]);
    file.edit(&[
        "--edit", "track:2", "--set", "name=one", "--edit", "track:1", "--set", "name=two",
    ]);
    assert_eq!(names(&file.identify()), ["two", "one"]);
    // The last one counts, and in this order the second change is possible.
    file.edit(&[
        "-e",
        "track:1",
        "-d",
        "name",
        "-a",
        "name=new",
        "-s",
        "name=last",
    ]);
    assert_eq!(names(&file.identify()), ["last", "one"]);
    let args = [
        "propedit",
        file.path(),
        "-e",
        "track:1",
        "-a",
        "name=new",
        "-d",
        "name",
    ];
    let run = bdtools(&args);
    assert_eq!(run.code, Some(2));
    assert!(
        run.stderr.starts_with("Error: 'name' exists already"),
        "{}",
        run.stderr
    );
}

/// Does the same with both programs and compares what mkvmerge says about the results.
fn assert_same_as_mkvpropedit(name: &str, args: &[&str]) {
    let sample = common::rich_mkv();
    let ours = Copy::new(&sample, &format!("propedit-cli-{name}-ours.mkv"));
    let theirs = Copy::new(&sample, &format!("propedit-cli-{name}-theirs.mkv"));
    let before = ours.identify();
    ours.edit(args);
    common::run("mkvpropedit", &[&[theirs.path()], args].concat());
    let after = ours.identify();
    assert_ne!(after, before, "{args:?}");
    assert_eq!(after, theirs.identify(), "{args:?}");
    ours.assert_sound();
}

#[test]
fn mkvpropedit_does_the_same() {
    let json = Copy::new(&common::rich_mkv(), "propedit-cli-sample.mkv").identify();
    let track_uid = format!("track:={}", track_property(&json, 0, "uid"));
    let file_uid = format!("={}", json["attachments"][0]["properties"]["uid"]);
    let new_file = common::chapters_xml();
    let new_file = new_file.to_str().expect("UTF-8");
    let tags = common::text_file(
        "global-tag.xml",
        "<?xml version=\"1.0\"?>\n<Tags><Tag><Targets><TargetTypeValue>30</TargetTypeValue></Targets>\
         <Simple><Name>TITLE</Name><String>x</String></Simple></Tag></Tags>\n",
    );
    let tags = tags.to_str().expect("UTF-8");

    #[rustfmt::skip]
    let cases: [(&str, &[&str]); 10] = [
        ("info", &["--set", "title=\u{7A7A}", "--set", "muxing-application=m",
            "--set", "segment-uid=0x00112233445566778899aabbccddeeff", "--delete", "date"]),
        ("selectors", &["-e", &track_uid, "-s", "name=uid", "-e", "track:@2", "-s", "name=number"]),
        ("positions", &["-e", "track:v1", "-s", "flag-forced=1", "-e", "track:2",
            "-s", "language=zh-TW"]),
        ("flags", &["-e", "track:a1", "-s", "flag-hearing-impaired=1", "-s", "flag-original=yes",
            "-s", "flag-commentary=true", "-s", "flag-enabled=0"]),
        ("video", &["-e", "track:v1", "-s", "display-width=640", "-s", "color-range=1",
            "-s", "max-luminance=1000", "-s", "projection-pose-yaw=-90", "-s", "stereo-mode=1"]),
        ("tags", &["--tags", &format!("global:{tags}"), "--tags", &format!("track:a1:{tags}"),
            "--tags", "track:v1:"]),
        ("no-tags", &["--tags", "all:", "--chapters", ""]),
        ("attachments", &["--attachment-name", "a", "--attachment-mime-type", "x/y",
            "--attachment-uid", "5", "--add-attachment", new_file, "--attachment-description", "d",
            "--update-attachment", &file_uid]),
        ("replace", &["--attachment-name", "new", "--replace-attachment",
            &format!("name:subs.srt:{new_file}")]),
        ("delete", &["--delete-attachment", "1", "--delete-track-statistics-tags"]),
    ];
    for (name, args) in cases {
        assert_same_as_mkvpropedit(name, args);
    }
}

#[test]
fn chapters_are_replaced_and_removed() {
    let file = Copy::new(&common::ref_mkv(), "propedit-cli-chapters.mkv");
    let chapters = common::chapters_xml();
    file.edit(&["--chapters", chapters.to_str().expect("UTF-8")]);
    assert_eq!(file.identify()["chapters"][0]["num_entries"], 3);
    file.assert_sound();
    let simple = common::run("mkvextract", &[file.path(), "chapters", "-s", "-"]);
    assert!(simple.contains("CHAPTER02=00:00:01.500"), "{simple}");
    assert!(simple.contains("CHAPTER02NAME=Rock & Roll"), "{simple}");
    file.edit(&["--chapters", ""]);
    assert_eq!(file.identify()["chapters"], serde_json::json!([]));
}

/// The statistics tags of one track.
#[derive(Debug, PartialEq, Eq)]
struct Statistics {
    bps: u64,
    duration_ns: i64,
    frames: u64,
    bytes: u64,
}

/// The statistics of every track, in the order of the tracks.
fn statistics(file: &Copy) -> Vec<Statistics> {
    let json = file.identify();
    let tracks = json["tracks"].as_array().expect("tracks");
    let mut found = Vec::new();
    for track in tracks {
        let value = |name: &str| track["properties"][name].as_str();
        let number = |name| value(name).expect(name).parse().expect(name);
        let Some(duration) = value("tag_duration") else {
            continue;
        };
        found.push(Statistics {
            bps: number("tag_bps"),
            duration_ns: parse_timestamp(duration).expect("a duration"),
            frames: number("tag_number_of_frames"),
            bytes: number("tag_number_of_bytes"),
        });
    }
    found
}

/// The first timestamp and the largest `timestamp + duration` of the frames of a track, in
/// nanoseconds, from the frame list of `bdtools info -s`.
fn frame_range(file: &Copy, track_number: usize) -> (i64, i64) {
    let list = bdtools(&["info", "-s", file.path()]).stdout;
    let marker = format!(" track {track_number}, timestamp ");
    let mut range = (i64::MAX, 0);
    for line in list.lines() {
        let Some((_, rest)) = line.split_once(&marker) else {
            continue;
        };
        let (timestamp, rest) = rest.split_once(", duration ").expect("a duration");
        let (duration, _) = rest.split_once(", ").expect("a size");
        let timestamp = parse_timestamp(timestamp).expect("a timestamp");
        let duration = parse_timestamp(duration).expect("a duration");
        range = (range.0.min(timestamp), range.1.max(timestamp + duration));
    }
    range
}

#[test]
fn statistics_describe_the_frames() {
    // Laced and compressed: the sizes are those of the frames before compression.
    common::avc_aac_mp4();
    let zlib = [
        "-q",
        "-o",
        common::OUT,
        "--compression",
        "0:zlib",
        "--compression",
        "1:zlib",
        "avc_aac.mp4",
    ];
    let zlib = common::media("zlib.mkv", "mkvmerge", &zlib);
    for (name, sample) in [("plain", common::ref_mkv()), ("zlib", zlib)] {
        let file = Copy::new(&sample, &format!("propedit-cli-statistics-{name}-ours.mkv"));
        let theirs = Copy::new(
            &sample,
            &format!("propedit-cli-statistics-{name}-theirs.mkv"),
        );
        let run = file.edit(&["--add-track-statistics-tags"]);
        assert!(run.stdout.contains("Progress: 100%\n"), "{}", run.stdout);
        common::run(
            "mkvpropedit",
            &[theirs.path(), "--add-track-statistics-tags"],
        );
        let (ours, theirs) = (statistics(&file), statistics(&theirs));
        assert_eq!((ours.len(), theirs.len()), (2, 2));
        for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            let (start, end) = frame_range(&file, i + 1);
            assert_eq!(ours.duration_ns, end, "{name}");
            let bits = u128::from(ours.bytes) * 8 * 1_000_000_000;
            let duration = end as u128;
            assert_eq!(u128::from(ours.bps), (bits + duration / 2) / duration);

            assert_eq!((ours.frames, ours.bytes), (theirs.frames, theirs.bytes));
            // mkvpropedit differs in two ways: its DURATION begins at the first timestamp of the
            // track instead of 0, and its BPS uses that duration in whole milliseconds.
            assert_eq!(ours.duration_ns - theirs.duration_ns, start, "{name}");
            let bits = ours.bytes as f64 * 8.0;
            let longest = ours.duration_ns as f64 / 1e9;
            let shortest = (ours.duration_ns - start) as f64 / 1e9 - 0.001;
            let possible = bits / longest - 1.0..=bits / shortest + 1.0;
            assert!(
                possible.contains(&(theirs.bps as f64)),
                "{ours:?} {theirs:?}"
            );
        }
        file.edit(&["--delete-track-statistics-tags"]);
        assert_eq!(statistics(&file), []);
        file.assert_sound();
    }
}

#[test]
fn a_warning_is_exit_code_1() {
    let file = Copy::new(&common::ref_mkv(), "propedit-cli-warning.mkv");
    let run = bdtools(&[
        "propedit",
        file.path(),
        "-e",
        "track:2",
        "-s",
        "track-number=9",
    ]);
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.starts_with("Warning: "), "{}", run.stderr);
    assert!(run.stdout.ends_with("Done.\n"));
}

#[test]
fn the_properties_are_listed_without_a_file() {
    let run = bdtools(&["propedit", "-l"]);
    assert_eq!(run.code, Some(0));
    assert!(
        run.stdout.contains("\ntitle | string | Title\n"),
        "{}",
        run.stdout
    );
}

#[test]
fn errors_are_exit_code_2_and_change_nothing() {
    let file = Copy::new(&common::ref_mkv(), "propedit-cli-errors.mkv");
    let before = std::fs::read(&file.0).expect("read");
    for args in [
        &[][..],
        &["--set", "title"],
        &["--edit", "track:0", "--set", "name=x"],
        &["--edit", "track:3", "--set", "name=x"],
        &["--edit", "track:a1", "--set", "pixel-width=3"],
        &["--edit", "track:v1", "--delete", "codec-id"],
        &["--set", "title=x", "--attachment-name", "unused"],
        &["--set", "title=x", "--delete-attachment", "1"],
        &["--set", "title=x", "--parse-mode", "slow"],
        &["--set", "title=x", "--attachment-uid", "x"],
    ] {
        let run = bdtools(&[&["propedit", file.path()], args].concat());
        assert_eq!(run.code, Some(2), "{args:?}");
        let stderr = run.stderr.to_ascii_lowercase();
        assert!(stderr.starts_with("error: "), "{args:?}: {stderr}");
    }
    assert!(std::fs::read(&file.0).expect("read") == before);
    let run = bdtools(&["propedit", "no-such-file.mkv", "--set", "title=x"]);
    assert_eq!(run.code, Some(2));
    assert!(
        run.stderr.starts_with("Error: no-such-file.mkv: "),
        "{}",
        run.stderr
    );
    assert_eq!(bdtools(&["propedit"]).code, Some(2));
}
