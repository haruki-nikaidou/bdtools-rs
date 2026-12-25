//! The error type shared by the whole library.

/// Everything that can go wrong inside the library.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The operating system or the underlying reader or writer failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A Blu-ray disc structure could not be read.
    #[error(transparent)]
    Disc(#[from] bdinfo::error::BdError),
    /// The bytes at `pos` are not valid EBML.
    #[error("invalid EBML data at byte {pos}: {msg}")]
    Ebml { pos: u64, msg: String },
    /// The EBML is well-formed but is not a usable Matroska file.
    #[error("invalid Matroska file: {0}")]
    Matroska(String),
    /// The input is valid but uses something this library does not handle.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The caller passed an invalid value.
    #[error("{0}")]
    Invalid(String),
    /// An FFmpeg library call failed.
    #[error("FFmpeg: {0}")]
    Av(String),
    /// A track could not be encoded to its end.
    #[error("encoding failed: {0}")]
    Encode(String),
    /// The caller cancelled the operation.
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    /// Moves the position of an [`Error::Ebml`] by `base`, for errors that were found while
    /// reading a part of a file that starts at `base`.
    pub(crate) fn offset_by(self, base: u64) -> Self {
        match self {
            Self::Ebml { pos, msg } => Self::Ebml {
                pos: pos + base,
                msg,
            },
            other => other,
        }
    }
}
