//! What a disc is, apart from what its playlists play.
//!
//! [`DiscStructure`] gives access to the playlists, clips and descriptive
//! metadata of a disc for remuxing. The rest of this module is the first part of
//! a disc scan.

mod index;
mod layout;
mod meta;
mod protection;
mod structure;

pub use structure::{CoverImage, DiscStructure};

use layout::{Backups, Dir, Layout};

use crate::error::{BdError, ScanError, ScanStage};
use crate::vfs::DiscFs;

/// What a scan does with a failure that leaves the rest of the disc readable.
pub(crate) struct Sink<'a> {
    /// Where failures are recorded. `None` makes the first one end the scan.
    errors: Option<&'a mut Vec<ScanError>>,
}

impl<'a> Sink<'a> {
    /// A sink that ends the scan with the first failure.
    #[allow(
        dead_code,
        reason = "called by the playlist scan, which does not exist yet"
    )]
    pub(crate) fn strict() -> Self {
        Self { errors: None }
    }

    /// A sink that records failures in `errors` and lets the scan go on.
    #[allow(
        dead_code,
        reason = "called by the playlist scan, which does not exist yet"
    )]
    pub(crate) fn resilient(errors: &'a mut Vec<ScanError>) -> Self {
        Self {
            errors: Some(errors),
        }
    }

    pub(crate) fn is_resilient(&self) -> bool {
        self.errors.is_some()
    }

    /// Replaces a failure by `fallback` after recording it, or returns it when the
    /// sink is strict.
    pub(crate) fn absorb<T>(
        &mut self,
        stage: ScanStage,
        file: &str,
        fallback: T,
        result: Result<T, BdError>,
    ) -> Result<T, BdError> {
        match result {
            Err(reason) if self.is_resilient() => {
                self.record(stage, file, reason);
                Ok(fallback)
            }
            result => result,
        }
    }

    /// Like [`absorb`](Self::absorb), but prefers what `backup` yields over the
    /// fallback. The failure of the primary file is recorded either way, one of
    /// the backup is not. A strict sink does not look at the backup.
    pub(crate) fn absorb_with_backup<T>(
        &mut self,
        stage: ScanStage,
        file: &str,
        fallback: T,
        primary: Result<T, BdError>,
        backup: impl FnOnce() -> Option<Result<T, BdError>>,
    ) -> Result<T, BdError> {
        let recovered = match &primary {
            Err(_) if self.is_resilient() => backup(),
            _ => None,
        };
        let fallback = match recovered {
            Some(Ok(value)) => value,
            _ => fallback,
        };
        self.absorb(stage, file, fallback, primary)
    }

    /// Records a defect that does not cost any data. A strict sink ignores it.
    pub(crate) fn record(&mut self, stage: ScanStage, file: &str, reason: BdError) {
        if let Some(errors) = &mut self.errors {
            errors.push(ScanError {
                file: file.to_owned(),
                stage,
                reason,
            });
        }
    }
}

/// The findings of a scan that do not depend on playlists, and what the rest of
/// the scan needs to go on.
#[allow(
    dead_code,
    reason = "read by the playlist scan, which does not exist yet"
)]
#[derive(Debug)]
pub(crate) struct DiscOverview {
    pub(crate) volume_label: String,
    pub(crate) disc_title: Option<String>,
    /// Bytes of all files but the interleaved ones.
    pub(crate) size: u64,
    /// Bytes of the interleaved files.
    pub(crate) interleaved_size: u64,
    pub(crate) is_3d: bool,
    pub(crate) is_uhd: bool,
    pub(crate) is_aacs_encrypted: bool,
    pub(crate) is_bd_plus: bool,
    pub(crate) is_bd_java: bool,
    pub(crate) is_dbox: bool,
    pub(crate) is_psp: bool,
    pub(crate) layout: Layout,
    pub(crate) backups: Backups,
}

/// Reads everything about a disc that comes before its clips and playlists.
///
/// A given `is_aacs_encrypted` is taken as it is instead of examining the largest
/// stream files. The order of the reads decides the order of the recorded
/// failures, which the report shows.
#[allow(
    dead_code,
    reason = "called by the playlist scan, which does not exist yet"
)]
pub(crate) fn read_overview(
    fs: &dyn DiscFs,
    is_aacs_encrypted: Option<bool>,
    sink: &mut Sink<'_>,
) -> Result<DiscOverview, BdError> {
    const STAGE: ScanStage = ScanStage::Discovery;

    let layout = Layout::resolve(fs)?;
    let backups = Backups::find(fs, &layout.bdmv, sink);
    let root = Dir::root();
    let label = fs.volume_label();

    let (size, interleaved_size) = sink.absorb(STAGE, &label, (0, 0), root.total_size(fs))?;
    let is_uhd = index::read_uhd_flag(fs, &layout.bdmv, &backups, sink)?;
    let is_aacs_encrypted = is_aacs_encrypted
        .unwrap_or_else(|| protection::is_aacs_encrypted(fs, layout.stream.as_ref()));
    let is_bd_plus = sink.absorb(STAGE, &label, false, protection::has_bd_plus(fs))?;

    let is_bd_java = holds_file(fs, layout.bdjo.as_ref(), |_| true, sink)?;
    let is_psp = holds_file(fs, layout.snp.as_ref(), is_psp_content, sink)?;
    let film_index = root.has_file(fs, |name| name.eq_ignore_ascii_case("FilmIndex.xml"));
    let is_dbox = sink.absorb(STAGE, &label, false, film_index)?;
    let is_3d = holds_file(fs, layout.ssif.as_ref(), |_| true, sink)?;
    let disc_title = match &layout.meta {
        Some(meta) => sink.absorb(STAGE, meta.name(), None, meta::read_disc_title(fs, meta))?,
        None => None,
    };

    Ok(DiscOverview {
        volume_label: label,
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
    })
}

/// Whether a directory exists and holds a file whose name matches.
fn holds_file(
    fs: &dyn DiscFs,
    dir: Option<&Dir>,
    is_match: impl Fn(&str) -> bool,
    sink: &mut Sink<'_>,
) -> Result<bool, BdError> {
    match dir {
        Some(dir) => {
            let found = dir.has_file(fs, is_match);
            sink.absorb(ScanStage::Discovery, dir.name(), false, found)
        }
        None => Ok(false),
    }
}

fn is_psp_content(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("mnv"))
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
