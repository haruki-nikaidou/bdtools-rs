//! The top-level behavior of the `bdtools` executable: help, version,
//! completions, option files and usage errors.

use std::path::PathBuf;
use std::process::{Command, Output};

fn bdtools(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .args(args)
        .output()
        .expect("run bdtools")
}

fn stdout(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout).expect("UTF-8 stdout")
}

fn stderr(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr).expect("UTF-8 stderr")
}

/// Writes an option file for one test and returns the `@path` argument.
fn option_file(name: &str, content: &str) -> String {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, content).expect("write the option file");
    format!("@{}", path.display())
}

const TAGLINE: &str = "Blu-ray toolkit: BDInfo reports, Matroska tools, FFmpeg encoding";

const HEADER: &str =
    "bdtools 0.1.0 - Blu-ray toolkit: BDInfo reports, Matroska tools, FFmpeg encoding\n";

#[test]
fn the_top_level_help_is_headed_by_the_banner_unless_declined() {
    let bare_help = bdtools(&["--no-banner", "--help"]);
    assert_eq!(bare_help.status.code(), Some(0));
    assert!(
        !stdout(&bare_help).contains(HEADER),
        "{}",
        stdout(&bare_help)
    );
    assert!(
        stdout(&bare_help).contains("Usage: bdtools"),
        "{}",
        stdout(&bare_help)
    );
    // Without the banner clap's own `about` line carries the tagline; under the
    // banner the card starts at the usage line.
    let card = stdout(&bare_help)
        .strip_prefix(&format!("{TAGLINE}\n\n"))
        .expect("the bare help starts with the tagline");

    for args in [[].as_slice(), &["-h"], &["--help"]] {
        let output = bdtools(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        assert_eq!(stdout(&output), format!("{HEADER}\n{card}"), "{args:?}");
        assert_eq!(stderr(&output), "", "{args:?}");
    }
}

#[test]
fn the_help_of_a_subcommand_has_no_banner() {
    let output = bdtools(&["completions", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(!stdout(&output).contains(HEADER), "{}", stdout(&output));
    assert!(
        stdout(&output).contains("Usage: bdtools completions"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn version_names_the_executable() {
    let output = bdtools(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "bdtools 0.1.0\n");
}

#[test]
fn completions_go_to_stdout() {
    let output = bdtools(&["completions", "bash"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("bdtools"));
}

#[test]
fn an_option_file_supplies_arguments() {
    let file = option_file("completions.json", r#"["completions", "bash"]"#);
    let output = bdtools(&[&file]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(output.stdout, bdtools(&["completions", "bash"]).stdout);
}

#[test]
fn a_bad_option_file_is_a_usage_error() {
    let not_an_array = option_file("object.json", r#"{"completions": "bash"}"#);
    for (file, message) in [
        (not_an_array.as_str(), "is not a JSON array of strings"),
        (
            "@/no/such/options.json",
            "cannot read the option file '/no/such/options.json'",
        ),
    ] {
        let output = bdtools(&[file]);
        assert_eq!(output.status.code(), Some(2), "{file}");
        assert_eq!(stdout(&output), "", "{file}");
        assert!(
            stderr(&output).starts_with("error: "),
            "{}",
            stderr(&output)
        );
        assert!(stderr(&output).contains(message), "{}", stderr(&output));
    }
}

#[test]
fn an_unknown_subcommand_is_a_usage_error() {
    let output = bdtools(&["frobnicate"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains("frobnicate"),
        "{}",
        stderr(&output)
    );
}
