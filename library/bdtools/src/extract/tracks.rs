//! Extracts tracks into files of their own.

use std::path::{Path, PathBuf};

use super::av_out::{self, AvTrack, Muxer};
use super::raw::RawWriter;
use super::textst::TextStWriter;
use super::vobsub::{self, VobSubWriter};
use super::{ParseMode, Source, TrackOutput, cuesheet, entries_of, track_number, write_file};
use crate::av::matroska::stream_indices;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::Tables;
use crate::matroska::cluster::frame_times;
use crate::matroska::compression::{
    ContentEncoding, content_encodings, decode_codec_private, decode_frame,
};
use crate::matroska::schema::ids;
use crate::matroska::track::{codec_id, codec_private, default_duration};
use crate::report::Reporter;
use crate::text::encoding_of;

/// What the output files contain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TrackMode {
    /// The usual file format of the codec.
    #[default]
    Container,
    /// Only the frames.
    Raw,
    /// The CodecPrivate and the frames.
    FullRaw,
}

/// Which tracks [`tracks`] extracts, and how.
#[derive(Debug, Clone)]
pub struct TrackJob {
    pub outputs: Vec<TrackOutput>,
    pub mode: TrackMode,
    /// The character set of text subtitles in the output; UTF-8 when missing.
    pub charset: Option<String>,
    /// Write a cue sheet next to every output, with the extension `cue`.
    pub cuesheet: bool,
    pub parse_mode: ParseMode,
}

/// Receives the frames of one track.
pub(super) trait FrameWriter {
    /// Takes a frame with its timestamp in nanoseconds.
    fn frame(&mut self, data: &[u8], timestamp: i64) -> Result<(), Error>;
    fn finish(&mut self) -> Result<(), Error>;
}

/// How a track is written.
enum Method {
    Libav(Muxer),
    Raw,
    VobSub,
    TextSt,
}

/// A requested track that was found in the file.
struct Track<'a> {
    tid: u64,
    path: &'a Path,
    entry: &'a Element,
    encodings: Vec<ContentEncoding>,
    method: Method,
}

/// Writes the given tracks. Nothing is written when the codec of one of them has no file format. When the
/// source ends early, the files hold what was read, and the error is returned.
///
/// FFmpeg must have been [initialized](crate::av::init).
pub fn tracks(
    src: &Path,
    job: &TrackJob,
    langs: &Tables,
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let mut source = Source::open(src, job.parse_mode)?;
    let charset = job.charset.as_deref().map(encoding_of).transpose()?;
    if let Some(charset) = charset
        && charset.output_encoding() != charset
    {
        let name = charset.name();
        return Err(Error::Unsupported(format!("writing text as {name}")));
    }
    let entries = source.track_entries()?;
    let mut found = Vec::with_capacity(job.outputs.len());
    let mut paths = Vec::new();
    for (output, entry) in job.outputs.iter().zip(entries_of(&entries, &job.outputs)?) {
        let method = method(job.mode, output, entry)?;
        match method {
            Method::VobSub => paths.extend(vobsub::paths(&output.path)),
            _ => paths.push(output.path.clone()),
        }
        if job.cuesheet {
            paths.push(cuesheet_path(&output.path));
        }
        found.push(Track {
            tid: output.tid,
            path: &output.path,
            entry,
            encodings: content_encodings(entry)
                .map_err(|err| Error::Unsupported(format!("track {}: {err}", output.tid)))?,
            method,
        });
    }
    source.check_outputs(&paths)?;

    if job.cuesheet {
        for track in &found {
            if let Some(text) = cuesheet::text_for(&mut source, track.path)? {
                write_file(&cuesheet_path(track.path), text.as_bytes())?;
            }
        }
    }
    let streams = stream_indices(&Element::master(ids::TRACKS, entries.clone()));
    let mut libav = Vec::new();
    let mut native = Vec::new();
    for track in &found {
        match &track.method {
            Method::Libav(muxer) => libav.push(AvTrack {
                tid: track.tid,
                stream: usize::try_from(track.tid)
                    .ok()
                    .and_then(|tid| *streams.get(tid)?)
                    .ok_or_else(|| {
                        Error::Matroska(format!("track {} has the wrong TrackType", track.tid))
                    })?,
                path: track.path,
                muxer: *muxer,
            }),
            Method::Raw | Method::VobSub | Method::TextSt => native.push(track),
        }
    }
    if !libav.is_empty() {
        av_out::copy(src, &libav, charset, reporter)?;
    }
    if !native.is_empty() {
        copy_frames(&mut source, &native, job.mode, langs, reporter)?;
    }
    Ok(())
}

fn method(mode: TrackMode, output: &TrackOutput, entry: &Element) -> Result<Method, Error> {
    if mode != TrackMode::Container {
        return Ok(Method::Raw);
    }
    let codec_id = codec_id(entry);
    match codec_id {
        "S_VOBSUB" => return Ok(Method::VobSub),
        "S_HDMV/TEXTST" => return Ok(Method::TextSt),
        _ => {}
    }
    av_out::muxer_for(codec_id, &output.path)
        .map(Method::Libav)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "track {}: CodecID '{codec_id}' cannot be extracted (use --raw)",
                output.tid
            ))
        })
}

fn cuesheet_path(path: &Path) -> PathBuf {
    path.with_extension("cue")
}

/// Copies the stored frames of all given tracks in one pass over the source.
fn copy_frames(
    source: &mut Source,
    tracks: &[&Track<'_>],
    mode: TrackMode,
    langs: &Tables,
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let mut writers: Vec<(u64, Box<dyn FrameWriter + '_>)> = Vec::with_capacity(tracks.len());
    for track in tracks {
        let number = track_number(track.tid, track.entry)?;
        writers.push((number, frame_writer(track, mode, langs)?));
    }
    let read = source.for_each_block(reporter, |block| {
        for (track, (number, writer)) in tracks.iter().zip(&mut writers) {
            if *number != block.track {
                continue;
            }
            let times = frame_times(&block, default_duration(track.entry));
            for (frame, (timestamp, _)) in block.frames.iter().zip(times) {
                if track.encodings.is_empty() {
                    writer.frame(frame, timestamp)?;
                } else {
                    let frame = decode_frame(&track.encodings, frame.clone())?;
                    writer.frame(&frame, timestamp)?;
                }
            }
        }
        Ok(())
    });
    for (_, writer) in &mut writers {
        writer.finish()?;
    }
    read
}

fn frame_writer<'a>(
    track: &Track<'a>,
    mode: TrackMode,
    langs: &Tables,
) -> Result<Box<dyn FrameWriter + 'a>, Error> {
    let private = codec_private(track.entry).unwrap_or_default().to_vec();
    let private = decode_codec_private(&track.encodings, private)?;
    Ok(match track.method {
        Method::VobSub => {
            let language = vobsub::language_code(track.entry, langs);
            Box::new(VobSubWriter::create(track.path, &private, &language)?)
        }
        Method::TextSt => Box::new(TextStWriter::create(track.path, &private)?),
        Method::Raw | Method::Libav(_) => {
            let start: &[u8] = match mode {
                TrackMode::FullRaw => &private,
                TrackMode::Container | TrackMode::Raw => &[],
            };
            Box::new(RawWriter::create(track.path, start)?)
        }
    })
}
