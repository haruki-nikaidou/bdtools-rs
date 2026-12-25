//! Appending with `bdtools merge` as a program. Other tools say what is in the output.

mod muxing;

use std::path::PathBuf;

use muxing::common::{self, OUT};
use muxing::{Muxed, bdtools, frames, merge, out, text};

/// Encodes the picture of the sample again, without audio.
fn encoded(name: &str, options: &[&str]) -> PathBuf {
    common::avc_aac_mp4();
    let head = ["-nostdin", "-v", "error", "-y", "-i", "avc_aac.mp4", "-an"];
    common::media(name, "ffmpeg", &[&head[..], options, &[OUT]].concat())
}

/// `Name start` of the chapters.
fn chapters(file: &Muxed) -> Vec<String> {
    let simple = common::run("mkvextract", &[text(&file.path), "chapters", "-s", "-"]);
    let lines: Vec<&str> = simple.lines().collect();
    let value = |line: &str| line.split_once('=').expect("a value").1.to_owned();
    lines
        .chunks(2)
        .map(|pair| format!("{} {}", value(pair[1]), value(pair[0])))
        .collect()
}

fn duration(file: &Muxed) -> f64 {
    let duration = file.container("duration").as_u64().expect("a duration");
    duration as f64 / 1e6
}

/// Asserts that a track has the frames of the sources one after the other, and that the frames of
/// source `n` moved by `offsets[n]` milliseconds.
fn assert_appended(muxed: &Muxed, track: u64, sources: &[(&PathBuf, u64)], offsets: &[f64]) {
    let all = &muxed.frames()[&track];
    let mut rest = &all[..];
    for ((source, source_track), offset) in sources.iter().zip(offsets) {
        let expected = &frames(source)[source_track];
        let (part, others) = rest.split_at(expected.len());
        rest = others;
        for (frame, expected) in part.iter().zip(expected) {
            assert_eq!((frame.1, &frame.2), (expected.1, &expected.2));
            let moved = frame.0 - expected.0;
            assert!((moved - offset).abs() < 1.5, "{moved} instead of {offset}");
        }
    }
    assert!(rest.is_empty(), "{} more frames", rest.len());
}

#[test]
fn a_file_is_appended_to_itself() {
    let source = common::ref_mkv();
    let single = merge("append-single.mkv", &[text(&source)]);
    let length = duration(&single);
    let plus = format!("+{}", text(&source));
    let twice = merge("append-twice.mkv", &[text(&source), &plus]);
    assert!((duration(&twice) - 2.0 * length).abs() < 1.5);
    assert_eq!(twice.json["tracks"].as_array().unwrap().len(), 2);
    for track in [1, 2] {
        let sources = [(&source, track), (&source, track)];
        assert_appended(&twice, track, &sources, &[0.0, length]);
    }
    assert_eq!(*twice.track(0, "tag_number_of_frames"), "192");

    // All ways to say it are the same.
    let bytes = |name: &str, inputs: &[&str]| {
        let args = [&["--deterministic", "1"], inputs].concat();
        std::fs::read(merge(name, &args).path).expect("read the output")
    };
    let source = text(&source);
    let expected = bytes("append-1.mkv", &[source, &plus, &plus]);
    assert_eq!(
        expected,
        bytes("append-2.mkv", &[source, "+", source, &plus])
    );
    let brackets = ["[", source, source, source, "]"];
    assert_eq!(expected, bytes("append-3.mkv", &brackets));
}

#[test]
fn the_mode_decides_where_tracks_go_on() {
    let source = common::ref_mkv();
    let plus = format!("+{}", text(&source));
    for mode in ["file", "track"] {
        let args = ["--append-mode", mode, text(&source), &plus];
        let muxed = merge(&format!("append-mode-{mode}.mkv"), &args);
        let reference = out(&format!("append-mode-{mode}-reference.mkv"));
        let source = text(&source);
        let args = [
            "-q",
            "-o",
            text(&reference),
            "--disable-lacing",
            "--append-mode",
            mode,
        ];
        common::run("mkvmerge", &[&args[..], &[source, "+", source]].concat());
        let (ours, theirs) = (muxed.frames(), frames(&reference));
        for track in [1, 2] {
            assert_eq!(ours[&track].len(), theirs[&track].len());
            for (ours, theirs) in ours[&track].iter().zip(&theirs[&track]) {
                assert!(
                    (ours.0 - theirs.0).abs() < 2.0,
                    "{mode}: {ours:?} {theirs:?}"
                );
            }
        }
    }
}

#[test]
fn tracks_can_be_mapped() {
    let source = common::ref_mkv();
    // Audio first, so that the track IDs are the other way round.
    let swapped = out("append-swapped.mkv");
    let args = [
        "-q",
        "-o",
        text(&swapped),
        "--disable-lacing",
        "--track-order",
        "0:1,0:0",
    ];
    common::run("mkvmerge", &[&args[..], &[text(&source)]].concat());

    let run = bdtools(&[
        "merge",
        "-q",
        "-o",
        text(&out("append-wrong.mkv")),
        text(&source),
        "+",
        text(&swapped),
    ]);
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("the codecs differ"), "{}", run.stderr);

    let mapping = ["--append-to", "1:0:0:1,1:1:0:0"];
    let inputs = [text(&source), "+", text(&swapped)];
    let muxed = merge("append-mapped.mkv", &[&mapping[..], &inputs].concat());
    let length = duration(&merge("append-mapped-single.mkv", &[text(&source)]));
    assert_appended(&muxed, 1, &[(&source, 1), (&swapped, 2)], &[0.0, length]);
    assert_appended(&muxed, 2, &[(&source, 2), (&swapped, 1)], &[0.0, length]);
}

#[test]
fn video_with_other_settings_is_appended() {
    let one = ["-c:v", "libx264", "-profile:v", "baseline", "-g", "24"];
    let other = [
        "-c:v",
        "libx264",
        "-profile:v",
        "high",
        "-crf",
        "30",
        "-g",
        "30",
    ];
    let hevc = [
        "-c:v",
        "libx265",
        "-x265-params",
        "log-level=error:keyint=24",
    ];
    let hevc_other = [
        "-c:v",
        "libx265",
        "-x265-params",
        "log-level=error:keyint=30:ref=1:ctu=32",
    ];
    for (codec, first, second) in [
        (
            "avc",
            encoded("append-avc-1.mkv", &one),
            encoded("append-avc-2.mkv", &other),
        ),
        (
            "hevc",
            encoded("append-hevc-1.mkv", &hevc),
            encoded("append-hevc-2.mkv", &hevc_other),
        ),
    ] {
        // The first settings are needed again for the third part.
        let args = [text(&first), "+", text(&second), "+", text(&first)];
        let muxed = merge(&format!("append-{codec}.mkv"), &args);
        assert_eq!(muxed.frames()[&1].len(), 3 * 96, "{codec}");
        let pictures = |path: &PathBuf| -> Vec<String> {
            let args = [
                "-v",
                "error",
                "-nostdin",
                "-i",
                text(path),
                "-f",
                "framemd5",
                "-",
            ];
            let list = common::run("ffmpeg", &args);
            let lines = list.lines().filter(|line| !line.starts_with('#'));
            let sum = |line: &str| line.rsplit(' ').next().expect("a sum").to_owned();
            lines.map(sum).collect()
        };
        let expected = [&first, &second, &first].map(pictures).concat();
        assert_eq!(pictures(&muxed.path), expected, "{codec}");

        // Every file of a split output can be decoded on its own.
        let path = out(&format!("append-{codec}-split.mkv"));
        let head = ["merge", "-q", "-o", text(&path), "--split", "timestamps:5s"];
        let run = bdtools(&[&head[..], &args].concat());
        assert_eq!((run.code, &*run.stderr), (Some(0), ""));
        let second = out(&format!("append-{codec}-split-002.mkv"));
        let rest = pictures(&second);
        assert_eq!(rest, expected[expected.len() - rest.len()..], "{codec}");
    }
}

#[test]
fn different_tracks_are_refused() {
    let source = common::ref_mkv();
    let small = encoded("append-small.mkv", &["-vf", "scale=160:120"]);
    let hevc = encoded(
        "append-other.mkv",
        &["-c:v", "libx265", "-x265-params", "log-level=error"],
    );
    common::avc_aac_mp4();
    let head = [
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-i",
        "avc_aac.mp4",
        "-c:v",
        "copy",
    ];
    let mono = common::media(
        "append-mono.mkv",
        "ffmpeg",
        &[&head[..], &["-c:a", "aac", "-ac", "2", OUT]].concat(),
    );
    for (other, reason) in [
        (&small, "sizes of the pictures"),
        (&hevc, "codecs differ"),
        (&mono, "channels differ"),
    ] {
        let path = out("append-refused.mkv");
        let args = [
            "merge",
            "-q",
            "-o",
            text(&path),
            text(&source),
            "+",
            text(other),
        ];
        let run = bdtools(&args);
        assert_eq!(run.code, Some(2), "{reason}");
        assert!(run.stderr.contains(reason), "{}", run.stderr);
        assert!(!path.exists());
    }
}

#[test]
fn chapters_move_with_their_input() {
    let source = common::rich_mkv();
    let muxed = merge("append-rich.mkv", &[text(&source), "+", text(&source)]);
    let length = duration(&merge("append-rich-single.mkv", &[text(&source)]));
    let list = chapters(&muxed);
    let start = |index: usize| {
        let (_, time) = list[index].rsplit_once(' ').expect("a time");
        bdtools::time::parse_timestamp(time).expect("a time") as f64 / 1e6
    };
    assert_eq!(list.len(), 6, "{list:?}");
    for index in 0..3 {
        assert!((start(index + 3) - start(index) - length).abs() < 1.5);
    }
    assert!(list[3].starts_with("Opening"));

    // They are places to split, too.
    let path = out("append-chapters.mkv");
    let args = ["merge", "-q", "-o", text(&path), "--split", "chapters:4"];
    let run = bdtools(&[&args[..], &[text(&source), "+", text(&source)]].concat());
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    for number in 1..=2 {
        let part = out(&format!("append-chapters-{number:03}.mkv"));
        assert_eq!(frames(&part)[&1].len(), 96);
    }
}

#[test]
fn chapters_are_generated_where_files_are_appended() {
    let source = common::ref_mkv();
    let inputs = [text(&source), "+", text(&source)];
    let length = duration(&merge("append-plain.mkv", &[text(&source)]));
    let template = ["--generate-chapters-name-template", "<NUM> <FILE_NAME>"];
    let generate = ["--generate-chapters", "when-appending"];
    let muxed = merge(
        "append-generated.mkv",
        &[&generate[..], &template, &inputs].concat(),
    );
    let list = chapters(&muxed);
    assert_eq!(list.len(), 2, "{list:?}");
    assert_eq!(list[0], "1 ref 00:00:00.000");
    let start = list[1].strip_prefix("2 ref ").expect("the second file");
    let start = bdtools::time::parse_timestamp(start).expect("a time") as f64 / 1e6;
    assert!((start - length).abs() < 1.5);

    let generate = ["--generate-chapters", "interval:3s"];
    let muxed = merge("append-interval.mkv", &[&generate[..], &inputs].concat());
    assert_eq!(
        chapters(&muxed),
        [
            "Chapter 01 00:00:00.000",
            "Chapter 02 00:00:03.000",
            "Chapter 03 00:00:06.000"
        ]
    );
}

#[test]
fn one_timestamp_file_is_for_all_parts() {
    let source = encoded("append-no-b.mkv", &["-c:v", "libx264", "-bf", "0"]);
    let lines: String = (0..192).map(|frame| format!("{}\n", frame * 50)).collect();
    let times = common::text_file(
        "append-times.txt",
        &format!("# timestamp format v2\n{lines}"),
    );
    let option = format!("0:{}", text(&times));
    let args = ["--timestamps", &option, text(&source), "+", text(&source)];
    let muxed = merge("append-times.mkv", &args);
    let times = muxed.frames()[&1]
        .iter()
        .map(|frame| frame.0)
        .collect::<Vec<_>>();
    let expected: Vec<f64> = (0..192).map(|frame| f64::from(frame * 50)).collect();
    assert_eq!(times, expected);
}
