//! Writes HDMV text subtitles in the file format of MKVToolNix: `TextST`, the dialog style
//! segment, the number of dialog presentation segments as a 16-bit integer, and those segments.

use std::fs::File;
use std::io::{BufWriter, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use super::tracks::FrameWriter;
use super::{create_file, with_path};
use crate::error::Error;

const MAGIC: &[u8] = b"TextST";

pub(super) struct TextStWriter<'a> {
    path: &'a Path,
    out: BufWriter<File>,
    /// Where the number of segments is.
    count_pos: u64,
    count: usize,
}

impl<'a> TextStWriter<'a> {
    pub fn create(path: &'a Path, style_segment: &[u8]) -> Result<Self, Error> {
        let mut writer = Self {
            path,
            out: BufWriter::new(create_file(path)?),
            count_pos: (MAGIC.len() + style_segment.len()) as u64,
            count: 0,
        };
        writer.write(MAGIC)?;
        writer.write(style_segment)?;
        // Replaced at the end.
        writer.write(&[0, 0])?;
        Ok(writer)
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.out
            .write_all(data)
            .map_err(|err| with_path(&err, "write", self.path))
    }
}

impl FrameWriter for TextStWriter<'_> {
    fn frame(&mut self, data: &[u8], _timestamp: i64) -> Result<(), Error> {
        self.count += 1;
        self.write(data)
    }

    fn finish(&mut self) -> Result<(), Error> {
        let count = u16::try_from(self.count).map_err(|_| {
            Error::Unsupported(format!(
                "a TextST file with {} subtitles, more than 65535",
                self.count
            ))
        })?;
        let mut patch = || {
            self.out.seek(SeekFrom::Start(self.count_pos))?;
            self.out.write_all(&count.to_be_bytes())?;
            self.out.flush()
        };
        patch().map_err(|err| with_path(&err, "write", self.path))
    }
}
