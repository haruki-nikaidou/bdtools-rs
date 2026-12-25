//! Reading the stream files of a disc.
//!
//! A quick pass reads the start of every file to describe the streams. A full pass
//! then reads all of it to measure them, and counts for every playlist that plays
//! the file. In between the playlists get the streams for which it counts.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use super::measured::{self, MeasuredSnapshot};
use super::metadata::{
    self, DiscFiles, ScanPlaylist, ScannedFiles, clip_candidates, interleaved_name,
    select_reference,
};
use super::{ScanMode, ScanObservers, ScanOptions, ScanProgress};
use crate::disc::Sink;
use crate::disc::layout::{Dir, Layout};
use crate::error::{BdError, ScanStage};
use crate::ts::{ScanPass, TsStreamFile};
use crate::vfs::{BdFileKind, DiscFs, ReadSeek};

/// What the passes found in the stream files.
#[derive(Debug, Default)]
pub(super) struct ScannedStreams {
    /// The files of the quick pass, `None` if there was none.
    quick: Option<ScannedFiles>,
    /// The files of the full pass; empty if there was none.
    pub(super) measured: ScannedFiles,
}

impl ScannedStreams {
    /// The files that describe the streams.
    pub(super) fn described(&self) -> &ScannedFiles {
        self.quick.as_ref().unwrap_or(&self.measured)
    }
}

/// Which files of a disc to read, and how.
pub(super) struct PacketScan<'a> {
    pub(super) fs: &'a dyn DiscFs,
    pub(super) layout: &'a Layout,
    pub(super) files: &'a DiscFiles,
    /// Names in upper case of the files to read; `None` for all.
    pub(super) selection: Option<&'a BTreeSet<String>>,
    pub(super) options: ScanOptions,
}

/// One reading of all selected files.
struct Pass<'a> {
    kind: ScanPass,
    progress: Progress<'a>,
    /// Receives the counts.
    watcher: Option<&'a mut dyn FnMut(MeasuredSnapshot)>,
    cancel: Option<&'a AtomicBool>,
    /// Whether the playlists still have to learn what the codec scanners find.
    backfills: bool,
}

impl PacketScan<'_> {
    /// Runs the passes of `mode`. The counts end up in `playlists`.
    ///
    /// Only the last pass reports to `observers`. How far a quick pass reads is not
    /// known in advance, so ahead of a full pass it would spoil the progress.
    pub(super) fn run(
        &self,
        playlists: &mut [ScanPlaylist],
        mode: ScanMode,
        observers: ScanObservers<'_>,
        sink: &mut Sink<'_>,
    ) -> Result<ScannedStreams, BdError> {
        let ScanObservers {
            progress,
            measured: watcher,
            cancel,
        } = observers;
        let measures = mode.measures_bitrate();
        let skips_quick = measures && self.options.skip_quick_pass;
        let (quick_progress, full_progress) = if measures {
            (None, progress)
        } else {
            (progress, None)
        };
        let total = self.total_size();

        let quick = if skips_quick {
            None
        } else {
            let pass = Pass {
                kind: ScanPass::Quick,
                progress: Progress::new(quick_progress, total),
                watcher: None,
                cancel,
                backfills: false,
            };
            Some(self.run_pass(pass, playlists, sink)?)
        };
        let nothing = ScannedFiles::new();
        let described = quick.as_ref().unwrap_or(&nothing);
        for playlist in &mut *playlists {
            // A playlist with a missing clip fails when it is summarized.
            if let Ok(clips) = clip_candidates(playlist, self.files, described)
                && let Some(reference) = select_reference(&clips)
            {
                metadata::resolve_streams(playlist, &reference, skips_quick);
            }
        }
        metadata::clear_measurements(playlists);
        if !measures {
            return Ok(ScannedStreams {
                quick,
                measured: ScannedFiles::new(),
            });
        }

        let pass = Pass {
            kind: ScanPass::Full,
            progress: Progress::new(full_progress, total),
            watcher,
            cancel,
            backfills: skips_quick,
        };
        let measured = self.run_pass(pass, playlists, sink)?;
        for playlist in playlists {
            if let Ok(clips) = clip_candidates(playlist, self.files, &measured)
                && let Some(reference) = select_reference(&clips)
            {
                if skips_quick {
                    metadata::remove_absent_mvc(playlist, &reference);
                }
                // Captions are only counted by the full pass.
                if let Some(file) = reference.scanned {
                    metadata::merge_streams(
                        &mut playlist.streams,
                        &file.streams,
                        metadata::is_graphics,
                    );
                }
            }
        }
        Ok(ScannedStreams { quick, measured })
    }

    fn is_selected(&self, name: &str) -> bool {
        self.selection
            .is_none_or(|selection| selection.contains(name))
    }

    /// Bytes of all selected files. An interleaved file counts instead of the plain
    /// one.
    fn total_size(&self) -> u64 {
        self.files
            .stream_sizes
            .iter()
            .filter(|(name, _)| self.is_selected(name))
            .map(|(name, &size)| self.files.interleaved_size(name).unwrap_or(size))
            .fold(0, u64::saturating_add)
    }

    /// Reads the selected files in the order in which the disc lists them.
    ///
    /// A failure ends the reading of one file only. What was read before is kept
    /// unless [`ScanOptions::keep_partial`] is off. A cancelled scan ends at once,
    /// without a record and without another call of an observer.
    fn run_pass(
        &self,
        mut pass: Pass<'_>,
        playlists: &mut [ScanPlaylist],
        sink: &mut Sink<'_>,
    ) -> Result<ScannedFiles, BdError> {
        let mut scanned = ScannedFiles::new();
        let Some(dir) = &self.layout.stream else {
            return Ok(scanned);
        };
        let files = metadata::list_files(self.fs, dir, BdFileKind::Stream, sink)?;
        let mut interleaved_files = BTreeMap::new();
        if let Some(dir) = &self.layout.ssif {
            for file in metadata::list_files(self.fs, dir, BdFileKind::Interleaved, sink)? {
                interleaved_files.insert(file.name.to_ascii_uppercase(), file);
            }
        }
        for entry in files {
            let mut file = TsStreamFile::new(&entry.name);
            if !self.is_selected(&file.name) {
                continue;
            }
            let interleaved = interleaved_files.remove(&interleaved_name(&file.name));
            let size = interleaved.as_ref().map_or(entry.size, |file| file.size);
            let end = pass.progress.done.saturating_add(size);
            if is_set(pass.cancel) {
                return Err(BdError::ScanCancelled);
            }
            // Opening a file on a damaged disc can take minutes.
            pass.progress.report(&file.name);
            let interleaved = interleaved.map(|file| file.name);
            let opened = self.open(dir, &mut file, &entry.name, interleaved.as_deref(), sink);
            let (result, is_kept) = match opened {
                Ok(source) => (
                    pass.scan(&mut file, source, playlists),
                    self.options.keep_partial,
                ),
                Err(error) => (Err(error), false),
            };
            if matches!(result, Err(BdError::ScanCancelled)) {
                return Err(BdError::ScanCancelled);
            }
            pass.progress.finish_file(&file.name, end);
            if let Some(watch) = &mut pass.watcher {
                watch(measured::snapshot(&file.name, &*playlists));
            }
            let is_kept = is_kept || result.is_ok();
            sink.absorb(ScanStage::StreamFile, &entry.name, (), result)?;
            if is_kept {
                scanned.insert(file.name.clone(), file);
            }
        }
        Ok(scanned)
    }

    /// Opens the source of `file`: the interleaved file if there is one, since only
    /// that has the dependent view. If it does not open, the plain file at least
    /// has the base view.
    fn open(
        &self,
        dir: &Dir,
        file: &mut TsStreamFile,
        name: &str,
        interleaved: Option<&str>,
        sink: &mut Sink<'_>,
    ) -> Result<Box<dyn ReadSeek + Send>, BdError> {
        if let (Some(ssif), Some(name)) = (&self.layout.ssif, interleaved) {
            let opened = ssif.open(self.fs, name).map(Some).map_err(BdError::Io);
            if let Some(source) = sink.absorb(ScanStage::StreamFile, name, None, opened)? {
                file.interleaved_name = Some(name.to_ascii_uppercase());
                return Ok(source);
            }
        }
        Ok(dir.open(self.fs, name)?)
    }
}

fn is_set(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed))
}

impl Pass<'_> {
    fn scan(
        &mut self,
        file: &mut TsStreamFile,
        source: Box<dyn ReadSeek + Send>,
        playlists: &mut [ScanPlaylist],
    ) -> Result<(), BdError> {
        file.backfill_detail = self.backfills;
        let mut reader = CountingReader {
            source,
            name: file.name.clone(),
            progress: &mut self.progress,
        };
        let never = AtomicBool::new(false);
        file.scan(
            &mut reader,
            playlists,
            self.kind,
            self.cancel.unwrap_or(&never),
            self.watcher.as_deref_mut(),
        )
    }
}

/// How much of a pass is done.
struct Progress<'a> {
    observer: Option<&'a mut dyn FnMut(ScanProgress<'_>)>,
    /// Bytes read, at most `total`.
    done: u64,
    total: u64,
}

impl<'a> Progress<'a> {
    fn new(observer: Option<&'a mut dyn FnMut(ScanProgress<'_>)>, total: u64) -> Self {
        Self {
            observer,
            done: 0,
            total,
        }
    }

    fn report(&mut self, file: &str) {
        if let Some(observe) = &mut self.observer {
            observe(ScanProgress {
                file,
                done: self.done,
                total: self.total,
            });
        }
    }

    fn advance(&mut self, file: &str, bytes: u64) {
        self.done = self.done.saturating_add(bytes).min(self.total);
        self.report(file);
    }

    /// Moves on to `end`, where the next file starts, however much of `file` was
    /// read.
    fn finish_file(&mut self, file: &str, end: u64) {
        self.done = self.done.max(end).min(self.total);
        self.report(file);
    }
}

/// Reports the progress before and after every read. Without the report before it,
/// an observer could not tell which read hangs.
struct CountingReader<'a, 'b, R> {
    source: R,
    /// The file to report.
    name: String,
    progress: &'a mut Progress<'b>,
}

impl<R: Read> Read for CountingReader<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.report(&self.name);
        let count = self.source.read(buf)?;
        self.progress.advance(&self.name, count as u64);
        Ok(count)
    }
}

#[cfg(test)]
mod tests;
