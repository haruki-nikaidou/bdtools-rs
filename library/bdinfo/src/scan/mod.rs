//! The scan of a disc: from its files to the [`Disc`] that the report shows.
//!
//! [`open_folder`], [`open_iso`] and [`open_fs`] read the disc's metadata and, as
//! the [`ScanMode`] demands, its stream files. Files that cannot be read do not
//! stop a scan; [`ScanReport::errors`] lists them.

pub mod measured;
pub mod metadata;
mod packets;
pub mod progress;
mod shortfall;
mod summary;

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::disc::{DiscOverview, Sink, read_overview};
use crate::error::{BdError, ScanError, ScanStage};
use crate::vfs::{DiscFs, FolderFs, IsoFs};

use metadata::DiscFiles;
use packets::{PacketScan, ScannedStreams};

pub use crate::playlist::chapters::ChapterSummary;
pub use crate::vfs::is_iso_path;
pub use measured::{MeasuredClip, MeasuredPlaylist, MeasuredSnapshot, MeasuredStream};
pub use shortfall::ShortStreamFile;
#[cfg(test)]
pub(crate) use summary::fixtures;
pub use summary::{
    AngleTotals, ClipStreamTally, ClipSummary, Disc, HIDDEN_STREAMS_NOTE, PlaylistSummary,
    StreamSummary,
};

/// How much of a disc is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanMode {
    /// Playlists and clip information only. Streams have their format and language,
    /// but no codec detail and no rates.
    Metadata,
    /// Also the start of the stream files, for the codec detail.
    Codecs,
    /// All of the stream files, to measure them as well.
    Full,
}

impl ScanMode {
    const fn scans_packets(self) -> bool {
        matches!(self, Self::Codecs | Self::Full)
    }

    const fn measures_bitrate(self) -> bool {
        matches!(self, Self::Full)
    }
}

/// Switches of a scan. Start from the default and change fields.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanOptions {
    /// Whether to use what was read of a stream file before it failed. Otherwise
    /// the disc looks as if the file had not been read, except that the bytes and
    /// rates that playlists have counted remain. On by default.
    pub keep_partial: bool,
    /// Whether [`ScanMode::Full`] leaves out the quick pass over the start of the
    /// stream files. The result is the same, except for files that fail while
    /// `keep_partial` is off: their streams have no codec detail. Of use when an
    /// earlier scan has already shown that detail. Off by default.
    pub skip_quick_pass: bool,
    /// Whether the disc is encrypted, if an earlier scan has found out. This saves
    /// examining the two largest stream files. `None` by default.
    pub aacs_encrypted: Option<bool>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            keep_partial: true,
            skip_quick_pass: false,
            aacs_encrypted: None,
        }
    }
}

/// How far the reading of the stream files is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanProgress<'a> {
    /// The stream file that is being read, in upper case. An interleaved file goes
    /// by the name of the plain one.
    pub file: &'a str,
    /// Bytes done. Never decreases and ends at `total`; jumps to the end of a file
    /// of which not everything is read.
    pub done: u64,
    /// Bytes of all files to read.
    pub total: u64,
}

/// Who watches a scan and who can stop it.
pub struct ScanObservers<'a> {
    progress: Option<&'a mut dyn FnMut(ScanProgress<'_>)>,
    measured: Option<&'a mut dyn FnMut(MeasuredSnapshot)>,
    cancel: Option<&'a AtomicBool>,
}

impl<'a> ScanObservers<'a> {
    /// Nobody.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            progress: None,
            measured: None,
            cancel: None,
        }
    }

    /// Reports to `progress` and stops when `cancel` is set.
    ///
    /// `progress` is called before a file is opened, before and after every read
    /// and at the end of every file, on the thread that scans. Of the two passes of
    /// [`ScanMode::Full`] only the full one is reported.
    ///
    /// `cancel` is polled before every read. The scan then fails with
    /// [`BdError::ScanCancelled`]. [`ScanMode::Metadata`] ignores it.
    #[must_use]
    pub fn new(progress: &'a mut dyn FnMut(ScanProgress<'_>), cancel: &'a AtomicBool) -> Self {
        Self {
            progress: Some(progress),
            measured: None,
            cancel: Some(cancel),
        }
    }

    /// Also hands the counts so far to `measured`, after every chunk that the full
    /// pass reads and at the end of every file. Only the latter have the final
    /// rates.
    #[must_use]
    pub fn with_measured(mut self, measured: &'a mut dyn FnMut(MeasuredSnapshot)) -> Self {
        self.measured = Some(measured);
        self
    }
}

impl fmt::Debug for ScanObservers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_cancelled = self
            .cancel
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed));
        f.debug_struct("ScanObservers")
            .field("progress", &self.progress.is_some())
            .field("measured", &self.measured.is_some())
            .field("cancelled", &is_cancelled)
            .finish_non_exhaustive()
    }
}

/// A scanned disc and what could not be read of it.
#[derive(Debug)]
pub struct ScanReport {
    /// The disc, without what the failures made unreadable.
    pub disc: Disc,
    /// The failures in the order in which they occurred, those of the file system
    /// or image last.
    pub errors: Vec<ScanError>,
}

/// Scans the disc in a folder. `path` is the disc root, its `BDMV` directory or a
/// directory in that.
///
/// The other parameters are those of [`open_fs`].
///
/// # Errors
///
/// As [`open_fs`].
pub fn open_folder(
    path: &Path,
    mode: ScanMode,
    options: ScanOptions,
    scan_files: Option<&BTreeSet<String>>,
    observers: ScanObservers<'_>,
) -> Result<ScanReport, BdError> {
    let folder = FolderFs::open(path)?;
    open_backend(&folder, mode, options, scan_files, observers)
}

/// Scans the disc in an `.iso` image.
///
/// The other parameters are those of [`open_fs`].
///
/// # Errors
///
/// As [`open_fs`], and when the file is no readable UDF image.
pub fn open_iso(
    path: &Path,
    mode: ScanMode,
    options: ScanOptions,
    scan_files: Option<&BTreeSet<String>>,
    observers: ScanObservers<'_>,
) -> Result<ScanReport, BdError> {
    let image = IsoFs::open(path)?;
    open_backend(&image, mode, options, scan_files, observers)
}

fn open_backend(
    fs: &dyn DiscFs,
    mode: ScanMode,
    options: ScanOptions,
    scan_files: Option<&BTreeSet<String>>,
    observers: ScanObservers<'_>,
) -> Result<ScanReport, BdError> {
    let mut report = open_fs(fs, mode, options, scan_files, observers)?;
    report.errors.extend(fs.take_errors());
    Ok(report)
}

/// Scans the disc in `fs`. The failures that `fs` itself has recorded stay there.
///
/// `scan_files` limits the reading of stream files to those names, which must be
/// in upper case (`00000.M2TS`). The others are not measured.
///
/// # Errors
///
/// [`BdError::StructureNotFound`] when the directories of a disc are missing,
/// [`BdError::Io`] when they cannot be searched, and [`BdError::ScanCancelled`].
/// All other failures are recorded in the report.
pub fn open_fs(
    fs: &dyn DiscFs,
    mode: ScanMode,
    options: ScanOptions,
    scan_files: Option<&BTreeSet<String>>,
    observers: ScanObservers<'_>,
) -> Result<ScanReport, BdError> {
    let mut errors = Vec::new();
    let mut sink = Sink::resilient(&mut errors);
    let disc = scan_disc(fs, mode, options, scan_files, observers, &mut sink)?;
    Ok(ScanReport { disc, errors })
}

fn scan_disc(
    fs: &dyn DiscFs,
    mode: ScanMode,
    options: ScanOptions,
    scan_files: Option<&BTreeSet<String>>,
    observers: ScanObservers<'_>,
    sink: &mut Sink<'_>,
) -> Result<Disc, BdError> {
    let DiscOverview {
        volume_label,
        disc_title,
        size,
        interleaved_size,
        is_3d,
        is_uhd,
        is_aacs_encrypted,
        is_bd_plus,
        is_bd_java,
        is_dbox,
        is_psp,
        layout,
        backups,
    } = read_overview(fs, options.aacs_encrypted, sink)?;
    let files = DiscFiles::read(fs, &layout, &backups, sink)?;
    let mut scanned = metadata::read_playlists(fs, &layout.playlist, &backups.playlist, sink)?;

    let streams = if mode.scans_packets() {
        let scan = PacketScan {
            fs,
            layout: &layout,
            files: &files,
            selection: scan_files,
            options,
        };
        scan.run(&mut scanned, mode, observers, sink)?
    } else {
        ScannedStreams::default()
    };

    let mut playlists = Vec::with_capacity(scanned.len());
    let mut is_50hz = false;
    for playlist in &scanned {
        let summary = summary::summarize(playlist, &files, &streams).map(Some);
        let summary = sink.absorb(ScanStage::Playlist, &playlist.name, None, summary)?;
        if let Some((summary, has_50hz_video)) = summary {
            is_50hz |= has_50hz_video;
            playlists.push(summary);
        }
    }
    Ok(Disc {
        volume_label,
        disc_title,
        size,
        interleaved_size,
        is_3d,
        is_50hz,
        is_uhd,
        is_aacs_encrypted,
        is_bd_plus,
        is_bd_java,
        is_dbox,
        is_psp,
        playlists,
    })
}

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
