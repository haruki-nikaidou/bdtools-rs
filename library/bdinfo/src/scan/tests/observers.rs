//! What a scan reports while it runs, and how it is stopped.

use std::collections::BTreeMap;

use super::*;

/// File, bytes done and total of every report.
type Events = Vec<(String, u64, u64)>;

fn events(fs: &dyn DiscFs, mode: ScanMode, files: Option<&BTreeSet<String>>) -> Events {
    let mut events = Vec::new();
    let mut collect =
        |report: ScanProgress<'_>| events.push((report.file.to_owned(), report.done, report.total));
    let cancel = AtomicBool::new(false);
    let observers = ScanObservers::new(&mut collect, &cancel);
    open_fs(fs, mode, ScanOptions::default(), files, observers).unwrap();
    events
}

fn done(events: &Events) -> Vec<u64> {
    events.iter().map(|event| event.1).collect()
}

/// Two playlists of a clip each, whose stream files have 1000 and 500 bytes
/// without packets.
fn plain_disc() -> MemFs {
    disc_of(
        &[
            Clip::new("00000", vec![0; 1000]),
            Clip::new("00001", vec![0; 500]),
        ],
        &[("00000", &["00000"]), ("00001", &["00001"])],
    )
}

#[test]
fn progress_covers_the_selected_files() {
    let disc = plain_disc();
    let all = events(&disc, ScanMode::Full, None);
    // Per file: the opening, before and after the read of the content and of two
    // that find the end, and the end.
    let expected = [[0, 0].as_slice(), &[1000; 8], &[1500; 6]].concat();
    assert_eq!(done(&all), expected);
    assert!(all.iter().all(|event| event.2 == 1500));
    let names: Vec<&str> = all.iter().map(|event| event.0.as_str()).collect();
    assert_eq!(names, [["00000.M2TS"; 8], ["00001.M2TS"; 8]].concat());

    let first = BTreeSet::from(["00000.M2TS".to_owned()]);
    let selected = events(&disc, ScanMode::Full, Some(&first));
    assert_eq!(done(&selected), [[0, 0].as_slice(), &[1000; 6]].concat());
    assert!(selected.iter().all(|event| event.2 == 1000));

    let nothing = BTreeSet::new();
    assert!(events(&disc, ScanMode::Full, Some(&nothing)).is_empty());
    assert!(events(&disc, ScanMode::Metadata, None).is_empty());
}

#[test]
fn only_the_last_pass_reports_progress() {
    let file = two_chunk_file(&[(0x1B, 0x1011)], &[1, 2, 3], &[46, 47, 48]);
    let size = file.len() as u64;
    let disc = one_clip_disc(file, None);

    // The quick pass ends early and jumps to the end of the file.
    let codecs = done(&events(&disc, ScanMode::Codecs, None));
    assert_eq!(codecs[..3], [0, 0, 16_384]);
    assert!(codecs.is_sorted());
    assert!(codecs[codecs.len() - 2] < CHUNK as u64);
    assert_eq!(codecs.last(), Some(&size));

    let full = done(&events(&disc, ScanMode::Full, None));
    assert_eq!(full[..3], [0, 0, CHUNK as u64]);
    assert!(full.is_sorted());
    assert_eq!(full.last(), Some(&size));
}

#[test]
fn a_file_is_reported_before_it_is_opened() {
    let first = video_file(&[1, 2]);
    let end = first.len() as u64;
    let disc = disc_of(
        &[
            Clip::new("00011", first),
            Clip::new("00022", video_file(&[1])).with_fault(0),
        ],
        &[("00000", &["00011"]), ("00001", &["00022"])],
    );
    let events = events(&disc, ScanMode::Full, None);
    let of_second: Vec<u64> = events
        .iter()
        .filter(|event| event.0 == "00022.M2TS")
        .map(|event| event.1)
        .collect();
    // Before opening, before the read that fails, and at the end.
    assert_eq!(of_second, [end, end, events[0].2]);
}

fn observed(fs: &dyn DiscFs, mode: ScanMode) -> (Disc, Vec<MeasuredSnapshot>) {
    let mut snapshots = Vec::new();
    let mut watch = |snapshot| snapshots.push(snapshot);
    let mut quiet = |_: ScanProgress<'_>| {};
    let cancel = AtomicBool::new(false);
    let observers = ScanObservers::new(&mut quiet, &cancel).with_measured(&mut watch);
    let report = open_fs(fs, mode, ScanOptions::default(), None, observers).unwrap();
    (report.disc, snapshots)
}

#[test]
fn counts_are_handed_over_after_every_chunk_and_file() {
    let (disc, snapshots) = observed(&shared_clip_disc(), ScanMode::Full);
    let covered: Vec<(&str, Vec<&str>)> = snapshots
        .iter()
        .map(|snapshot| {
            let playlists = snapshot.playlists.iter();
            let names = playlists.map(|playlist| playlist.name.as_str());
            (snapshot.file.as_str(), names.collect())
        })
        .collect();
    let first = ("00011.M2TS", vec!["00000.MPLS", "00002.MPLS"]);
    let second = ("00022.M2TS", vec!["00001.MPLS"]);
    let third = ("00033.M2TS", vec!["00002.MPLS"]);
    let expected = [first, second, third].map(|file| [file.clone(), file]);
    assert_eq!(covered, expected.concat());

    let mut last = BTreeMap::new();
    for playlist in snapshots.iter().flat_map(|snapshot| &snapshot.playlists) {
        let before = last.insert(&playlist.name, playlist.measured_bytes);
        assert!(before <= Some(playlist.measured_bytes));
    }

    // The last counts are those of the finished scan.
    let live = &snapshots[5].playlists[0];
    let summary = &disc.playlists[2];
    assert_eq!(live.name, summary.name);
    assert!(live.measured_bytes > 0);
    assert_eq!(live.measured_bytes, summary.total_angle_packet_size());
    let clips: Vec<_> = summary
        .clips
        .iter()
        .map(|clip| (clip.name.as_str(), clip.angle_index, clip.packet_size()))
        .collect();
    let live_clips: Vec<_> = live
        .clips
        .iter()
        .map(|clip| (clip.name.as_str(), clip.angle_index, clip.measured_bytes))
        .collect();
    assert_eq!(live_clips, clips);
    let streams: Vec<_> = summary
        .streams
        .iter()
        .map(|row| (row.pid, row.angle_index, row.bitrate, row.active_bitrate))
        .collect();
    let live_streams: Vec<_> = live
        .streams
        .iter()
        .map(|row| (row.pid, row.angle_index, row.bitrate, row.active_bitrate))
        .collect();
    assert!(live_streams[0].2 > 0);
    assert_eq!(live_streams, streams);
}

#[test]
fn counts_grow_within_a_file() {
    let file = two_chunk_file(&[(0x1B, 0x1011)], &[1, 2, 3], &[46, 47, 48]);
    let (disc, snapshots) = observed(&one_clip_disc(file, None), ScanMode::Full);
    let counts: Vec<u64> = snapshots
        .iter()
        .map(|snapshot| snapshot.playlists[0].measured_bytes)
        .collect();
    let [first, second, end] = counts[..] else {
        panic!("two chunks and the end of the file: {counts:?}");
    };
    assert!(0 < first && first < second && second <= end);
    assert_eq!(end, disc.playlists[0].total_angle_packet_size());
}

#[test]
fn only_the_full_pass_hands_over_counts() {
    let disc = shared_clip_disc();
    let (codecs, snapshots) = observed(&disc, ScanMode::Codecs);
    assert!(snapshots.is_empty());
    let sizes = codecs.playlists.iter();
    assert!(
        sizes
            .map(PlaylistSummary::total_packet_size)
            .all(|size| size == 0)
    );
    // Watching does not change the result.
    let (watched, _) = observed(&disc, ScanMode::Full);
    assert_eq!(watched, scan_intact(&disc, ScanMode::Full));
}

#[test]
fn observers_print_what_is_set() {
    let cancel = AtomicBool::new(false);
    let mut progress = |_: ScanProgress<'_>| {};
    let mut watch = |_: MeasuredSnapshot| {};
    assert_eq!(
        format!("{:?}", ScanObservers::none()),
        "ScanObservers { progress: false, measured: false, cancelled: false, .. }"
    );
    assert_eq!(
        format!("{:?}", ScanObservers::new(&mut progress, &cancel)),
        "ScanObservers { progress: true, measured: false, cancelled: false, .. }"
    );
    cancel.store(true, Ordering::Relaxed);
    let observers = ScanObservers::new(&mut progress, &cancel).with_measured(&mut watch);
    assert_eq!(
        format!("{observers:?}"),
        "ScanObservers { progress: true, measured: true, cancelled: true, .. }"
    );
}

#[test]
fn a_scan_stops_at_the_next_read() {
    let disc = plain_disc();
    let cancel = AtomicBool::new(false);
    let mut reports = 0;
    let mut stop = |_: ScanProgress<'_>| {
        reports += 1;
        cancel.store(true, Ordering::Relaxed);
    };
    let observers = ScanObservers::new(&mut stop, &cancel);
    let options = ScanOptions::default();
    let result = open_fs(&disc, ScanMode::Full, options, None, observers);
    assert_eq!(result.unwrap_err().to_string(), "scan cancelled");
    assert_eq!(reports, 1);
}

#[test]
fn a_cancelled_file_keeps_the_counts_of_its_chunks() {
    let disc = shared_clip_disc();
    let cancel = AtomicBool::new(false);
    let mut stop_after_a_read = |report: ScanProgress<'_>| {
        if report.done > 0 {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let mut snapshots = 0;
    let mut watch = |_: MeasuredSnapshot| snapshots += 1;
    let observers = ScanObservers::new(&mut stop_after_a_read, &cancel).with_measured(&mut watch);
    let options = ScanOptions::default();
    let result = open_fs(&disc, ScanMode::Full, options, None, observers);
    assert!(matches!(result, Err(BdError::ScanCancelled)));
    // The chunk that was read, but not the end of the file.
    assert_eq!(snapshots, 1);
}

#[test]
fn a_scan_that_is_cancelled_beforehand_reports_nothing() {
    let disc = plain_disc();
    let cancel = AtomicBool::new(true);
    let mut reports = 0;
    let mut count = |_: ScanProgress<'_>| reports += 1;
    let options = ScanOptions::default();
    for mode in [ScanMode::Codecs, ScanMode::Full] {
        let observers = ScanObservers::new(&mut count, &cancel);
        let result = open_fs(&disc, mode, options, None, observers);
        assert!(matches!(result, Err(BdError::ScanCancelled)));
    }
    // Nothing is polled where no packets are read.
    let observers = ScanObservers::new(&mut count, &cancel);
    let report = open_fs(&disc, ScanMode::Metadata, options, None, observers).unwrap();
    assert_eq!(report.disc.playlists.len(), 2);
    assert_eq!(reports, 0);
}
