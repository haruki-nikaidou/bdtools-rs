//! Reading the UDF 2.50 file system of a Blu-ray image.
//!
//! The format is specified by ECMA-167 (3rd edition) and, on top of it, OSTA UDF
//! 2.50; section numbers in this module refer to ECMA-167 unless they name UDF.
//! All its numbers are little-endian.
//!
//! Images may be damaged or hostile. A structure that does not parse is `None`,
//! and everything a structure can make the reader repeat is capped.

use std::io;

use super::ReadSeek;

mod cs0;
mod descriptor;
mod fid;
mod icb;
mod reader;
mod tag;

#[cfg(test)]
mod testing;

/// A source of independent readers over the same image.
pub trait IsoReader: std::fmt::Debug + Send + Sync {
    /// Opens a reader with a cursor of its own.
    fn open(&self) -> io::Result<Box<dyn ReadSeek + Send>>;
}
