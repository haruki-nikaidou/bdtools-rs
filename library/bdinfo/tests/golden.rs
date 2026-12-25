//! The reports of the fixture discs, byte for byte.

use std::path::{Path, PathBuf};

use bdinfo::error::ScanStage;
use bdinfo::playlist::order::{named_selection, selection_order, selection_stream_files};
use bdinfo::report::{RenderOptions, render, render_with};
use bdinfo::scan::{self, ScanMode, ScanObservers, ScanOptions};
use bdinfo::vfs::MemFs;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Scans a disc like a front-end does: first its metadata, then the stream files
/// of the playlist 00000.
fn report(name: &str, options: RenderOptions) -> String {
    let path = fixture(name);
    let open = if scan::is_iso_path(&path) {
        scan::open_iso
    } else {
        scan::open_folder
    };
    let defaults = ScanOptions::default();
    let observers = ScanObservers::none();
    let listed = open(&path, ScanMode::Metadata, defaults, None, observers).unwrap();
    assert!(listed.errors.is_empty());
    let playlists = &listed.disc.playlists;
    let selection = named_selection(playlists, &["00000".to_owned()]);
    let files = selection_stream_files(playlists, &selection);

    let observers = ScanObservers::none();
    let scanned = open(&path, ScanMode::Full, defaults, Some(&files), observers).unwrap();
    let order = selection_order(&scanned.disc.playlists, &selection);
    render_with(&scanned.disc, &order, &scanned.errors, options)
}

#[track_caller]
fn assert_same_report(report: &str, golden: &str) {
    for (number, (line, expected)) in report.lines().zip(golden.lines()).enumerate() {
        assert_eq!(line, expected, "line {}", number + 1);
    }
    assert!(
        report == golden,
        "the line ends or the number of lines differ"
    );
}

#[test]
fn the_report_of_a_folder() {
    assert_same_report(
        &report("BigBuckBunny", RenderOptions::default()),
        include_str!("fixtures/golden/folder.txt"),
    );
}

#[test]
fn the_report_of_an_image() {
    assert_same_report(
        &report("BigBuckBunny.iso", RenderOptions::default()),
        include_str!("fixtures/golden/iso.txt"),
    );
}

#[test]
fn the_report_without_stream_diagnostics() {
    let options = RenderOptions {
        stream_diagnostics: false,
        ..RenderOptions::default()
    };
    assert_same_report(
        &report("BigBuckBunny", options),
        include_str!("fixtures/golden/folder-no-stream-diagnostics.txt"),
    );
}

#[test]
fn the_report_without_a_quick_summary() {
    let options = RenderOptions {
        quick_summary: false,
        ..RenderOptions::default()
    };
    assert_same_report(
        &report("BigBuckBunny", options),
        include_str!("fixtures/golden/folder-no-quick-summary.txt"),
    );
}

/// Adds the files below `path` to `disc`, sorted by name.
fn load(disc: &mut MemFs, path: &Path, dirs: &[&str]) {
    let entries = std::fs::read_dir(path).unwrap();
    let mut entries: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for entry in entries {
        let name = entry.file_name().unwrap().to_str().unwrap();
        if entry.is_dir() {
            let dirs = [dirs, &[name]].concat();
            disc.add_dir(&dirs);
            load(disc, &entry, &dirs);
        } else {
            disc.add_file(dirs, name, std::fs::read(&entry).unwrap());
        }
    }
}

/// Replaces the reasons of the warnings, which depend on the platform. The report
/// has no other tabs.
fn without_reasons(report: &str) -> String {
    let lines: Vec<String> = report
        .split("\r\n")
        .map(|line| match line.split_once('\t') {
            Some((file, _)) => format!("{file}\t<reason>"),
            None => line.to_owned(),
        })
        .collect();
    lines.join("\r\n")
}

/// The quick pass ends before the damaged spot, so the file fails only once.
#[test]
fn the_report_of_a_damaged_disc() {
    let mut disc = MemFs::new("MultiPlaylist");
    load(&mut disc, &fixture("MultiPlaylist"), &[]);
    let disc = disc.with_read_fault(&["BDMV", "STREAM", "00011.m2ts"], 5_242_880);
    let report = scan::open_fs(
        &disc,
        ScanMode::Full,
        ScanOptions::default(),
        None,
        ScanObservers::none(),
    )
    .unwrap();
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].stage, ScanStage::StreamFile);
    assert_eq!(report.errors[0].file, "00011.m2ts");
    assert_same_report(
        &without_reasons(&render(&report.disc, &report.errors)),
        include_str!("fixtures/golden/damaged-multiplaylist.txt"),
    );
}
