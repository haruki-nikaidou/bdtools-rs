//! Reading a stream file and demuxing it at the same time.
//!
//! The reader stays on the calling thread, together with everything it calls, and
//! a second thread parses. The result does not depend on the threads: the chunks
//! are the same, in the same order, as when both take turns on one thread.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use crate::error::BdError;
use crate::scan::measured::MeasuredSnapshot;

use super::Demuxer;

/// Receives the counts after every chunk of the full pass.
pub(super) type Watcher<'a> = dyn FnMut(MeasuredSnapshot) + 'a;

/// Chunks that exist at once: one is read while the other is parsed.
const CHUNKS: usize = 2;

enum Input {
    Chunk(Vec<u8>),
    /// The file was read to its end. Without this message reading was given up.
    End,
}

/// Runs `demuxer` on a thread of its own, over chunks of `chunk_size` bytes.
///
/// The outer error means that the thread could not be started and nothing was
/// read; the inner one that reading failed or was cancelled. What was read before
/// is counted either way.
pub(super) fn scan_threaded(
    mut demuxer: Demuxer<'_>,
    reader: &mut dyn Read,
    chunk_size: usize,
    cancel: &AtomicBool,
    mut watcher: Option<&mut Watcher<'_>>,
) -> io::Result<Result<(), BdError>> {
    let (chunks, received) = mpsc::sync_channel(1);
    let (spent, recycled) = mpsc::sync_channel(CHUNKS);
    let (snapshots, taken) = mpsc::channel();
    let snapshots = watcher.is_some().then_some(snapshots);
    thread::scope(|scope| {
        // Sending fails when the other side has stopped, which it notices itself.
        let parser = thread::Builder::new().spawn_scoped(scope, move || {
            for input in received {
                let chunk = match input {
                    Input::Chunk(chunk) => chunk,
                    Input::End => {
                        demuxer.finish();
                        return false;
                    }
                };
                if demuxer.parse(&chunk) {
                    return true;
                }
                // Before the chunk goes back, so that the reader finds the counts
                // when it has the chunk.
                if let Some(snapshots) = &snapshots {
                    let _ = snapshots.send(demuxer.snapshot());
                }
                let _ = spent.send(chunk);
            }
            false
        })?;

        let mut fresh = CHUNKS;
        let result = loop {
            if let Some(watch) = watcher.as_deref_mut() {
                taken.try_iter().for_each(&mut *watch);
            }
            let mut chunk = if fresh > 0 {
                fresh -= 1;
                Vec::new()
            } else {
                match recycled.recv() {
                    Ok(chunk) => chunk,
                    Err(_) => break Ok(()),
                }
            };
            match read_chunk(reader, &mut chunk, chunk_size, cancel) {
                Ok(true) => {
                    let _ = chunks.send(Input::Chunk(chunk));
                }
                Ok(false) => {
                    let _ = chunks.send(Input::End);
                    break Ok(());
                }
                Err(error) => break Err(error),
            }
        };
        drop(chunks);
        if let Some(watch) = watcher {
            taken.iter().for_each(watch);
        }
        let finished_early = parser
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        // Whatever happened to the reader behind that point does not matter.
        Ok(if finished_early { Ok(()) } else { result })
    })
}

/// Runs `demuxer` between the reads, on the calling thread.
pub(super) fn scan_sequential(
    mut demuxer: Demuxer<'_>,
    reader: &mut dyn Read,
    chunk_size: usize,
    cancel: &AtomicBool,
    mut watcher: Option<&mut Watcher<'_>>,
) -> Result<(), BdError> {
    let mut chunk = Vec::new();
    while read_chunk(reader, &mut chunk, chunk_size, cancel)? {
        if demuxer.parse(&chunk) {
            return Ok(());
        }
        if let Some(watch) = &mut watcher {
            watch(demuxer.snapshot());
        }
    }
    demuxer.finish();
    Ok(())
}

/// Fills `chunk` with the next `size` bytes, or with those that are left. Returns
/// `false` at the end of the file.
///
/// An error discards the chunk, so that on a damaged disc what is measured ends at
/// a multiple of `size`.
fn read_chunk(
    reader: &mut dyn Read,
    chunk: &mut Vec<u8>,
    size: usize,
    cancel: &AtomicBool,
) -> Result<bool, BdError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(BdError::ScanCancelled);
    }
    chunk.resize(size, 0);
    let mut length = 0;
    while length < size {
        match reader.read(&mut chunk[length..]) {
            Ok(0) => break,
            Ok(count) => length += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(BdError::Io(error)),
        }
    }
    chunk.truncate(length);
    Ok(length > 0)
}

#[cfg(test)]
mod tests;
