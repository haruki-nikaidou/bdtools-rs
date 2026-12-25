//! `bdtools info` as a program.

#[path = "../../../library/bdtools/tests/common/mod.rs"]
mod common;

use std::ffi::OsStr;
use std::process::{Command, Output};

fn bdtools(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .args(args)
        .output()
        .expect("run bdtools")
}

#[test]
fn info_prints_the_element_tree() {
    let file = common::ref_mkv();
    let output = bdtools(&["info".as_ref(), file.as_ref(), "-P".as_ref()]);
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout.starts_with("+ EBML at 0\n"), "{stdout}");
    assert!(stdout.contains("\n+ Segment: size "), "{stdout}");
    assert!(output.stderr.is_empty());
}

#[test]
fn a_missing_file_is_an_error() {
    let output = bdtools(&["info".as_ref(), "no-such-file.mkv".as_ref()]);
    let stderr = String::from_utf8(output.stderr).expect("UTF-8");
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr.starts_with("Error: no-such-file.mkv: "), "{stderr}");
    assert!(output.stdout.is_empty());
}
