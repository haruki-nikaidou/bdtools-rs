//! Inputs of the muxer: one interface for every kind of file.

pub mod av;
mod codec;
mod file;
mod matroska;
mod matroska_av;
#[cfg(test)]
mod tests;
pub mod transcode;

use std::io::{Read, Seek};
use std::path::Path;

use bdinfo::vfs::{ReadSeek, is_iso_path};

use crate::av::io::ConcatReader;
use crate::bluray;
use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::Language;
use crate::matroska::index::Scanner;
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::TrackKind;
use crate::matroska::writer::Frame;
use crate::mux::options::{InputSpec, has_extension, open_file};
use crate::report::Reporter;

pub(crate) use file::{packetized, probe_options};
pub use matroska::MatroskaSource;

/// A track that a source can deliver.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceTrack {
    /// The number that options use, counted from 0.
    pub tid: u64,
    /// Not meaningful for a track whose type has no kind; such a track is not `supported`.
    pub kind: TrackKind,
    pub supported: bool,
    /// Empty when the format of the track has none.
    pub codec_id: String,
    /// The codec in words.
    pub codec_label: String,
    /// A TrackEntry with the elements that describe the codec and the media. Number, UID, name,
    /// language, flags and ContentEncodings are left to the muxer.
    pub entry: Element,
    pub uid: Option<u64>,
    /// `None` when the source does not tell it.
    pub language: Option<Language>,
    pub name: Option<String>,
    /// The Flag… elements that the source states explicitly.
    pub flags: Vec<(ElementId, u64)>,
    /// What `identify` shows, by the names that mkvmerge uses.
    pub properties: Vec<(String, serde_json::Value)>,
}

/// A file attached to a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub description: Option<String>,
    pub uid: Option<u64>,
    pub data: Vec<u8>,
}

/// Everything about a source that does not belong to one track.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContainerInfo {
    /// The name of the file format.
    pub format: String,
    pub title: Option<String>,
    /// Nanoseconds.
    pub duration: Option<u64>,
    /// A Chapters element.
    pub chapters: Option<Element>,
    /// Tag elements that do not name a track.
    pub global_tags: Vec<Element>,
    /// Track IDs and Tag elements. The Targets still hold the UID the track has in the source.
    pub track_tags: Vec<(u64, Element)>,
    /// The ID of an attachment is its place in this list, counted from 1.
    pub attachments: Vec<Attachment>,
    pub segment_uid: Option<[u8; 16]>,
    /// What `identify` shows, by the names that mkvmerge uses.
    pub properties: Vec<(String, serde_json::Value)>,
}

/// A frame from a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFrame {
    pub tid: u64,
    /// The time in nanoseconds that decides the order between sources.
    pub sort_ts: i64,
    /// `frame.track` is not set: the muxer knows the index of the output track.
    pub frame: Frame,
}

/// An opened input.
pub trait Source {
    fn container(&self) -> &ContainerInfo;

    fn tracks(&self) -> &[SourceTrack];

    /// Limits the frames to the given tracks. Called once before the first [`Source::read`]; an
    /// unknown or unsupported track is an error.
    fn select(&mut self, tids: &[u64]) -> Result<(), Error>;

    /// The next frame in file order; `None` at the end.
    fn read(&mut self) -> Result<Option<SourceFrame>, Error>;

    /// The bytes that were read and the size of the input.
    fn position(&self) -> (u64, u64);

    /// What went wrong without stopping [`Source::read`], since the last call.
    fn take_warnings(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// The number of pictures that were encoded so far for the first video track that is encoded;
    /// `None` when there is none.
    fn encoded_frames(&self) -> Option<u64> {
        None
    }

    /// A table of what can be chosen, for an input that offers a choice instead of tracks.
    fn listing(&self) -> Option<&str> {
        None
    }
}

/// What an input is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPurpose {
    Mux,
    /// Only the description is wanted, and it may take a little longer.
    Identify,
}

/// The kinds of input, in the order they are tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputKind<'a> {
    /// A disc or a playlist, which is always a single path.
    Bluray(&'a Path),
    Matroska,
    /// Everything else is left to FFmpeg.
    Av,
}

/// Opens an input with the reader for its format.
pub fn open(
    input: &InputSpec,
    purpose: OpenPurpose,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Box<dyn Source>, Error> {
    let source = match detect(input)? {
        InputKind::Bluray(path) => bluray::open(path, input, purpose, ctx, reporter)?,
        InputKind::Matroska => {
            let source = MatroskaSource::open(open_reader(input)?, purpose, ctx, reporter)?;
            match input.ffmpeg_only_flag() {
                Some(_) => matroska_av::open(source, input, ctx, reporter)?,
                None => Box::new(source),
            }
        }
        InputKind::Av => file::open(input, ctx, reporter)?,
    };
    // Options that do not fit are refused even when nothing is encoded.
    for track in source.tracks() {
        input.encode_spec(track.tid, track.kind)?;
    }
    Ok(source)
}

/// Refuses track IDs that a source does not have or cannot read.
fn check_selection(tracks: &[SourceTrack], tids: &[u64]) -> Result<(), Error> {
    for &tid in tids {
        let track = tracks.iter().find(|track| track.tid == tid);
        let track =
            track.ok_or_else(|| Error::Invalid(format!("there is no track with the ID {tid}")))?;
        if !track.supported {
            return Err(Error::Unsupported(format!(
                "track {tid} ({}) cannot be read",
                track.codec_label
            )));
        }
    }
    Ok(())
}

/// Adds a property when there is a value.
fn push_property(
    properties: &mut Vec<(String, serde_json::Value)>,
    name: &str,
    value: Option<impl Into<serde_json::Value>>,
) {
    properties.extend(value.map(|value| (name.to_owned(), value.into())));
}

fn dimensions((width, height): (u64, u64)) -> String {
    format!("{width}x{height}")
}

fn detect(input: &InputSpec) -> Result<InputKind<'_>, Error> {
    if let [path] = &input.paths[..]
        && is_bluray(path)?
    {
        return Ok(InputKind::Bluray(path));
    }
    match doc_type(open_reader(input)?)?.as_deref() {
        Some("matroska" | "webm") => Ok(InputKind::Matroska),
        _ => Ok(InputKind::Av),
    }
}

/// Whether a path is a directory, a disc image or a playlist.
fn is_bluray(path: &Path) -> Result<bool, Error> {
    if path.is_dir() || is_iso_path(path) {
        return Ok(true);
    }
    Ok(has_extension(path, "mpls") && starts_with(&mut open_file(path)?, b"MPLS")?)
}

/// The DocType of a file that starts with an EBML header.
fn doc_type(mut r: impl Read + Seek) -> Result<Option<String>, Error> {
    if !starts_with(&mut r, &ids::EBML.0.to_be_bytes())? {
        return Ok(None);
    }
    let mut scanner = Scanner::new(r)?;
    let end = scanner.len();
    let Some(header) = scanner.header(end)? else {
        return Ok(None);
    };
    let header = scanner.load(&header, end)?;
    let doc_type = header.text_of(ids::DOC_TYPE).unwrap_or("matroska");
    Ok(Some(doc_type.to_owned()))
}

fn starts_with(r: &mut impl Read, magic: &[u8; 4]) -> Result<bool, Error> {
    let mut start = Vec::with_capacity(magic.len());
    r.take(magic.len() as u64).read_to_end(&mut start)?;
    Ok(start == magic)
}

/// Opens the files of an input as one stream of bytes.
fn open_reader(input: &InputSpec) -> Result<Box<dyn ReadSeek + Send>, Error> {
    match &input.paths[..] {
        [] => Err(Error::Invalid("an input has no file".into())),
        [path] => Ok(Box::new(open_file(path)?)),
        paths => Ok(Box::new(ConcatReader::open(paths)?)),
    }
}
