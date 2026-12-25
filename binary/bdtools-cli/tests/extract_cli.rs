//! `bdtools extract` as a program.

#[path = "../../../library/bdtools/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Runs `bdtools extract` in `dir`.
fn extract(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .arg("extract")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run bdtools")
}

fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("extract-cli-{name}"));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create a directory");
    path
}

fn source_mkv() -> String {
    let path = common::extract_mkv();
    path.to_str().expect("a UTF-8 path").to_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("UTF-8")
}

#[test]
fn tracks_are_written_with_their_cue_sheet() {
    let dir = directory("tracks");
    let src = source_mkv();
    let args = [
        "tracks",
        &src,
        "--cuesheet",
        "-c",
        "shift_jis",
        "0:v.h264",
        "1:a.aac",
        "2:s.srt",
    ];
    let output = extract(&dir, &args);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    assert!(stdout.ends_with("Progress: 100%\n"), "{stdout}");
    for name in ["v.h264", "v.cue", "a.aac", "a.cue", "s.srt", "s.cue"] {
        assert!(dir.join(name).metadata().expect(name).len() > 0, "{name}");
    }
    assert!(
        fs::read(dir.join("v.h264"))
            .unwrap()
            .starts_with(&[0, 0, 0, 1])
    );
}

#[test]
fn text_modes_write_only_their_data_to_stdout() {
    let dir = directory("stdout");
    let src = source_mkv();
    let modes: [(&[&str], &str); 5] = [
        (
            &["chapters"],
            "\u{FEFF}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Chapters>\n",
        ),
        (
            &["chapters", "-s"],
            "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Opening\n",
        ),
        (
            &["chapters", "--simple", "--simple-language", "ja"],
            "CHAPTER01=00:00:00.000\nCHAPTER01NAME=始まり\n",
        ),
        (
            &["tags", "-T"],
            "\u{FEFF}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Tags>\n",
        ),
        (
            &["cuesheet"],
            "\u{FEFF}TITLE \"A & B\"\nFILE \"for-extract.mkv\" WAVE\n",
        ),
    ];
    for (mode, start) in modes {
        let args = [&mode[..1], &[src.as_str()], &mode[1..]].concat();
        let output = extract(&dir, &args);
        assert_eq!(output.status.code(), Some(0), "{mode:?}");
        assert!(output.stderr.is_empty(), "{mode:?}");
        let stdout = String::from_utf8(output.stdout).expect("UTF-8");
        assert!(stdout.starts_with(start), "{mode:?}:\n{stdout}");

        let dash = extract(&dir, &[&args[..], &["-"]].concat());
        assert_eq!(dash.stdout, stdout.as_bytes(), "{mode:?}");
        let file = extract(&dir, &[&args[..], &["out", "--parse-fully"]].concat());
        assert!(file.status.success() && file.stdout.is_empty(), "{mode:?}");
        assert_eq!(
            fs::read_to_string(dir.join("out")).unwrap(),
            stdout,
            "{mode:?}"
        );
    }
    assert!(!dir.join("-").exists());
}

#[test]
fn an_attachment_without_a_name_keeps_its_own() {
    let dir = directory("attachments");
    let output = extract(&dir, &["attachments", &source_mkv(), "1:"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let expected: Vec<u8> = (0..=255).collect();
    assert_eq!(fs::read(dir.join("stored name.bin")).unwrap(), expected);
}

#[test]
fn track_text_modes_write_files() {
    let dir = directory("text");
    let src = source_mkv();
    let output = extract(&dir, &["timestamps_v2", &src, "0:v.txt", "2:s.txt"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let subs = fs::read_to_string(dir.join("s.txt")).unwrap();
    assert_eq!(subs, "# timestamp format v2\n500\n2000\n3250\n");

    // The audio track has no cues.
    let output = extract(&dir, &["cues", &src, "0:v.cues", "1:a.cues"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "Warning: there are no cues for track 1\n");
    let cues = fs::read_to_string(dir.join("v.cues")).unwrap();
    let first = cues.lines().next().expect("a cue");
    assert!(first.starts_with("timestamp=00:00:00."), "{cues}");
    assert!(first.contains(" duration=- cluster_position="), "{cues}");
}

#[test]
fn usage_errors_exit_with_2() {
    let dir = directory("usage");
    let src = dir.join("rich.mkv");
    fs::copy(common::extract_mkv(), &src).unwrap();
    let cases: [(&[&str], &str); 9] = [
        (
            &["tracks", "rich.mkv", "0:a", "0:b"],
            "Error: the track 0 is given twice\n",
        ),
        (
            &["tracks", "rich.mkv", "0:./rich.mkv"],
            "Error: the output './rich.mkv' is the source file\n",
        ),
        (
            &["chapters", "rich.mkv", "rich.mkv"],
            "Error: the output 'rich.mkv' is the source file\n",
        ),
        (
            &["cues", "rich.mkv", "7:a"],
            "Error: there is no track with the ID 7\n",
        ),
        (
            &["tags", "missing.mkv"],
            "Error: cannot read 'missing.mkv': ",
        ),
        (&["tracks", "rich.mkv"], "error: "),
        (
            &["tracks", "rich.mkv", "a"],
            "error: invalid value 'a' for '<TID:FILE>...'",
        ),
        (&["tracks", "rich.mkv", "0:"], "error: "),
        (
            &["tracks", "rich.mkv", "--raw", "--fullraw", "0:a"],
            "error: ",
        ),
    ];
    for (args, expected) in cases {
        let output = extract(&dir, args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            stderr(&output).starts_with(expected),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    assert_eq!(
        fs::read(&src).unwrap(),
        fs::read(common::extract_mkv()).unwrap()
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn an_unsupported_codec_names_the_way_out() {
    let dir = directory("unsupported");
    let src = dir.join("a.mkv");
    fs::copy(common::extract_mkv(), &src).unwrap();
    let set = "codec-id=S_UNKNOWN";
    let args = [
        "-q",
        src.to_str().unwrap(),
        "--edit",
        "track:s1",
        "--set",
        set,
    ];
    common::run("mkvpropedit", &args);
    let output = extract(&dir, &["tracks", "a.mkv", "0:v.h264", "2:s"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        stderr(&output),
        "Error: track 2: CodecID 'S_UNKNOWN' cannot be extracted (use --raw)\n"
    );
    assert!(!dir.join("v.h264").exists());
    let output = extract(&dir, &["tracks", "a.mkv", "--raw", "2:s"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(fs::read(dir.join("s")).unwrap().starts_with(b"Hello"));
}
