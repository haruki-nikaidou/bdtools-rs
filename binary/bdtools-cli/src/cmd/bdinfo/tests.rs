use std::path::Path;
use std::sync::atomic::Ordering;

use bdinfo::error::ScanStage;
use bdinfo::scan::{ClipStreamTally, ClipSummary, PlaylistSummary, ScanProgress};
use bdinfo::stream::{Pid, TsStreamType};

use super::scan::{ScanFn, scan_and_report, short_stream_line};
use super::*;

/// A clip that is played for its whole length and was not measured.
fn clip(name: &str, length: f64) -> ClipSummary {
    ClipSummary {
        name: name.to_owned(),
        display_name: name.to_owned(),
        file_size: 0,
        interleaved_file_size: 0,
        angle_index: 0,
        relative_time_in: 0.0,
        length,
        measured: false,
        payload_bytes: 0,
        packet_count: 0,
        packet_seconds: 0.0,
        file_seconds: length,
        streams: Vec::new(),
    }
}

/// A playlist with what the selection looks at. Every clip has its full length.
pub(super) fn playlist(name: &str, total_length: f64, clips: &[&str]) -> PlaylistSummary {
    PlaylistSummary {
        name: name.to_owned(),
        total_length,
        file_size: 0,
        interleaved_file_size: 0,
        chapter_count: 0,
        stream_count: 0,
        angle_count: 0,
        has_loops: false,
        streams: Vec::new(),
        clips: clips.iter().map(|name| clip(name, total_length)).collect(),
        chapters: Vec::new(),
    }
}

/// A disc of whose stream file 500 of 1640 seconds are there.
fn short_disc() -> Disc {
    let mut playlist = playlist("00000.MPLS", 1640.0, &["00011.M2TS"]);
    let clip = &mut playlist.clips[0];
    clip.measured = true;
    clip.packet_seconds = 500.0;
    clip.streams = vec![ClipStreamTally {
        pid: Pid::new(0x1011),
        stream_type: TsStreamType::AvcVideo,
        codec_short_name: "AVC".to_owned(),
        payload_bytes: 1024,
        packet_count: 8,
    }];
    Disc {
        volume_label: "DISC".to_owned(),
        disc_title: None,
        size: 0,
        interleaved_size: 0,
        is_3d: false,
        is_50hz: false,
        is_uhd: false,
        is_aacs_encrypted: false,
        is_bd_plus: false,
        is_bd_java: false,
        is_dbox: false,
        is_psp: false,
        playlists: vec![playlist],
    }
}

/// Runs `scan` with an empty folder for the report. Returns the exit code and the
/// names of the files in it afterwards.
fn exit_code(name: &str, scan: &mut ScanFn<'_>) -> (u8, Vec<String>) {
    let dest = std::env::temp_dir().join(format!("bdtools-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dest).expect("create a folder");
    let selection = ["00000.MPLS".to_owned()];
    let code = scan_and_report(scan, &dest, &selection, RenderOptions::default());
    let files = file_names(&dest);
    std::fs::remove_dir_all(&dest).expect("remove the folder");
    (code.unwrap_or_else(|code| code), files)
}

fn file_names(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).expect("list the folder");
    entries
        .map(|entry| entry.expect("an entry").file_name())
        .map(|name| name.into_string().expect("UTF-8"))
        .collect()
}

#[test]
fn a_short_stream_file_is_only_a_notice() {
    let result = exit_code("short", &mut |_, _| {
        Ok(ScanReport {
            disc: short_disc(),
            errors: Vec::new(),
        })
    });
    assert_eq!(result, (0, vec!["BDINFO.DISC.txt".to_owned()]));

    let line = short_stream_line(&short_disc().short_stream_files()[0]);
    assert!(
        line.starts_with("warning: 00011.M2TS is shorter than declared: measured "),
        "{line}"
    );
}

#[test]
fn errors_of_the_scan_exit_with_3_after_the_report() {
    let result = exit_code("errors", &mut |_, _| {
        Ok(ScanReport {
            disc: short_disc(),
            errors: vec![ScanError {
                file: "00001.M2TS".to_owned(),
                stage: ScanStage::StreamFile,
                reason: BdError::StructureNotFound,
            }],
        })
    });
    assert_eq!(result, (3, vec!["BDINFO.DISC.txt".to_owned()]));
}

#[test]
fn a_disc_that_vanishes_after_the_selection_exits_with_1() {
    let result = exit_code("vanished", &mut |_, _| Err(BdError::StructureNotFound));
    assert_eq!(result, (1, Vec::new()));
}

#[test]
fn a_cancelled_scan_exits_with_130_and_writes_no_report() {
    let result = exit_code("cancelled", &mut |progress, cancel| {
        progress(ScanProgress {
            file: "00000.M2TS",
            done: 0,
            total: 100,
        });
        assert!(!cancel.load(Ordering::Relaxed), "nobody pressed Ctrl+C");
        Err(BdError::ScanCancelled)
    });
    assert_eq!(result, (130, Vec::new()));
}
