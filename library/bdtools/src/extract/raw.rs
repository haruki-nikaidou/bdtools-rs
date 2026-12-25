//! Writes the frames of a track without a container.

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::Path;

use super::tracks::FrameWriter;
use super::{create_file, with_path};
use crate::error::Error;

/// Writes frames back to back, for `--fullraw` behind the CodecPrivate.
pub(super) struct RawWriter<'a> {
    path: &'a Path,
    out: BufWriter<File>,
}

impl<'a> RawWriter<'a> {
    pub fn create(path: &'a Path, start: &[u8]) -> Result<Self, Error> {
        let mut writer = Self {
            path,
            out: BufWriter::new(create_file(path)?),
        };
        writer.write(start)?;
        Ok(writer)
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.out
            .write_all(data)
            .map_err(|err| with_path(&err, "write", self.path))
    }
}

impl FrameWriter for RawWriter<'_> {
    fn frame(&mut self, data: &[u8], _timestamp: i64) -> Result<(), Error> {
        self.write(data)
    }

    fn finish(&mut self) -> Result<(), Error> {
        self.out
            .flush()
            .map_err(|err| with_path(&err, "write", self.path))
    }
}
