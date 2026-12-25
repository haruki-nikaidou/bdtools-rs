//! The version of `index.bdmv`, which tells an Ultra HD disc from others.

use super::Sink;
use super::layout::{Backups, Dir};
use crate::bytes::read_ascii;
use crate::error::{BdError, ScanStage};
use crate::vfs::DiscFs;

const INDEX_NAME: &str = "index.bdmv";

/// Whether the data starts like an index of any version.
fn has_index_tag(index: &[u8]) -> bool {
    index.starts_with(b"INDX")
}

/// The type indicator with the version, `None` when the data is too short.
fn version(index: &[u8]) -> Option<String> {
    read_ascii(index, 0, 8)
}

fn is_uhd(index: &[u8]) -> bool {
    index.starts_with(b"INDX0300")
}

/// Whether the disc is an Ultra HD disc.
///
/// The copy of the index in `BACKUP` decides when the index cannot be read or is
/// none. Either is recorded. A disc without an index is not UHD.
pub(super) fn read_uhd_flag(
    fs: &dyn DiscFs,
    bdmv: &Dir,
    backups: &Backups,
    sink: &mut Sink<'_>,
) -> Result<bool, BdError> {
    const STAGE: ScanStage = ScanStage::Discovery;

    let read_backup = || {
        backups
            .index
            .recover(fs, INDEX_NAME, |_, data| Ok(Some(data.to_vec())))
    };
    let primary = read_index(fs, bdmv);
    let index = sink.absorb_with_backup(STAGE, INDEX_NAME, None, primary, read_backup)?;
    let Some(index) = index else {
        return Ok(false);
    };
    if has_index_tag(&index) {
        return Ok(is_uhd(&index));
    }
    let reason = BdError::UnknownFileType(version(&index).unwrap_or_default());
    sink.record(STAGE, INDEX_NAME, reason);
    Ok(match read_backup() {
        Some(Ok(Some(index))) => is_uhd(&index),
        _ => false,
    })
}

fn read_index(fs: &dyn DiscFs, bdmv: &Dir) -> Result<Option<Vec<u8>>, BdError> {
    let files = bdmv.files(fs)?;
    let index = files
        .iter()
        .find(|file| file.name.eq_ignore_ascii_case(INDEX_NAME));
    index.map(|index| bdmv.read(fs, &index.name)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_0300_is_uhd() {
        assert!(is_uhd(b"INDX0300\x00\x01\x02\x03"));
        assert!(is_uhd(b"INDX0300"));
        assert!(!is_uhd(b"INDX0200\x00\x00"));
        assert!(!is_uhd(b"INDX030"));
        assert!(!is_uhd(b""));
    }

    #[test]
    fn version_needs_eight_bytes() {
        assert_eq!(version(b"INDX0300\x00\x01").as_deref(), Some("INDX0300"));
        assert_eq!(version(b"INDX0200\x00\x00").as_deref(), Some("INDX0200"));
        assert_eq!(version(b"INDX030"), None);
        assert_eq!(version(b""), None);
    }

    #[test]
    fn the_tag_does_not_depend_on_the_version() {
        for index in [&b"INDX0200"[..], b"INDX0300", b"INDX9999", b"INDX"] {
            assert!(has_index_tag(index));
        }
        for other in [&b"XXXXjunk"[..], b"IND", b""] {
            assert!(!has_index_tag(other));
        }
    }
}
