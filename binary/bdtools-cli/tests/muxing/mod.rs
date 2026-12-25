//! Helpers for tests that look at the output of `bdtools merge` with other tools.

#![allow(dead_code)]

#[path = "../../../../library/bdtools/tests/common/mod.rs"]
pub mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use bdtools::time::parse_timestamp;
use serde_json::Value;

pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub fn bdtools(args: &[&str]) -> Run {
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

pub fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

pub fn out(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

/// The output of a merge.
pub struct Muxed {
    pub path: PathBuf,
    pub json: Value,
}

/// Runs `bdtools merge -o <name> <args>`, which must exit with 0 and print no warning, and checks
/// the output.
pub fn merge(name: &str, args: &[&str]) -> Muxed {
    let path = out(name);
    let run = bdtools(&[&["merge", "-q", "-o", text(&path)], args].concat());
    assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
    assert_eq!((&*run.stdout, &*run.stderr), ("", ""), "{args:?}");
    check(path)
}

/// Checks that an output decodes and that mkvmerge reads it, both without complaints.
pub fn check(path: PathBuf) -> Muxed {
    let decoded = Command::new(common::tool("ffmpeg"))
        .args(["-v", "error", "-nostdin", "-i", text(&path)])
        .args(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"])
        .output()
        .expect("run ffmpeg");
    let messages = String::from_utf8_lossy(&decoded.stderr);
    assert_eq!(messages, "", "{}", path.display());
    let json = identify(&path);
    assert_eq!(json["warnings"], Value::Array(vec![]), "{}", path.display());
    Muxed { path, json }
}

pub fn identify(path: &Path) -> Value {
    serde_json::from_str(&common::run("mkvmerge", &["-J", text(path)])).expect("JSON")
}

impl Muxed {
    /// A property of a track.
    pub fn track(&self, tid: usize, name: &str) -> &Value {
        &self.json["tracks"][tid]["properties"][name]
    }

    pub fn container(&self, name: &str) -> &Value {
        &self.json["container"]["properties"][name]
    }

    /// A value of all tracks.
    pub fn each(&self, name: &str) -> Vec<&Value> {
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
    pub fn frames(&self) -> BTreeMap<u64, Vec<(f64, u64, String)>> {
        frames(&self.path)
    }

    pub fn info(&self) -> String {
        let run = bdtools(&["info", "-a", text(&self.path)]);
        assert_eq!(run.code, Some(0), "{}", run.stderr);
        run.stdout
    }
}

pub fn frames(path: &Path) -> BTreeMap<u64, Vec<(f64, u64, String)>> {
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
