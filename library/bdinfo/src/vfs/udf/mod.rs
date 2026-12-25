//! Reading the UDF 2.50 file system of a Blu-ray image.
//!
//! The format is specified by ECMA-167 (3rd edition) and, on top of it, OSTA UDF
//! 2.50; section numbers in this module refer to ECMA-167 unless they name UDF.
//! All its numbers are little-endian.
//!
//! Images may be damaged or hostile. A structure that does not parse is `None`,
//! and everything a structure can make the reader repeat is capped.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::folder::open_sequential;
use super::{DiscFs, Entry, ReadSeek, not_found};
use crate::error::{BdError, ScanError};

mod cs0;
mod descriptor;
mod fid;
mod icb;
mod reader;
mod tag;
mod tree;

#[cfg(test)]
mod testing;

use reader::{Content, InlineReader, Limits, RunReader};
use tree::{Tree, Volume};

/// A source of independent readers over the same image.
pub trait IsoReader: std::fmt::Debug + Send + Sync {
    /// Opens a reader with a cursor of its own.
    fn open(&self) -> io::Result<Box<dyn ReadSeek + Send>>;
}

/// An image in a file.
#[derive(Debug)]
struct IsoFile(PathBuf);

impl IsoReader for IsoFile {
    fn open(&self) -> io::Result<Box<dyn ReadSeek + Send>> {
        Ok(Box::new(open_sequential(&self.0)?))
    }
}

/// A disc image.
///
/// The directories are read once, when the image is opened, and a failure to do so
/// is an error. File data that cannot be read later on is returned as zeros; the
/// first such place of every opened file is reported by
/// [`take_errors`](DiscFs::take_errors) as `<name> @ byte <position>`.
#[derive(Debug)]
pub struct IsoFs {
    image: Box<dyn IsoReader>,
    label: String,
    tree: Tree,
    errors: Arc<Mutex<Vec<ScanError>>>,
}

impl IsoFs {
    /// Opens the image file at `path`.
    pub fn open(path: &Path) -> Result<Self, BdError> {
        Self::open_reader(Box::new(IsoFile(path.to_path_buf())))
    }

    /// Opens an image that does not have to be a file. Fails with
    /// [`BdError::StructureNotFound`] when it holds no UDF volume; whether the
    /// volume is a Blu-ray disc is not checked.
    pub fn open_reader(factory: Box<dyn IsoReader>) -> Result<Self, BdError> {
        let mut image = factory.open()?;
        let mut volume = Volume::open(&mut *image, Limits::DEFAULT)?;
        let tree = Tree::read(&mut volume)?;
        Ok(Self {
            label: volume.label,
            tree,
            image: factory,
            errors: Arc::default(),
        })
    }
}

/// Reads the label of a volume without reading its directories.
#[cfg(any(windows, test))]
pub(super) fn read_label(factory: &dyn IsoReader) -> Result<String, BdError> {
    let mut image = factory.open()?;
    Ok(Volume::open(&mut *image, Limits::DEFAULT)?.label)
}

impl DiscFs for IsoFs {
    fn volume_label(&self) -> String {
        self.label.clone()
    }

    fn list(&self, dir: &[&str]) -> io::Result<Vec<Entry>> {
        let children = self.tree.directory(dir).into_iter().flatten();
        Ok(children
            .map(|(name, body)| Entry {
                name: name.to_owned(),
                is_dir: body.is_none(),
                size: body.map_or(0, |body| body.length),
            })
            .collect())
    }

    fn open(&self, path: &[&str]) -> io::Result<Box<dyn ReadSeek + Send>> {
        let (name, body) = self.tree.file(path).ok_or_else(|| not_found(path))?;
        Ok(match &body.content {
            Content::Embedded(data) => Box::new(InlineReader::new(Arc::clone(data), body.length)),
            Content::Runs(runs) => Box::new(RunReader::new(
                name.to_owned(),
                self.image.open()?,
                Arc::clone(runs),
                body.length,
                Arc::clone(&self.errors),
            )),
        })
    }

    fn take_errors(&self) -> Vec<ScanError> {
        std::mem::take(&mut *self.errors.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[cfg(test)]
mod tests;
