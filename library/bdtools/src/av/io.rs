//! Opening inputs from paths and readers.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use bdinfo::vfs::ReadSeek;
use ffmpeg_next::format::context::{Input, StreamIo};
use ffmpeg_next::{Dictionary, format};

use super::ffi;
use crate::error::Error;

/// An option of [`open`] that FFmpeg does not have: the part of the input, in percent, that may be
/// read to find the stream parameters. It sets `probesize`, which never goes below 10 MiB.
pub const PROBE_RANGE_PERCENTAGE: &str = "probe_range_percentage";

const DEFAULT_PROBE_RANGE_PERCENTAGE: f64 = 0.3;
const MIN_PROBE_SIZE: u64 = 10 << 20;

/// Where the bytes of an input come from.
pub enum AvInput {
    Path(PathBuf),
    /// The reader is read from its start, wherever it is. The name helps to detect the format.
    Reader {
        reader: Box<dyn ReadSeek + Send>,
        name: String,
    },
}

/// Opens an input and reads its stream parameters.
///
/// `format` is the name of a demuxer; without it the format is detected. `options` are options of
/// libavformat or of the demuxer, or [`PROBE_RANGE_PERCENTAGE`]. They win over the ones that are
/// always set. FFmpeg ignores options it does not know.
pub fn open(
    input: AvInput,
    format: Option<&str>,
    options: &[(&str, String)],
) -> Result<Input, Error> {
    let (mut reader, name): (Box<dyn ReadSeek + Send>, _) = match input {
        AvInput::Path(path) => {
            if let (None, Some(url)) = (format, file_url(&path)) {
                let size = std::fs::metadata(&path)?.len();
                let options = open_options(size, options)?;
                return Ok(format::input_with_dictionary(&url, options)?);
            }
            let name = path.to_string_lossy().into_owned();
            (Box::new(File::open(path)?), name)
        }
        AvInput::Reader { reader, name } => (reader, name),
    };
    let size = reader.seek(SeekFrom::End(0))?;
    reader.rewind()?;
    let options = open_options(size, options)?;
    let io = StreamIo::from_read_seek(reader)?;
    match format {
        Some(format) => ffi::open_input_forced(io, format, options),
        None => Ok(format::input_from_stream(io, Some(&name), Some(options))?),
    }
}

/// The path as a URL, so that FFmpeg does not take the part before a colon for a protocol. `None`
/// when the path is not UTF-8.
fn file_url(path: &Path) -> Option<String> {
    path.to_str().map(|path| format!("file:{path}"))
}

fn open_options(size: u64, options: &[(&str, String)]) -> Result<Dictionary<'static>, Error> {
    let mut percentage = DEFAULT_PROBE_RANGE_PERCENTAGE;
    for (key, value) in options {
        // The dictionary panics on these.
        if key.contains('\0') || value.contains('\0') {
            return Err(Error::Invalid(format!("NUL character in option {key:?}")));
        }
        if *key == PROBE_RANGE_PERCENTAGE {
            percentage = parse_percentage(value)?;
        }
    }
    let mut dictionary = Dictionary::new();
    dictionary.set("analyzeduration", "10000000");
    dictionary.set("probesize", &probe_size(size, percentage).to_string());
    // Only the mpegts demuxer has this option.
    dictionary.set("scan_all_pmts", "1");
    for (key, value) in options {
        if *key != PROBE_RANGE_PERCENTAGE {
            dictionary.set(key, value);
        }
    }
    Ok(dictionary)
}

fn parse_percentage(value: &str) -> Result<f64, Error> {
    value
        .parse()
        .ok()
        .filter(|percentage| (0.0..=100.0).contains(percentage))
        .ok_or_else(|| Error::Invalid(format!("invalid probe range percentage '{value}'")))
}

fn probe_size(size: u64, percentage: f64) -> u64 {
    let part = (size as f64 * percentage / 100.0) as u64;
    part.clamp(MIN_PROBE_SIZE, i64::MAX as u64)
}

/// Several files, or other readers, read as one.
pub struct ConcatReader<R = File> {
    parts: Vec<Part<R>>,
    pos: u64,
    /// The part whose own position belongs to `pos`. `None` when the part must be moved first.
    aligned: Option<usize>,
}

struct Part<R> {
    reader: R,
    /// The range of the part in the whole.
    start: u64,
    end: u64,
}

impl ConcatReader {
    /// Opens all files. They stay open as long as the reader lives.
    pub fn open(paths: &[PathBuf]) -> io::Result<Self> {
        Self::new(paths.iter().map(File::open).collect::<io::Result<_>>()?)
    }
}

impl<R: Read + Seek> ConcatReader<R> {
    /// Joins whole readers, wherever they are. Their sizes must not change afterwards.
    pub fn new(readers: Vec<R>) -> io::Result<Self> {
        let mut parts = Vec::with_capacity(readers.len());
        let mut start = 0;
        for mut reader in readers {
            let end = start + reader.seek(SeekFrom::End(0))?;
            parts.push(Part { reader, start, end });
            start = end;
        }
        Ok(Self {
            parts,
            pos: 0,
            aligned: None,
        })
    }

    fn len(&self) -> u64 {
        self.parts.last().map_or(0, |part| part.end)
    }
}

impl<R: Read + Seek> Read for ConcatReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Empty parts end where they start and are never found.
        let index = self.parts.partition_point(|part| part.end <= self.pos);
        let Some(part) = self.parts.get_mut(index) else {
            return Ok(0);
        };
        if buf.is_empty() {
            return Ok(0);
        }
        // A failing read may leave the part anywhere.
        if self.aligned.take() != Some(index) {
            part.reader.seek(SeekFrom::Start(self.pos - part.start))?;
        }
        let rest = usize::try_from(part.end - self.pos).unwrap_or(usize::MAX);
        let len = buf.len().min(rest);
        let count = part.reader.read(&mut buf[..len])?;
        if count == 0 {
            return Err(io::Error::new(
                ErrorKind::UnexpectedEof,
                "a file became shorter while it was read",
            ));
        }
        self.pos += count as u64;
        self.aligned = Some(index);
        Ok(count)
    }
}

impl<R: Read + Seek> Seek for ConcatReader<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(offset) => self.pos.checked_add_signed(offset),
            SeekFrom::End(offset) => self.len().checked_add_signed(offset),
        }
        .ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "seek to a negative or too large position",
            )
        })?;
        if pos != self.pos {
            self.pos = pos;
            self.aligned = None;
        }
        Ok(pos)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// Returns at most two bytes per call, so that reads end inside and at the end of parts.
    struct Slow(Cursor<&'static [u8]>);

    impl Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = buf.len().min(2);
            self.0.read(&mut buf[..len])
        }
    }

    impl Seek for Slow {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    fn concat(parts: &[&'static [u8]]) -> ConcatReader<Slow> {
        let readers = parts.iter().map(|part| {
            let mut cursor = Cursor::new(*part);
            // The position of a part when it is handed over must not matter.
            cursor.set_position(1);
            Slow(cursor)
        });
        ConcatReader::new(readers.collect()).unwrap()
    }

    #[test]
    fn parts_are_read_in_order() {
        let mut reader = concat(&[b"", b"abc", b"", b"", b"defgh", b"i", b""]);
        let mut all = String::new();
        reader.read_to_string(&mut all).unwrap();
        assert_eq!(all, "abcdefghi");
        assert_eq!(reader.read(&mut [0; 4]).unwrap(), 0);
        assert_eq!(reader.stream_position().unwrap(), 9);
    }

    #[test]
    fn every_range_can_be_read_after_a_seek() {
        let whole = b"abcdefghi";
        let mut reader = concat(&[b"abc", b"", b"defgh", b"i"]);
        // Backwards too, so that parts are visited again after they were read to their end.
        for start in (0..=whole.len()).chain((0..whole.len()).rev()) {
            for end in start..=whole.len() {
                let mut buf = vec![0; end - start];
                assert_eq!(
                    reader.seek(SeekFrom::Start(start as u64)).unwrap(),
                    start as u64
                );
                reader.read_exact(&mut buf).unwrap();
                assert_eq!(buf, whole[start..end]);
                assert_eq!(reader.stream_position().unwrap(), end as u64);
            }
        }
    }

    #[test]
    fn seeks_are_relative_to_the_whole() {
        let mut reader = concat(&[b"abc", b"defgh"]);
        let mut byte = [0];
        assert_eq!(reader.seek(SeekFrom::End(-6)).unwrap(), 2);
        reader.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"c");
        assert_eq!(reader.seek(SeekFrom::Current(2)).unwrap(), 5);
        reader.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"f");

        let err = reader.seek(SeekFrom::Current(-7)).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert_eq!(reader.stream_position().unwrap(), 6);

        assert_eq!(reader.seek(SeekFrom::End(10)).unwrap(), 18);
        assert_eq!(reader.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn a_reader_without_parts_is_empty() {
        let mut reader = concat(&[]);
        assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 0);
        assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    }

    fn option(size: u64, options: &[(&str, String)], key: &str) -> Option<String> {
        let options = open_options(size, options).unwrap();
        options.get(key).map(str::to_owned)
    }

    #[test]
    fn the_probe_size_follows_the_input_size() {
        let percentage = [(PROBE_RANGE_PERCENTAGE, "2.5".to_owned())];
        let gib = 1 << 30;
        let probe_size = |size, options| option(size, options, "probesize").unwrap();
        assert_eq!(probe_size(gib, &[]), "10485760");
        assert_eq!(probe_size(100 * gib, &[]), "322122547");
        assert_eq!(probe_size(gib, &percentage), "26843545");
        assert_eq!(option(gib, &percentage, PROBE_RANGE_PERCENTAGE), None);
        for invalid in ["-1", "100.1", "NaN", "x", ""] {
            let options = [(PROBE_RANGE_PERCENTAGE, invalid.to_owned())];
            assert!(open_options(gib, &options).is_err(), "{invalid}");
        }
    }

    #[test]
    fn given_options_win() {
        let options = [("probesize", "5000".to_owned()), ("x", "y".to_owned())];
        assert_eq!(option(1, &options, "probesize").unwrap(), "5000");
        assert_eq!(option(1, &options, "x").unwrap(), "y");
        assert_eq!(option(1, &options, "scan_all_pmts").unwrap(), "1");
        assert_eq!(option(1, &options, "analyzeduration").unwrap(), "10000000");
        assert!(open_options(1, &[("x", "a\0b".to_owned())]).is_err());
    }
}
