//! Error types shared by the parsers, the disc readers and the scan.
//!
//! The `Display` strings are user-visible: they appear in the report's warning
//! section and on the command line, so their wording is a contract.

use std::io;

/// A failure while reading a disc or parsing one of its files.
#[derive(Debug, thiserror::Error)]
pub enum BdError {
    /// The file does not start with a type indicator its parser accepts.
    /// Carries the indicator that was found.
    #[error("unknown file type: {0}")]
    UnknownFileType(String),
    /// A field lies past the end of the data.
    #[error("unexpected end of input")]
    UnexpectedEof,
    /// The path holds no `BDMV` directory with `CLIPINF` and `PLAYLIST`.
    #[error("unable to locate BD structure")]
    StructureNotFound,
    /// A playlist names a clip whose `*.clpi` file is not on the disc.
    #[error("referenced missing clip file: {0}")]
    MissingClipFile(String),
    /// Reading from the disc failed.
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    /// A metadata file declares more data than is buffered in memory. UDF lets a
    /// file claim any length without storing it, so the declared size is not
    /// trusted.
    #[error("metadata file too large: {file} exceeds {limit} bytes")]
    MetadataTooLarge {
        /// Name of the file on the disc.
        file: String,
        /// The largest accepted size in bytes.
        limit: u64,
    },
    /// The caller's cancel flag was raised. This ends the whole scan and is never
    /// recorded as a [`ScanError`].
    #[error("scan cancelled")]
    ScanCancelled,
}

/// The part of a scan in which a file failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStage {
    /// Listing directories and reading disc-level metadata.
    Discovery,
    /// Parsing a `*.clpi` file.
    ClipInfo,
    /// Parsing a `*.mpls` file or resolving its clips.
    Playlist,
    /// Demuxing a `*.m2ts` file.
    StreamFile,
    /// Reading sectors of an `.iso` image.
    SectorRead,
}

impl ScanStage {
    /// The name of the stage in error messages.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::ClipInfo => "clipinfo",
            Self::Playlist => "playlist",
            Self::StreamFile => "stream",
            Self::SectorRead => "sector",
        }
    }
}

/// A failure confined to one file; the scan went on without that file's data.
#[derive(Debug, thiserror::Error)]
#[error("{} {file}: {reason}", .stage.label())]
pub struct ScanError {
    /// Name of the file or directory on the disc.
    pub file: String,
    /// Where in the scan it failed.
    pub stage: ScanStage,
    /// Why it failed.
    pub reason: BdError,
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn display_renders_each_variant() {
        let denied = io::Error::new(io::ErrorKind::PermissionDenied, "denied");
        let cases = [
            (
                BdError::UnknownFileType("MPLSXXXX".to_owned()),
                "unknown file type: MPLSXXXX",
            ),
            (BdError::UnexpectedEof, "unexpected end of input"),
            (BdError::StructureNotFound, "unable to locate BD structure"),
            (
                BdError::MissingClipFile("00000.CLPI".to_owned()),
                "referenced missing clip file: 00000.CLPI",
            ),
            (BdError::Io(denied), "io error: denied"),
            (
                BdError::MetadataTooLarge {
                    file: "00000.MPLS".to_owned(),
                    limit: 67_108_864,
                },
                "metadata file too large: 00000.MPLS exceeds 67108864 bytes",
            ),
            (BdError::ScanCancelled, "scan cancelled"),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn io_errors_convert_and_stay_reachable_as_source() {
        let error: BdError = io::Error::new(io::ErrorKind::NotFound, "nope").into();
        assert!(matches!(&error, BdError::Io(inner) if inner.kind() == io::ErrorKind::NotFound));
        assert_eq!(error.to_string(), "io error: nope");
        assert_eq!(
            error.source().expect("wrapped io error").to_string(),
            "nope"
        );
    }

    #[test]
    fn scan_stage_labels_every_variant() {
        assert_eq!(ScanStage::Discovery.label(), "discovery");
        assert_eq!(ScanStage::ClipInfo.label(), "clipinfo");
        assert_eq!(ScanStage::Playlist.label(), "playlist");
        assert_eq!(ScanStage::StreamFile.label(), "stream");
        assert_eq!(ScanStage::SectorRead.label(), "sector");
    }

    #[test]
    fn scan_error_displays_stage_file_and_reason() {
        let error = ScanError {
            file: "00001.CLPI".to_owned(),
            stage: ScanStage::ClipInfo,
            reason: BdError::UnexpectedEof,
        };
        assert_eq!(
            error.to_string(),
            "clipinfo 00001.CLPI: unexpected end of input"
        );
    }
}
