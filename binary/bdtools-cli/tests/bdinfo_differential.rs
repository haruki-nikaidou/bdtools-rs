//! `bdtools bdinfo` next to bdinfo-rs, on the fixtures and on any other disc.
//!
//! bdinfo-rs is expected as `reference/release/bdinfo-rs` in the target directory,
//! or where `BDTOOLS_REFERENCE_BIN` says. Besides the fixtures, the discs in
//! `test-discs` in the target directory and those that `BDTOOLS_TEST_DISCS` names,
//! separated by colons, are compared.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a program did.
#[derive(Debug, PartialEq, Eq)]
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: Vec<String>,
    /// The files it wrote, by name.
    reports: BTreeMap<String, Vec<u8>>,
}

fn target_dir() -> &'static Path {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    tmp.parent().expect("a folder in the target directory")
}

fn reference() -> PathBuf {
    std::env::var_os("BDTOOLS_REFERENCE_BIN").map_or_else(
        || target_dir().join("reference/release/bdinfo-rs"),
        PathBuf::from,
    )
}

fn discs() -> Vec<PathBuf> {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/bdinfo/tests/fixtures");
    let mut discs: Vec<PathBuf> = ["BigBuckBunny", "BigBuckBunny.iso", "MultiPlaylist"]
        .map(|name| fixtures.join(name))
        .into();
    if let Ok(entries) = std::fs::read_dir(target_dir().join("test-discs")) {
        let paths = entries.map(|entry| entry.expect("an entry").path());
        discs.extend(paths.filter(|path| path.join("BDMV").is_dir()));
    }
    if let Some(paths) = std::env::var_os("BDTOOLS_TEST_DISCS") {
        discs.extend(std::env::split_paths(&paths).filter(|path| !path.as_os_str().is_empty()));
    }
    discs
}

/// Runs a program on `disc` with an empty folder for the report. The path of that
/// folder is replaced in what the program prints.
fn run(mut command: Command, disc: &Path, name: &str, args: &[&str]) -> Run {
    let dest = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("differential-{name}"));
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).expect("create a folder");
    let output = command
        .args([disc.as_os_str(), dest.as_os_str()])
        .args(args)
        .output()
        .unwrap_or_else(|err| panic!("cannot run {command:?}: {err}"));
    let text = |bytes: Vec<u8>| {
        let text = String::from_utf8(bytes).expect("UTF-8");
        text.replace(dest.to_str().expect("UTF-8"), "<dest>")
    };
    let entries = std::fs::read_dir(&dest).expect("list the folder");
    let reports = entries.map(|entry| {
        let path = entry.expect("an entry").path();
        let name = path.file_name().map(OsStr::to_string_lossy);
        let data = std::fs::read(&path).expect("read the report");
        (name.expect("a name").into_owned(), data)
    });
    let run = Run {
        code: output.status.code(),
        stdout: text(output.stdout),
        stderr: without_timing(&text(output.stderr)),
        reports: reports.collect(),
    };
    std::fs::remove_dir_all(&dest).expect("remove the folder");
    run
}

/// The parts of stderr that do not depend on the speed of the scan: of the progress
/// line only the first and the last state, each without its times.
fn without_timing(stderr: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut progress = Vec::new();
    for part in stderr.split('\r').map(str::trim_end) {
        match part.split_once(" | Elapsed: ") {
            Some((state, _)) => progress.push(state.to_owned()),
            None if part.is_empty() => {}
            None => parts.push(part.to_owned()),
        }
    }
    parts.extend(progress.first().cloned());
    parts.extend(progress.last().cloned());
    parts
}

/// Runs both programs, expects the same from them and returns it.
fn compare(disc: &Path, args: &[&str]) -> Run {
    let expected = run(Command::new(reference()), disc, "reference", args);
    let mut bdtools = Command::new(env!("CARGO_BIN_EXE_bdtools"));
    bdtools.arg("bdinfo");
    let actual = run(bdtools, disc, "bdtools", args);
    let what = format!("{} {args:?}", disc.display());
    assert_eq!(actual.code, expected.code, "{what}");
    assert_eq!(actual.stdout, expected.stdout, "{what}");
    assert_eq!(actual.stderr, expected.stderr, "{what}");
    let names = |run: &Run| run.reports.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&actual), names(&expected), "{what}");
    assert!(actual.reports == expected.reports, "{what}: reports differ");
    actual
}

#[test]
#[ignore = "needs a build of bdinfo-rs"]
fn both_programs_do_the_same() {
    for disc in discs() {
        let whole = compare(
            &disc,
            &[
                "--whole",
                "--show-short-playlists",
                "--show-looping-playlists",
                "--short-playlist-seconds",
                "0",
            ],
        );
        let mut words = whole.stdout.split_whitespace();
        let Some(first) = words.find(|word| word.ends_with(".MPLS")) else {
            continue;
        };
        compare(&disc, &["-m", first]);
        compare(&disc, &["--list"]);
    }
}
