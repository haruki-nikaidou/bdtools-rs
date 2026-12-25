//! `bdtools identify` and `bdtools list` as programs.

#[path = "../../../library/bdtools/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Command;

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

fn json(run: &Run) -> Value {
    serde_json::from_str(&run.stdout).expect("JSON")
}

/// The cells of a table row.
fn cells(line: &str) -> Vec<&str> {
    line.split('|').map(str::trim).collect()
}

/// The rows of a listing without its header.
fn table(topic: &str) -> Vec<Vec<String>> {
    let run = bdtools(&["list", topic]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""), "{topic}");
    let rows = run.stdout.lines().skip(1).map(cells);
    rows.map(|row| row.into_iter().map(str::to_owned).collect())
        .collect()
}

#[test]
fn text_is_the_default() {
    let file = common::rich_mkv();
    let file = file.to_str().expect("UTF-8");
    let run = bdtools(&["identify", file]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    assert_eq!(
        run.stdout,
        format!(
            "File '{file}': container: Matroska\n\
             Track ID 0: video (AVC/H.264/MPEG-4p10)\n\
             Track ID 1: audio (AAC)\n\
             Attachment ID 1: type 'application/x-subrip', size 95 bytes, file name 'subs.srt'\n\
             Chapters: 3 entries\n\
             Global tags: 2 entries\n"
        )
    );
    assert_eq!(
        bdtools(&["identify", "-F", "text", file]).stdout,
        run.stdout
    );
}

#[test]
fn json_has_a_short_flag() {
    let file = common::ref_mkv();
    let file = file.to_str().expect("UTF-8");
    let run = bdtools(&["identify", "-J", file]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let json = json(&run);
    assert_eq!(json["file_name"], file);
    assert_eq!(json["container"]["recognized"], true);
    assert_eq!(json["tracks"][1]["type"], "audio");
    assert!(run.stdout.ends_with("\n}\n"));
    let long = bdtools(&["identify", "--identification-format", "json", file]);
    assert_eq!(long.stdout, run.stdout);
}

#[test]
fn an_unknown_type_has_its_own_exit_code_in_text_mode() {
    let file = common::text_file("identify_unknown.txt", "Just text.\n");
    let file = file.to_str().expect("UTF-8");
    let run = bdtools(&["identify", file]);
    assert_eq!((run.code, &*run.stderr), (Some(3), ""));
    assert_eq!(run.stdout, format!("File '{file}' has unknown type.\n"));

    let run = bdtools(&["identify", "-J", file]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let container = &json(&run)["container"];
    assert_eq!(container["recognized"], false);
    assert_eq!(container["supported"], false);
}

#[test]
fn unreadable_files_are_errors() {
    let damaged = Path::new(env!("CARGO_TARGET_TMPDIR")).join("identify-cli-damaged.mkv");
    std::fs::write(&damaged, b"\x1A\x45\xDF\xA3garbage").expect("write a file");
    for file in ["no-such-file.mkv", damaged.to_str().expect("UTF-8")] {
        let text = bdtools(&["identify", file]);
        assert_eq!((text.code, &*text.stdout), (Some(2), ""));
        assert!(text.stderr.starts_with("Error: "), "{}", text.stderr);

        let run = bdtools(&["identify", "-J", file]);
        assert_eq!((run.code, &run.stderr), (Some(2), &text.stderr));
        let message = json(&run)["errors"][0].as_str().expect("text").to_owned();
        assert_eq!(text.stderr, format!("Error: {message}\n"));
    }
}

#[test]
fn a_warning_stays_off_stdout_and_leaves_the_exit_code() {
    let data = std::fs::read(common::ref_mkv()).expect("read a sample");
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("identify-cli-cut.mkv");
    std::fs::write(&file, &data[..data.len() / 2]).expect("write a file");
    let run = bdtools(&["identify", "-J", file.to_str().expect("UTF-8")]);
    assert_eq!(run.code, Some(0));
    assert!(run.stderr.starts_with("Warning: "), "{}", run.stderr);
    assert_eq!(json(&run)["warnings"].as_array().map(Vec::len), Some(1));
}

#[test]
fn languages_are_the_iso_639_2_table() {
    let rows = table("languages");
    let vendored = include_str!("../../../library/bdtools/spec/ISO-639-2_utf-8.txt");
    assert_eq!(rows.len(), vendored.lines().count());
    for row in [
        ["Japanese", "jpn", "ja"],
        ["German", "ger", "de"],
        ["Undetermined", "und", ""],
        ["Reserved for local use", "qaa-qtz", ""],
    ] {
        assert!(rows.iter().any(|other| other == &row), "{row:?}");
    }
}

#[test]
fn stereo_modes_are_the_values_0_to_14() {
    let rows = table("stereo-modes");
    let values: Vec<&str> = rows.iter().map(|row| &*row[0]).collect();
    let expected: Vec<String> = (0..=14).map(|value: u32| value.to_string()).collect();
    assert_eq!(values, expected);
    assert_eq!(rows[0], ["0", "mono", "mono"]);
    assert_eq!(rows[14][1], "both_eyes_laced_right_first");
}

#[test]
fn audio_emphasis_has_the_values_of_the_specification() {
    let rows = table("audio-emphasis");
    let values: Vec<&str> = rows.iter().map(|row| &*row[0]).collect();
    assert_eq!(
        values,
        [
            "0", "1", "3", "4", "5", "10", "11", "12", "13", "14", "15", "16"
        ]
    );
    assert_eq!(rows[1], ["1", "cd_audio", "CD audio"]);
    assert_eq!(rows[11], ["16", "phono_nartb", "Phono NARTB"]);
}

#[test]
fn types_include_the_demuxers_of_ffmpeg() {
    let run = bdtools(&["list", "types"]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let types: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(types[..2], ["Matroska", "Blu-ray playlist or disc"]);
    for name in ["mpegts", "avi", "srt"] {
        assert!(types.contains(&name), "{name}");
    }
}

#[test]
fn wrong_arguments_are_usage_errors() {
    for args in [
        ["list", "colors"].as_slice(),
        &["list"],
        &["identify"],
        &["identify", "-F", "xml", "a.mkv"],
        &["identify", "-F", "text", "-J", "a.mkv"],
    ] {
        let run = bdtools(args);
        assert_eq!((run.code, &*run.stdout), (Some(2), ""), "{args:?}");
    }
}
