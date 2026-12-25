//! Opens files for FFmpeg.

use std::borrow::Cow;
use std::io::{Cursor, Read};

use super::av::{PacketizedSource, TrackPlan};
use super::{Source, open_reader};
use crate::av::demux::{Demuxer, FRAME_RATE};
use crate::av::io::{AvInput, PROBE_RANGE_PERCENTAGE};
use crate::av::{self, PacketReader, ffi};
use crate::context::Context;
use crate::error::Error;
use crate::mux::options::{FileOptions, InputSpec, TrackOptions};
use crate::packetizer::{PacketizerOptions, frame_rate_of};
use crate::report::Reporter;
use crate::text;

/// Demuxers for subtitles that are plain text without a declared character set.
const TEXT_FORMATS: [&str; 3] = ["srt", "ass", "webvtt"];

/// How much of a file is looked at to find out whether any demuxer knows it.
const PROBE_LEN: u64 = 1 << 20;

/// Opens a file that is neither Matroska nor a part of a disc. [`Error::Unsupported`] when no
/// demuxer knows its format.
pub(super) fn open(
    input: &InputSpec,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Box<dyn Source>, Error> {
    let mut reader = open_demuxer(input)?;
    if TEXT_FORMATS.contains(&reader.format_name())
        && let Some(text) = recoded_text(input, reporter)?
    {
        let format = reader.format_name().to_owned();
        let input = AvInput::Reader {
            reader: Box::new(Cursor::new(text.into_bytes())),
            name: format.clone(),
        };
        reader = Demuxer::open(input, Some(&format), &[], true)?;
    }
    packetized(reader, input, ctx, reporter)
}

/// The source for packets of an input, with the options of its tracks.
pub(crate) fn packetized(
    reader: impl PacketReader + 'static,
    input: &InputSpec,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Box<dyn Source>, Error> {
    ctx.app.add_libavformat(ffi::libavformat_version());
    let plan = |tid, _: &_| TrackPlan::Copy(packetizer_options(&input.track_options(tid)));
    let source = PacketizedSource::new(reader, &plan, None, ctx.langs, reporter)?;
    Ok(Box::new(source))
}

/// The options for [`Demuxer::open`] that tell how much is read to find the streams.
pub(crate) fn probe_options(options: &FileOptions) -> Vec<(&'static str, String)> {
    let percentage = options.probe_range_percentage;
    percentage
        .map(|percentage| (PROBE_RANGE_PERCENTAGE, percentage.to_string()))
        .into_iter()
        .collect()
}

/// Opens the files of an input with the demuxer that fits.
pub(super) fn open_demuxer(input: &InputSpec) -> Result<Demuxer, Error> {
    av::register();
    let mut options = probe_options(&input.file);
    // Raw video has one track.
    if let Some(duration) = input.track_options(0).default_duration {
        let (num, den) = frame_rate_of(duration);
        let (num, den) = ffi::reduce(num as i64, den as i64);
        options.push((FRAME_RATE, format!("{num}/{den}")));
    }
    let av_input = match &input.paths[..] {
        [path] => AvInput::Path(path.clone()),
        _ => AvInput::Reader {
            reader: open_reader(input)?,
            name: file_name(input),
        },
    };
    let opened = Demuxer::open(av_input, None, &options, true);
    let is_known = match &opened {
        Ok(demuxer) => is_media(demuxer.format_name()),
        Err(Error::Av(_)) => {
            let mut start = Vec::new();
            open_reader(input)?
                .take(PROBE_LEN)
                .read_to_end(&mut start)?;
            ffi::recognized_format(&start, &file_name(input))?.is_some()
        }
        Err(_) => true,
    };
    if is_known {
        return opened;
    }
    Err(Error::Unsupported(format!(
        "{} has an unknown format",
        file_name(input)
    )))
}

/// FFmpeg has demuxers that take any text or a picture for a video.
fn is_media(format: &str) -> bool {
    !matches!(format, "tty" | "image2") && !format.ends_with("_pipe")
}

fn file_name(input: &InputSpec) -> String {
    let path = input.paths.first();
    path.map_or_else(String::new, |path| path.to_string_lossy().into_owned())
}

/// The text of a subtitle file, when it is in another character set than UTF-8.
fn recoded_text(input: &InputSpec, reporter: &mut dyn Reporter) -> Result<Option<String>, Error> {
    let mut data = Vec::new();
    open_reader(input)?.read_to_end(&mut data)?;
    let charset = input.track_options(0).sub_charset;
    let has_utf16_bom = data.starts_with(b"\xFF\xFE") || data.starts_with(b"\xFE\xFF");
    if charset.is_none() && !has_utf16_bom {
        if str::from_utf8(&data).is_err() {
            reporter.warn(&format!(
                "{}: the text is not UTF-8; --sub-charset tells the character set",
                file_name(input)
            ));
        }
        return Ok(None);
    }
    Ok(Some(match text::decode(&data, charset.as_deref())? {
        Cow::Borrowed(text) => text.to_owned(),
        Cow::Owned(text) => text,
    }))
}

/// The options that the packetizers carry out.
pub(super) fn packetizer_options(options: &TrackOptions) -> PacketizerOptions {
    PacketizerOptions {
        reduce_to_core: options.reduce_to_core,
        remove_dialnorm: options.remove_dialog_normalization_gain,
        aac_is_sbr: options.aac_is_sbr,
        fix_timing: options.fix_bitstream_timing_information == Some(true),
        default_duration: options.default_duration,
        fourcc: options.fourcc,
    }
}
