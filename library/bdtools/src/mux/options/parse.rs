//! Reads option values as they are written on a command line.
//!
//! Every error is [`Error::Invalid`] and names the value.

use std::path::PathBuf;

use super::{
    AppendMapping, AppendMode, AttachmentList, AttachmentScope, ChapterSplit, ClusterLength,
    CodecChoice, PartRange, SegmentUidSource, SplitSpec, Sync, TimestampScale, TrackItem,
    TrackList, TrackOptions, TrackSel,
};
use crate::error::Error;
use crate::lang::{self, Normalize, Tables};
use crate::matroska::writer::{Compression, CueMode, LacingMode};
use crate::time::{Ratio, parse_duration_spec, parse_timestamp};
use crate::xml::decode_hex;

const NS_PER_MS: u64 = 1_000_000;
const MAX_CLUSTER_BLOCKS: u32 = 65_535;

/// A number with the name that may be given instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedValue {
    pub value: u64,
    pub name: &'static str,
    /// The label in the Matroska specification.
    pub description: &'static str,
}

const fn named(value: u64, name: &'static str, description: &'static str) -> NamedValue {
    NamedValue {
        value,
        name,
        description,
    }
}

/// The values of StereoMode.
#[rustfmt::skip]
pub const STEREO_MODES: [NamedValue; 15] = [
    named(0, "mono", "mono"),
    named(1, "side_by_side_left_first", "side by side (left eye first)"),
    named(2, "top_bottom_right_first", "top - bottom (right eye is first)"),
    named(3, "top_bottom_left_first", "top - bottom (left eye is first)"),
    named(4, "checkerboard_right_first", "checkboard (right eye is first)"),
    named(5, "checkerboard_left_first", "checkboard (left eye is first)"),
    named(6, "row_interleaved_right_first", "row interleaved (right eye is first)"),
    named(7, "row_interleaved_left_first", "row interleaved (left eye is first)"),
    named(8, "column_interleaved_right_first", "column interleaved (right eye is first)"),
    named(9, "column_interleaved_left_first", "column interleaved (left eye is first)"),
    named(10, "anaglyph_cyan_red", "anaglyph (cyan/red)"),
    named(11, "side_by_side_right_first", "side by side (right eye first)"),
    named(12, "anaglyph_green_magenta", "anaglyph (green/magenta)"),
    named(13, "both_eyes_laced_left_first", "both eyes laced in one Block (left eye is first)"),
    named(14, "both_eyes_laced_right_first", "both eyes laced in one Block (right eye is first)"),
];

/// The values of Emphasis. The symbolic names are the ones mkvmerge knows.
pub const AUDIO_EMPHASIS: [NamedValue; 12] = [
    named(0, "none", "No emphasis"),
    named(1, "cd_audio", "CD audio"),
    named(3, "ccit_j_17", "CCIT J.17"),
    named(4, "fm_50", "FM 50"),
    named(5, "fm_75", "FM 75"),
    named(10, "phono_riaa", "Phono RIAA"),
    named(11, "phono_iec_n78", "Phono IEC N78"),
    named(12, "phono_teldec", "Phono TELDEC"),
    named(13, "phono_emi", "Phono EMI"),
    named(14, "phono_columbia_lp", "Phono Columbia LP"),
    named(15, "phono_london", "Phono LONDON"),
    named(16, "phono_nartb", "Phono NARTB"),
];

/// The values of FieldOrder.
const FIELD_ORDERS: [u64; 6] = [0, 1, 2, 6, 9, 14];

/// Splits `TID[:value]`. The track ID `-1` stands for all tracks.
pub fn track_selection(text: &str) -> Result<(TrackSel, Option<&str>), Error> {
    let (tid, value) = match text.split_once(':') {
        Some((tid, value)) => (tid, Some(value)),
        None => (text, None),
    };
    let selection = match tid {
        "-1" => Some(TrackSel::All),
        _ => number(tid).map(TrackSel::Id),
    };
    selection
        .map(|selection| (selection, value))
        .ok_or_else(|| invalid("track ID", tid))
}

/// Reads the argument of a per-track flag, `TID:value`, and returns options in which only that one
/// is set. `flag` is the long name without dashes, such as `sync`.
pub fn track_option(
    flag: &str,
    text: &str,
    tables: &Tables,
    normalize: Normalize,
) -> Result<(TrackSel, TrackOptions), Error> {
    let (selection, value) = track_selection(text)?;
    let mut options = TrackOptions::default();
    let set = set_track_option(&mut options, flag, value, tables, normalize)?;
    set.ok_or_else(|| Error::Invalid(format!("invalid argument '{text}' for --{flag}")))?;
    Ok((selection, options))
}

/// Sets one option; `None` when the value is not valid for it.
fn set_track_option(
    options: &mut TrackOptions,
    flag: &str,
    value: Option<&str>,
    tables: &Tables,
    normalize: Normalize,
) -> Result<Option<()>, Error> {
    let without_value = || value.is_none().then_some(());
    let switch = || value.map_or(Some(true), boolean);
    // Every other option needs a value.
    let text = value.unwrap_or_default();
    let up_to = |max: u64| number(text).filter(|&value| value <= max);
    let done = match flag {
        "sync" => put(&mut options.sync, parse_sync(text)),
        "cues" => put(&mut options.cues, cue_mode(text)),
        "default-track-flag" => put(&mut options.default_track_flag, switch()),
        "track-enabled-flag" => put(&mut options.track_enabled_flag, switch()),
        "forced-display-flag" => put(&mut options.forced_display_flag, switch()),
        "hearing-impaired-flag" => put(&mut options.hearing_impaired_flag, switch()),
        "visual-impaired-flag" => put(&mut options.visual_impaired_flag, switch()),
        "text-descriptions-flag" => put(&mut options.text_descriptions_flag, switch()),
        "original-flag" => put(&mut options.original_flag, switch()),
        "commentary-flag" => put(&mut options.commentary_flag, switch()),
        // An empty name is a valid one: it hides the name of the source.
        "track-name" => put(&mut options.track_name, value.map(str::to_owned)),
        "language" => {
            let language = lang::parse(text, tables, normalize)?;
            put(&mut options.language, Some(language))
        }
        "tags" => put(&mut options.tags, path(text)),
        "timestamps" => put(&mut options.timestamps, path(text)),
        "default-duration" => {
            let duration = parse_duration_spec(text)?;
            put(&mut options.default_duration, Some(duration))
        }
        "compression" => put(&mut options.compression, compression(text)),
        "lacing" => put(&mut options.lacing, lacing(text)),

        "aac-is-sbr" => put(&mut options.aac_is_sbr, switch()),
        "audio-emphasis" => put(&mut options.audio_emphasis, lookup(&AUDIO_EMPHASIS, text)),
        "reduce-to-core" => {
            options.reduce_to_core = true;
            without_value()
        }
        "remove-dialog-normalization-gain" => {
            options.remove_dialog_normalization_gain = true;
            without_value()
        }

        "fourcc" => put(&mut options.fourcc, fourcc(text)),
        "display-dimensions" => put(&mut options.display_dimensions, dimensions(text)),
        "aspect-ratio" => put(&mut options.aspect_ratio, positive_ratio(text)),
        "aspect-ratio-factor" => put(&mut options.aspect_ratio_factor, positive_ratio(text)),
        "cropping" => put(&mut options.cropping, list(text, number)),
        "color-matrix-coefficients" => put(&mut options.color_matrix_coefficients, number(text)),
        "color-bits-per-channel" => put(&mut options.color_bits_per_channel, number(text)),
        "chroma-subsample" => put(&mut options.chroma_subsample, pair(text, u64::MAX)),
        "cb-subsample" => put(&mut options.cb_subsample, pair(text, u64::MAX)),
        "chroma-siting" => put(&mut options.chroma_siting, pair(text, 2)),
        "color-range" => put(&mut options.color_range, up_to(3)),
        "color-transfer-characteristics" => {
            put(&mut options.color_transfer_characteristics, number(text))
        }
        "color-primaries" => put(&mut options.color_primaries, number(text)),
        "max-content-light" => put(&mut options.max_content_light, number(text)),
        "max-frame-light" => put(&mut options.max_frame_light, number(text)),
        "chromaticity-coordinates" => put(
            &mut options.chromaticity_coordinates,
            list(text, non_negative_float),
        ),
        "white-color-coordinates" => put(
            &mut options.white_color_coordinates,
            list(text, non_negative_float),
        ),
        "max-luminance" => put(&mut options.max_luminance, non_negative_float(text)),
        "min-luminance" => put(&mut options.min_luminance, non_negative_float(text)),
        "projection-type" => put(&mut options.projection_type, up_to(3)),
        "projection-private" => put(&mut options.projection_private, hex_bytes(text)),
        "projection-pose-yaw" => put(&mut options.projection_pose_yaw, float(text)),
        "projection-pose-pitch" => put(&mut options.projection_pose_pitch, float(text)),
        "projection-pose-roll" => put(&mut options.projection_pose_roll, float(text)),
        "field-order" => {
            let order = number(text).filter(|order| FIELD_ORDERS.contains(order));
            put(&mut options.field_order, order)
        }
        "stereo-mode" => put(&mut options.stereo_mode, lookup(&STEREO_MODES, text)),
        "fix-bitstream-timing-information" => {
            put(&mut options.fix_bitstream_timing_information, switch())
        }

        "video-codec" => put(&mut options.encode.video_codec, codec_choice(text)),
        "audio-codec" => put(&mut options.encode.audio_codec, codec_choice(text)),
        "codec-option" => {
            let option = text.split_once('=').filter(|(name, _)| !name.is_empty());
            option.map(|(name, value)| options.encode.options.push((name.into(), value.into())))
        }
        "crf" | "preset" => {
            non_empty(text).map(|value| options.encode.options.push((flag.into(), value.into())))
        }
        "bitrate" => put(&mut options.encode.bit_rate, bit_rate(text)),
        "pix-fmt" => put(
            &mut options.encode.pix_fmt,
            non_empty(text).map(str::to_owned),
        ),
        "video-filter" => put(
            &mut options.encode.video_filter,
            non_empty(text).map(str::to_owned),
        ),
        "audio-filter" => put(
            &mut options.encode.audio_filter,
            non_empty(text).map(str::to_owned),
        ),

        "sub-charset" => put(&mut options.sub_charset, non_empty(text).map(str::to_owned)),
        _ => return Err(Error::Invalid(format!("--{flag} is not a track option"))),
    };
    Ok(done)
}

/// Stores a value; `None` when there is none.
fn put<T>(field: &mut Option<T>, value: Option<T>) -> Option<()> {
    *field = value;
    field.is_some().then_some(())
}

/// `copy` or the name of an encoder.
fn codec_choice(text: &str) -> Option<CodecChoice> {
    Some(match non_empty(text)? {
        "copy" => CodecChoice::Copy,
        encoder => CodecChoice::Encoder(encoder.to_owned()),
    })
}

/// `n[k|M]` bits per second, in units of 1000.
fn bit_rate(text: &str) -> Option<u64> {
    let (number, factor) = if let Some(number) = text.strip_suffix(['k', 'K']) {
        (number, 1000)
    } else if let Some(number) = text.strip_suffix('M') {
        (number, 1_000_000)
    } else {
        (text, 1)
    };
    Ratio::parse(number)?.times(factor).filter(|&rate| rate > 0)
}

/// A number of threads, 0 to let libavcodec decide.
pub fn threads(text: &str) -> Result<u32, Error> {
    const MAX: u64 = 1024;
    number(text)
        .filter(|&threads| threads <= MAX)
        .and_then(|threads| u32::try_from(threads).ok())
        .ok_or_else(|| invalid("number of threads", text))
}

/// `d[,o[/p]]`: an offset in milliseconds and a factor.
pub fn sync(text: &str) -> Result<Sync, Error> {
    parse_sync(text).ok_or_else(|| invalid("synchronization", text))
}

fn parse_sync(text: &str) -> Option<Sync> {
    let (offset, ratio) = match text.split_once(',') {
        Some((offset, ratio)) => (offset, positive_ratio(ratio)?),
        None => (text, Ratio::ONE),
    };
    let (sign, magnitude) = match offset.strip_prefix('-') {
        Some(magnitude) => (-1, magnitude),
        None => (1, offset.strip_prefix('+').unwrap_or(offset)),
    };
    if magnitude.contains('/') {
        return None;
    }
    let magnitude = Ratio::parse(magnitude)?.times(NS_PER_MS)?;
    Some(Sync {
        offset: sign * i64::try_from(magnitude).ok()?,
        ratio,
    })
}

/// `[!]n,m,...` with track IDs and languages; `!` lists what to leave out.
pub fn track_list(text: &str, tables: &Tables, normalize: Normalize) -> Result<TrackList, Error> {
    let (exclude, items) = selection_list(text);
    let items = items
        .map(|item| match number(item) {
            Some(id) => Ok(TrackItem::Id(id)),
            None => lang::parse(item, tables, normalize).map(TrackItem::Language),
        })
        .collect::<Result<_, _>>()?;
    Ok(TrackList { exclude, items })
}

/// `[!]n[:all|first],...` with attachment IDs.
pub fn attachment_list(text: &str) -> Result<AttachmentList, Error> {
    let (exclude, items) = selection_list(text);
    let item = |item: &str| {
        let (id, scope) = item.split_once(':').unwrap_or((item, "all"));
        let scope = match scope {
            "all" => AttachmentScope::All,
            "first" => AttachmentScope::First,
            _ => return None,
        };
        Some((number(id)?, scope))
    };
    let items = items
        .map(item)
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("attachment list", text))?;
    Ok(AttachmentList { exclude, items })
}

fn selection_list(text: &str) -> (bool, impl Iterator<Item = &str>) {
    let (exclude, items) = match text.strip_prefix('!') {
        Some(items) => (true, items),
        None => (false, text),
    };
    (exclude, items.split(','))
}

/// `FID:TID,...`: input indexes and track IDs.
pub fn track_order(text: &str) -> Result<Vec<(usize, u64)>, Error> {
    let pair = |item: &str| {
        let (input, tid) = item.split_once(':')?;
        Some((index(input)?, number(tid)?))
    };
    text.split(',')
        .map(pair)
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("track order", text))
}

/// `SFID:STID:DFID:DTID,...`: which track is appended to which.
pub fn append_to(text: &str) -> Result<Vec<AppendMapping>, Error> {
    let mapping = |item: &str| {
        let ids: Vec<&str> = item.split(':').collect();
        let [src_input, src_tid, dst_input, dst_tid] = ids[..] else {
            return None;
        };
        Some(AppendMapping {
            src_input: index(src_input)?,
            src_tid: number(src_tid)?,
            dst_input: index(dst_input)?,
            dst_tid: number(dst_tid)?,
        })
    };
    text.split(',')
        .map(mapping)
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("append mapping", text))
}

/// `file` or `track`.
pub fn append_mode(text: &str) -> Result<AppendMode, Error> {
    match text {
        "file" => Ok(AppendMode::File),
        "track" => Ok(AppendMode::Track),
        _ => Err(invalid("append mode", text)),
    }
}

/// `canonical`, `extlang` or `off`.
pub fn normalize(text: &str) -> Result<Normalize, Error> {
    match text {
        "canonical" => Ok(Normalize::Canonical),
        "extlang" => Ok(Normalize::Extlang),
        "off" => Ok(Normalize::Off),
        _ => Err(invalid("language normalization mode", text)),
    }
}

/// A number of blocks up to 65535, or a time from 100 to 32000 with the suffix `ms`.
pub fn cluster_length(text: &str) -> Result<ClusterLength, Error> {
    let length = match text.strip_suffix("ms") {
        Some(ms) => number(ms)
            .filter(|ms| (100..=32_000).contains(ms))
            .map(|ms| ClusterLength::Duration(ms * NS_PER_MS)),
        None => number(text)
            .and_then(|blocks| u32::try_from(blocks).ok())
            .filter(|blocks| (1..=MAX_CLUSTER_BLOCKS).contains(blocks))
            .map(ClusterLength::Blocks),
    };
    length.ok_or_else(|| invalid("cluster length", text))
}

/// Nanoseconds from 1000 to 10000000, or `-1` for one audio sample.
pub fn timestamp_scale(text: &str) -> Result<TimestampScale, Error> {
    if text == "-1" {
        return Ok(TimestampScale::AudioSample);
    }
    number(text)
        .filter(|scale| (1000..=10_000_000).contains(scale))
        .map(TimestampScale::Nanoseconds)
        .ok_or_else(|| invalid("timestamp scale", text))
}

/// An ISO 8601 date and time with an offset or `Z`.
pub fn date(text: &str) -> Result<jiff::Timestamp, Error> {
    text.parse().map_err(|_| invalid("date", text))
}

/// Any text; a number stands for itself.
pub fn seed(text: &str) -> u64 {
    // FNV-1a, which gives the same seed on every platform.
    number(text).unwrap_or_else(|| {
        text.bytes().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
        })
    })
}

/// 32 hexadecimal digits, or `=` and the name of a Matroska file.
pub fn segment_uid(text: &str) -> Result<SegmentUidSource, Error> {
    if let Some(file) = text.strip_prefix('=') {
        return path(file)
            .map(SegmentUidSource::File)
            .ok_or_else(|| invalid("segment UID", text));
    }
    decode_hex(text)
        .and_then(|uid| uid.try_into().ok())
        .map(SegmentUidSource::Uid)
        .ok_or_else(|| invalid("segment UID", text))
}

/// A comma-separated list of [`segment_uid`]s.
pub fn segment_uids(text: &str) -> Result<Vec<SegmentUidSource>, Error> {
    text.split(',').map(segment_uid).collect()
}

/// A percentage above 0, up to 100.
pub fn probe_range_percentage(text: &str) -> Result<f64, Error> {
    non_negative_float(text)
        .filter(|&percentage| percentage > 0.0 && percentage <= 100.0)
        .ok_or_else(|| invalid("probe range percentage", text))
}

/// A `--split` argument. Without a mode in front it is a duration when it looks like a time, and a
/// size otherwise.
pub fn split(text: &str) -> Result<SplitSpec, Error> {
    let spec = match text.split_once(':') {
        Some(("size", size)) => split_size(size),
        Some(("duration", duration)) => split_duration(duration),
        Some(("timestamps", times)) => ascending(times, time).map(SplitSpec::Timestamps),
        Some(("parts", ranges)) => parts(ranges, time).map(SplitSpec::Parts),
        Some(("parts-frames", ranges)) => parts(ranges, positive).map(SplitSpec::PartsFrames),
        Some(("frames", numbers)) => ascending(numbers, positive).map(SplitSpec::Frames),
        Some(("chapters", "all")) => Some(SplitSpec::Chapters(ChapterSplit::All)),
        Some(("chapters", numbers)) => ascending(numbers, |number| {
            positive(number).and_then(|number| u32::try_from(number).ok())
        })
        .map(|numbers| SplitSpec::Chapters(ChapterSplit::Numbers(numbers))),
        Some(_) => split_duration(text),
        None if text.ends_with('s') => split_duration(text),
        None => split_size(text),
    };
    spec.ok_or_else(|| invalid("split specification", text))
}

/// `n[k|m|g]` in units of 1024.
fn split_size(text: &str) -> Option<SplitSpec> {
    let factor = match text.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => 1 << 10,
        b'm' => 1 << 20,
        b'g' => 1 << 30,
        _ => 1,
    };
    let digits = if factor == 1 {
        text
    } else {
        &text[..text.len() - 1]
    };
    positive(digits)?.checked_mul(factor).map(SplitSpec::Size)
}

fn split_duration(text: &str) -> Option<SplitSpec> {
    time(text)
        .filter(|&duration| duration > 0)
        .map(SplitSpec::Duration)
}

/// `start-end,[+]start-end,...`. A missing start is the end of the previous range, a missing end
/// the end of the inputs. The ranges have to be in order.
fn parts(text: &str, bound: fn(&str) -> Option<u64>) -> Option<Vec<PartRange>> {
    let optional = |text: &str| match text {
        "" => Some(None),
        _ => bound(text).map(Some),
    };
    let mut ranges: Vec<PartRange> = Vec::new();
    for range in text.split(',') {
        let (join_previous, range) = match range.strip_prefix('+') {
            Some(range) => (true, range),
            None => (false, range),
        };
        let (start, end) = range.split_once('-')?;
        let (mut start, end) = (optional(start)?, optional(end)?);
        match ranges.last() {
            Some(previous) => {
                // Nothing can follow a range that goes on to the end.
                let previous_end = previous.end?;
                if *start.get_or_insert(previous_end) < previous_end {
                    return None;
                }
            }
            None if join_previous => return None,
            None => {}
        }
        if end.is_some_and(|end| end <= start.unwrap_or(0)) {
            return None;
        }
        ranges.push(PartRange {
            start,
            end,
            join_previous,
        });
    }
    Some(ranges)
}

/// A comma-separated list, sorted and without duplicates.
fn ascending<T: Ord>(text: &str, item: impl Fn(&str) -> Option<T>) -> Option<Vec<T>> {
    let mut items = text.split(',').map(item).collect::<Option<Vec<T>>>()?;
    items.sort_unstable();
    items.dedup();
    Some(items)
}

fn time(text: &str) -> Option<u64> {
    u64::try_from(parse_timestamp(text).ok()?).ok()
}

fn cue_mode(text: &str) -> Option<CueMode> {
    match text {
        "none" => Some(CueMode::None),
        "iframes" => Some(CueMode::Keyframes),
        "all" => Some(CueMode::All),
        _ => None,
    }
}

fn compression(text: &str) -> Option<Compression> {
    match text {
        "none" => Some(Compression::None),
        "zlib" => Some(Compression::Zlib),
        _ => None,
    }
}

fn lacing(text: &str) -> Option<LacingMode> {
    match text {
        "off" => Some(LacingMode::Off),
        "auto" => Some(LacingMode::Auto),
        "xiph" => Some(LacingMode::Xiph),
        "ebml" => Some(LacingMode::Ebml),
        "fixed" => Some(LacingMode::Fixed),
        _ => None,
    }
}

/// A number or a symbolic name from a table.
fn lookup(table: &[NamedValue], text: &str) -> Option<u64> {
    let entry = match number(text) {
        Some(value) => table.iter().find(|entry| entry.value == value),
        None => table.iter().find(|entry| entry.name == text),
    };
    entry.map(|entry| entry.value)
}

fn boolean(text: &str) -> Option<bool> {
    match text {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn fourcc(text: &str) -> Option<[u8; 4]> {
    text.is_ascii()
        .then(|| text.as_bytes().try_into().ok())
        .flatten()
}

/// `WxH`.
fn dimensions(text: &str) -> Option<(u64, u64)> {
    let (width, height) = text.split_once('x')?;
    Some((positive(width)?, positive(height)?))
}

/// `horizontal,vertical`.
fn pair(text: &str, max: u64) -> Option<(u64, u64)> {
    let [horizontal, vertical] = list(text, number)?;
    (horizontal <= max && vertical <= max).then_some((horizontal, vertical))
}

/// Exactly `N` comma-separated values.
fn list<T, const N: usize>(text: &str, item: fn(&str) -> Option<T>) -> Option<[T; N]> {
    let items = text.split(',').map(item).collect::<Option<Vec<T>>>()?;
    items.try_into().ok()
}

fn positive_ratio(text: &str) -> Option<Ratio> {
    Ratio::parse(text).filter(|ratio| ratio.num() > 0)
}

fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    decode_hex(non_empty(text)?)
}

fn non_empty(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

fn path(text: &str) -> Option<PathBuf> {
    non_empty(text).map(PathBuf::from)
}

/// Digits only.
fn number(text: &str) -> Option<u64> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn positive(text: &str) -> Option<u64> {
    number(text).filter(|&number| number > 0)
}

fn index(text: &str) -> Option<usize> {
    usize::try_from(number(text)?).ok()
}

fn float(text: &str) -> Option<f64> {
    text.parse().ok().filter(|value: &f64| value.is_finite())
}

fn non_negative_float(text: &str) -> Option<f64> {
    float(text).filter(|&value| value >= 0.0)
}

fn invalid(what: &str, text: &str) -> Error {
    Error::Invalid(format!("invalid {what} '{text}'"))
}
