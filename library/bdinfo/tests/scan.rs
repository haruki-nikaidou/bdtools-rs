//! Scans of the fixture discs by path.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use bdinfo::error::BdError;
use bdinfo::scan::{
    self, MeasuredSnapshot, ScanMode, ScanObservers, ScanOptions, ScanProgress, ScanReport,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn open(path: &Path, mode: ScanMode) -> Result<ScanReport, BdError> {
    let options = ScanOptions::default();
    let observers = ScanObservers::none();
    if scan::is_iso_path(path) {
        scan::open_iso(path, mode, options, None, observers)
    } else {
        scan::open_folder(path, mode, options, None, observers)
    }
}

#[test]
fn a_folder_and_an_image_differ_only_in_the_label() {
    let mut folder = open(&fixture("BigBuckBunny"), ScanMode::Full).unwrap();
    let image = open(&fixture("BigBuckBunny.iso"), ScanMode::Full).unwrap();
    assert!(folder.errors.is_empty());
    assert!(image.errors.is_empty());
    assert_eq!(folder.disc.volume_label, "BigBuckBunny");
    assert_eq!(image.disc.volume_label, "Blu-Ray");
    folder.disc.volume_label = "Blu-Ray".to_owned();
    assert_eq!(folder.disc, image.disc);
    assert_eq!(folder.disc.playlists.len(), 1);
    assert!(folder.disc.short_stream_files().is_empty());
}

#[test]
fn a_scan_may_start_inside_the_disc() {
    let root = fixture("MultiPlaylist");
    let disc = open(&root, ScanMode::Metadata).unwrap().disc;
    assert_eq!(disc.volume_label, "MultiPlaylist");
    assert_eq!(disc.playlists.len(), 3);
    for inside in ["BDMV", "BDMV/PLAYLIST"] {
        let report = open(&root.join(inside), ScanMode::Metadata).unwrap();
        assert_eq!(report.disc, disc);
    }
}

#[test]
fn the_last_counts_are_those_of_the_finished_scan() {
    for name in ["BigBuckBunny", "BigBuckBunny.iso"] {
        let path = fixture(name);
        let mut last: Option<MeasuredSnapshot> = None;
        let mut finished = None;
        let mut watch = |snapshot| last = Some(snapshot);
        let mut progress = |report: ScanProgress<'_>| {
            finished = Some((report.file.to_owned(), report.done == report.total));
        };
        let cancel = AtomicBool::new(false);
        let observers = ScanObservers::new(&mut progress, &cancel).with_measured(&mut watch);
        let options = ScanOptions::default();
        let report = if scan::is_iso_path(&path) {
            scan::open_iso(&path, ScanMode::Full, options, None, observers)
        } else {
            scan::open_folder(&path, ScanMode::Full, options, None, observers)
        };
        let playlist = &report.unwrap().disc.playlists[0];
        let last = last.unwrap();
        assert_eq!(last.file, "00000.M2TS");
        assert_eq!(last.playlists[0].name, playlist.name);
        let size = playlist.total_angle_packet_size();
        assert!(size > 0);
        assert_eq!(last.playlists[0].measured_bytes, size);
        assert_eq!(finished, Some(("00000.M2TS".to_owned(), true)));
    }
}

/// A directory that is removed at the end of the test.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let name = format!("bdinfo-scan-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn what_is_no_disc_does_not_open() {
    const NO_STRUCTURE: &str = "unable to locate BD structure";
    let dir = TempDir::new("no-disc");
    let error = open(&dir.0, ScanMode::Metadata).unwrap_err();
    assert_eq!(error.to_string(), NO_STRUCTURE);

    let image = dir.0.join("garbage.iso");
    std::fs::write(&image, b"not a udf volume at all").unwrap();
    assert!(open(&image, ScanMode::Metadata).is_err());

    // A valid volume without a BDMV directory.
    let mut data = std::fs::read(fixture("BigBuckBunny.iso")).unwrap();
    for at in 0..data.len() - 4 {
        if data[at..].starts_with(b"BDMV") {
            data[at] = b'X';
        }
    }
    let image = dir.0.join("renamed.iso");
    std::fs::write(&image, data).unwrap();
    let error = open(&image, ScanMode::Metadata).unwrap_err();
    assert_eq!(error.to_string(), NO_STRUCTURE);
}
