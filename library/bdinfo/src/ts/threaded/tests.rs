use std::cell::RefCell;
use std::io::Cursor;

use super::super::packets::pes_dts;
use super::super::testing::{
    AVC, AVC_PARAMETERS, FILE_NAME, VIDEO_PID, empty_playlist, stream_file, video_playlist,
};
use super::super::{ScanPass, TsStreamFile};
use super::*;

/// Size of a source packet.
const PACKET: usize = 192;

/// Fails every read.
struct Unreadable;

impl Read for Unreadable {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("read failed"))
    }
}

/// Calls `on_read` with the size of the buffer before every read.
struct Observed<F> {
    content: Cursor<Vec<u8>>,
    on_read: F,
}

impl<F: FnMut(usize) -> io::Result<()>> Read for Observed<F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (self.on_read)(buffer.len())?;
        self.content.read(buffer)
    }
}

fn observed<F: FnMut(usize) -> io::Result<()>>(content: Vec<u8>, on_read: F) -> Observed<F> {
    Observed {
        content: Cursor::new(content),
        on_read,
    }
}

/// Which of the two ways to run a demuxer is tested.
#[derive(Debug, Clone, Copy)]
enum Mode {
    Threaded,
    Sequential,
}

const MODES: [Mode; 2] = [Mode::Threaded, Mode::Sequential];

/// Scans for a playlist that plays the file and returns the result, the file and
/// the snapshots.
fn scan(
    mode: Mode,
    reader: &mut dyn Read,
    pass: ScanPass,
    chunk_size: usize,
    cancel: &AtomicBool,
) -> (Result<(), BdError>, TsStreamFile, Vec<MeasuredSnapshot>) {
    let mut file = TsStreamFile::new(FILE_NAME);
    let mut playlists = [video_playlist()];
    let mut snapshots = Vec::new();
    let mut watch = |snapshot| snapshots.push(snapshot);
    let demuxer = Demuxer::new(&mut file, &mut playlists, pass);
    let result = match mode {
        Mode::Threaded => {
            scan_threaded(demuxer, reader, chunk_size, cancel, Some(&mut watch)).unwrap()
        }
        Mode::Sequential => scan_sequential(demuxer, reader, chunk_size, cancel, Some(&mut watch)),
    };
    (result, file, snapshots)
}

/// Both tables and one packet for every second of video.
fn frames(count: u64) -> Vec<u8> {
    let units: Vec<(u16, Vec<u8>)> = (1..=count)
        .map(|second| {
            let time = second * 90_000;
            (VIDEO_PID, pes_dts(0xE0, time, time, &[0x5A; 40]))
        })
        .collect();
    stream_file(&[(AVC, VIDEO_PID)], &units)
}

#[test]
fn both_modes_take_a_snapshot_after_every_chunk() {
    let content = frames(6);
    let cancel = AtomicBool::new(false);
    let [threaded, sequential] = MODES.map(|mode| {
        let reader = &mut content.as_slice();
        let (result, file, snapshots) = scan(mode, reader, ScanPass::Full, PACKET, &cancel);
        result.unwrap();
        (file, snapshots)
    });
    assert_eq!(threaded, sequential);

    let (file, snapshots) = threaded;
    assert_eq!(file.size, content.len() as u64);
    assert_eq!(snapshots.len(), content.len() / PACKET);
    assert!(snapshots.iter().all(|snapshot| snapshot.file == FILE_NAME));
    let packets: Vec<u64> = snapshots
        .iter()
        .map(|snapshot| snapshot.playlists[0].measured_bytes / 192)
        .collect();
    // The first frame closes no window; every other one does with its own packet.
    assert_eq!(packets, [0, 0, 0, 4, 5, 6, 7, 8]);
}

#[test]
fn snapshots_arrive_while_the_file_is_read() {
    // The reader needs a chunk back for its third read, and the snapshot is sent
    // before that.
    let log = RefCell::new(Vec::new());
    let mut reader = observed(frames(4), |_| {
        log.borrow_mut().push("read");
        Ok(())
    });
    let mut file = TsStreamFile::new(FILE_NAME);
    let mut playlists = [video_playlist()];
    let demuxer = Demuxer::new(&mut file, &mut playlists, ScanPass::Full);
    let mut watch = |_| log.borrow_mut().push("snapshot");
    let cancel = AtomicBool::new(false);
    scan_threaded(demuxer, &mut reader, PACKET, &cancel, Some(&mut watch))
        .unwrap()
        .unwrap();
    let log = log.into_inner();
    let first_snapshot = log.iter().position(|&entry| entry == "snapshot");
    let last_read = log.iter().rposition(|&entry| entry == "read");
    assert!(first_snapshot < last_read, "{log:?}");
}

#[test]
fn the_quick_pass_stops_at_the_chunk_that_completes_it() {
    let mut units = vec![(VIDEO_PID, pes_dts(0xE0, 90_000, 90_000, &AVC_PARAMETERS))];
    units.extend((0..8).map(|index| {
        let time = 180_000 + index * 3600;
        (VIDEO_PID, pes_dts(0xE0, time, time, &[0; 40]))
    }));
    let content = stream_file(&[(AVC, VIDEO_PID)], &units);
    for mode in MODES {
        let mut reader = Cursor::new(content.clone());
        let cancel = AtomicBool::new(false);
        let (result, file, _) = scan(mode, &mut reader, ScanPass::Quick, PACKET, &cancel);
        result.unwrap();
        assert!(file.streams[&VIDEO_PID].base().is_initialized);
        assert_eq!(file.size, 2 * 192, "{mode:?}");
        if matches!(mode, Mode::Sequential) {
            assert_eq!(reader.position(), 3 * 192);
        }
    }
}

#[test]
fn an_error_behind_the_end_of_the_quick_pass_does_not_matter() {
    let unit = pes_dts(0xE0, 90_000, 90_000, &AVC_PARAMETERS);
    let content = stream_file(&[(AVC, VIDEO_PID)], &[(VIDEO_PID, unit)]);
    let mut reader = content.as_slice().chain(Unreadable);
    let cancel = AtomicBool::new(false);
    for mode in MODES {
        let (result, file, _) = scan(mode, &mut reader, ScanPass::Quick, PACKET, &cancel);
        result.unwrap();
        assert_eq!(file.size, 2 * 192, "{mode:?}");
        reader = content.as_slice().chain(Unreadable);
    }
}

#[test]
fn an_error_keeps_what_was_counted() {
    let content = frames(7);
    for mode in MODES {
        // Three whole chunks of two packets, and part of the fourth.
        let mut reader = content[..7 * PACKET].chain(Unreadable);
        let cancel = AtomicBool::new(false);
        let (result, file, snapshots) =
            scan(mode, &mut reader, ScanPass::Full, 2 * PACKET, &cancel);
        assert_eq!(result.unwrap_err().to_string(), "io error: read failed");
        assert_eq!(file.size, 6 * 192, "{mode:?}");
        // The last frame's window stays open.
        assert_eq!(file.stream_diagnostics[&VIDEO_PID].len(), 3);
        assert_eq!(file.length, 2.0);
        assert_eq!(snapshots.len(), 3);
    }
}

#[test]
fn interrupted_reads_are_repeated() {
    for mode in MODES {
        let mut was_interrupted = false;
        let mut reader = observed(frames(1), |_| {
            if std::mem::replace(&mut was_interrupted, true) {
                Ok(())
            } else {
                Err(io::ErrorKind::Interrupted.into())
            }
        });
        let cancel = AtomicBool::new(false);
        let (result, file, _) = scan(mode, &mut reader, ScanPass::Full, 4096, &cancel);
        result.unwrap();
        assert_eq!(file.stream_order, [VIDEO_PID]);
    }
}

#[test]
fn a_cancelled_scan_does_not_read() {
    for mode in MODES {
        let cancel = AtomicBool::new(true);
        let (result, ..) = scan(mode, &mut Unreadable, ScanPass::Full, 4096, &cancel);
        assert_eq!(result.unwrap_err().to_string(), "scan cancelled");
    }
}

#[test]
fn cancelling_takes_effect_at_the_next_chunk() {
    for mode in MODES {
        let cancel = AtomicBool::new(false);
        let mut reader = observed(frames(7), |_| {
            cancel.store(true, Ordering::Relaxed);
            Ok(())
        });
        let (result, file, snapshots) =
            scan(mode, &mut reader, ScanPass::Full, 4 * PACKET, &cancel);
        assert_eq!(result.unwrap_err().to_string(), "scan cancelled");
        assert_eq!(reader.content.position(), 4 * 192);
        assert_eq!(file.size, 4 * 192, "{mode:?}");
        // The chunk that was read is counted and reported.
        assert_eq!(snapshots.len(), 1);
    }
}

#[test]
fn the_pass_decides_the_chunk_size_and_whether_there_are_snapshots() {
    for (pass, chunk_size, snapshot_count) in
        [(ScanPass::Quick, 16_384, 0), (ScanPass::Full, 262_144, 1)]
    {
        let mut sizes = Vec::new();
        let mut reader = observed(frames(1), |size| {
            sizes.push(size);
            Ok(())
        });
        let mut snapshots = 0;
        let mut watch = |_| snapshots += 1;
        let cancel = AtomicBool::new(false);
        let watcher: Option<&mut Watcher<'_>> = Some(&mut watch);
        TsStreamFile::new(FILE_NAME)
            .scan(&mut reader, &mut [video_playlist()], pass, &cancel, watcher)
            .unwrap();
        assert_eq!(sizes[0], chunk_size);
        assert_eq!(snapshots, snapshot_count);
    }
}

#[test]
fn nothing_is_read_without_playlists() {
    let mut file = TsStreamFile::new(FILE_NAME);
    let cancel = AtomicBool::new(false);
    file.scan(&mut Unreadable, &mut [], ScanPass::Full, &cancel, None)
        .unwrap();
    assert_eq!(file, TsStreamFile::new(FILE_NAME));

    // A playlist that does not play the file is enough.
    let mut playlists = [empty_playlist()];
    let mut reader = frames(1);
    file.scan(
        &mut reader.as_slice(),
        &mut playlists,
        ScanPass::Full,
        &cancel,
        None,
    )
    .unwrap();
    assert_eq!(file.stream_order, [VIDEO_PID]);
    reader.clear();
    // Another scan starts over.
    file.scan(
        &mut reader.as_slice(),
        &mut playlists,
        ScanPass::Full,
        &cancel,
        None,
    )
    .unwrap();
    assert_eq!(file, TsStreamFile::new(FILE_NAME));
}
