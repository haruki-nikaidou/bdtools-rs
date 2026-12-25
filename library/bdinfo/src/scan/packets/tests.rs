use std::io::Cursor;

use super::super::testing::{Clip, disc_of};
use super::*;
use crate::disc::layout::Layout;
use crate::vfs::MemFs;

/// File, bytes done and total of every report.
type Events = Vec<(String, u64, u64)>;

fn events(total: u64, act: impl FnOnce(Progress<'_>)) -> Events {
    let mut events = Vec::new();
    let mut observe =
        |report: ScanProgress<'_>| events.push((report.file.to_owned(), report.done, report.total));
    act(Progress::new(Some(&mut observe), total));
    events
}

fn done(events: &[(String, u64, u64)]) -> Vec<u64> {
    events.iter().map(|event| event.1).collect()
}

#[test]
fn progress_never_goes_back_or_past_the_total() {
    let reports = events(100, |mut progress| {
        progress.advance("A.M2TS", 30);
        progress.report("A.M2TS");
        progress.advance("A.M2TS", 90);
        progress.finish_file("A.M2TS", 50);
    });
    assert_eq!(reports[0], ("A.M2TS".to_owned(), 30, 100));
    assert_eq!(done(&reports), [30, 30, 100, 100]);

    let reports = events(100, |mut progress| {
        progress.advance("B.M2TS", 10);
        progress.finish_file("B.M2TS", 60);
    });
    assert_eq!(done(&reports), [10, 60]);
}

#[test]
fn a_read_is_reported_before_and_after() {
    let reports = events(5, |mut progress| {
        let mut reader = CountingReader {
            source: Cursor::new([0; 5]),
            name: "A.M2TS".to_owned(),
            progress: &mut progress,
        };
        let mut buf = [0; 8];
        assert_eq!(reader.read(&mut buf).unwrap(), 5);
        assert_eq!(reader.read(&mut buf).unwrap(), 0);
    });
    assert_eq!(done(&reports), [0, 5, 5, 5]);
    assert!(reports.iter().all(|event| event.0 == "A.M2TS"));
}

/// Everything a [`PacketScan`] borrows.
struct Setup {
    disc: MemFs,
    layout: Layout,
    files: DiscFiles,
}

impl Setup {
    fn new(disc: MemFs) -> Self {
        Self {
            layout: Layout::resolve(&disc).unwrap(),
            disc,
            files: DiscFiles::default(),
        }
    }

    fn scan<'a>(&'a self, selection: Option<&'a BTreeSet<String>>) -> PacketScan<'a> {
        PacketScan {
            fs: &self.disc,
            layout: &self.layout,
            files: &self.files,
            selection,
            options: ScanOptions::default(),
        }
    }
}

#[test]
fn the_total_counts_the_source_of_every_selected_file() {
    let sizes = |sizes: &[(&str, u64)]| -> BTreeMap<String, u64> {
        sizes
            .iter()
            .map(|&(name, size)| (name.to_owned(), size))
            .collect()
    };
    let mut setup = Setup::new(disc_of(&[Clip::new("00000", vec![])], &[("00000", &[])]));
    setup.files.stream_sizes = sizes(&[("00000.M2TS", 1000), ("00001.M2TS", 500)]);
    assert_eq!(setup.scan(None).total_size(), 1500);
    setup.files.interleaved_sizes = sizes(&[("00000.SSIF", 4000)]);
    assert_eq!(setup.scan(None).total_size(), 4500);
    let second = BTreeSet::from(["00001.M2TS".to_owned()]);
    assert_eq!(setup.scan(Some(&second)).total_size(), 500);
    assert_eq!(setup.scan(Some(&BTreeSet::new())).total_size(), 0);
}

fn quick_pass<'a>(progress: Progress<'a>, cancel: Option<&'a AtomicBool>) -> Pass<'a> {
    Pass {
        kind: ScanPass::Quick,
        progress,
        watcher: None,
        cancel,
        backfills: false,
    }
}

#[test]
fn a_failed_file_is_kept_on_demand() {
    let clip = Clip::new("00000", vec![0; 200]).with_fault(0);
    let setup = Setup::new(disc_of(&[clip], &[("00000", &["00000"])]));
    let run = |sink: &mut Sink<'_>, keep_partial| {
        let mut scan = setup.scan(None);
        scan.options.keep_partial = keep_partial;
        let mut playlists = [ScanPlaylist::default()];
        let mut result = None;
        let reports = events(200, |progress| {
            result = Some(scan.run_pass(quick_pass(progress, None), &mut playlists, sink));
        });
        // The file is done, whether or not it was read.
        assert_eq!(done(&reports).last(), Some(&200));
        result.unwrap()
    };
    assert!(run(&mut Sink::strict(), true).is_err());
    for keep_partial in [true, false] {
        let mut errors = Vec::new();
        let scanned = run(&mut Sink::resilient(&mut errors), keep_partial).unwrap();
        let names: Vec<_> = scanned.keys().map(String::as_str).collect();
        assert_eq!(names, ["00000.M2TS"][..usize::from(keep_partial)]);
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].to_string(),
            "stream 00000.m2ts: io error: read failed"
        );
    }
}

#[test]
fn cancelling_is_no_failure_of_a_file() {
    let clips = ["00000", "00001"].map(|stem| Clip::new(stem, vec![0; 200]));
    let setup = Setup::new(disc_of(&clips, &[("00000", &["00000"])]));
    let cancel = AtomicBool::new(false);
    let mut reports = 0;
    let mut observe = |_: ScanProgress<'_>| {
        reports += 1;
        cancel.store(true, Ordering::Relaxed);
    };
    let mut errors = Vec::new();
    let result = setup.scan(None).run_pass(
        quick_pass(Progress::new(Some(&mut observe), 400), Some(&cancel)),
        &mut [ScanPlaylist::default()],
        &mut Sink::resilient(&mut errors),
    );
    assert!(matches!(result, Err(BdError::ScanCancelled)));
    // Only the opening of the first file.
    assert_eq!(reports, 1);
    assert!(errors.is_empty());
}
