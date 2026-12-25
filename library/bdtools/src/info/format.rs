//! The lines of the element tree.

use std::borrow::Cow;
use std::fmt::Write as _;

use jiff::Timestamp;

use super::{Hexdump, InfoOptions, Positions};
use crate::ebml::{Element, Span, Value};
use crate::matroska::cluster::BlockRecord;
use crate::matroska::schema::{self, ElementId, ids};
use crate::time::format_timestamp;

/// How many bytes of a binary value are printed unless all of them are asked for.
const SHORT_DUMP: usize = 16;

/// Seconds from the Unix epoch to 2001-01-01T00:00:00Z, which EBML dates count from.
const EBML_EPOCH: i128 = 978_307_200;

/// What the text of a value depends on besides the element itself.
#[derive(Clone, Copy)]
pub(super) struct Scope<'a> {
    pub timestamp_scale: u64,
    /// The TrackEntry around the element.
    pub track: Option<TrackScope>,
    /// The content of the SimpleBlock or BlockGroup that is or surrounds the element.
    pub block: Option<&'a BlockRecord>,
}

#[derive(Clone, Copy)]
pub(super) struct TrackScope {
    /// The place among the TrackEntry elements, from 0.
    pub id: usize,
    pub is_video: bool,
}

/// `{indent}+ {name}{: value}{ at POS}{ size TOTAL}{ data size DATA}`; the last three only for
/// elements that have a `span`.
pub(super) fn tree_line(
    level: usize,
    name: &str,
    value: Option<&str>,
    span: Option<&Span>,
    opts: &InfoOptions,
) -> String {
    let mut line = String::new();
    if level > 0 {
        line.push('|');
        line.extend(std::iter::repeat_n(' ', level - 1));
    }
    line.push_str("+ ");
    line.push_str(name);
    if let Some(value) = value {
        line.push_str(": ");
        line.push_str(value);
    }
    let Some(span) = span else {
        return line;
    };
    match opts.positions {
        Positions::None => {}
        Positions::Decimal => push(&mut line, format_args!(" at {}", span.pos)),
        Positions::Hex => push(&mut line, format_args!(" at 0x{:x}", span.pos)),
    }
    if opts.sizes {
        match span.size {
            Some(size) => {
                let total = u64::from(span.header_len) + size;
                push(&mut line, format_args!(" size {total} data size {size}"));
            }
            None => line.push_str(" size unknown"),
        }
    }
    line
}

/// The schema name of an element.
pub(super) fn element_name(id: ElementId) -> Cow<'static, str> {
    match schema::def(id) {
        Some(def) => Cow::Borrowed(def.name),
        None => Cow::Owned(format!("Unknown element 0x{:X}", id.0)),
    }
}

/// The text of the value; `None` for masters.
pub(super) fn value_text(
    element: &Element,
    scope: &Scope<'_>,
    opts: &InfoOptions,
) -> Option<String> {
    match &element.value {
        Value::Master(_) => None,
        Value::Uint(value) => Some(uint_text(element.id, *value, scope)),
        Value::Int(value) => Some(value.to_string()),
        Value::Float(ticks) if element.id == ids::DURATION => {
            // A float of up to 2^63 ns: the cast saturates, so check the range first.
            let ns = ticks * scope.timestamp_scale as f64;
            let in_range = (0.0..i64::MAX as f64).contains(&ns);
            Some(if in_range {
                format_timestamp(ns.round() as i64)
            } else {
                ticks.to_string()
            })
        }
        Value::Float(value) => Some(value.to_string()),
        Value::Text(text) => Some(text.clone()),
        Value::Date(ns) => Some(date_text(*ns)),
        Value::Binary(data) => Some(data_text(element.id, data, scope, opts)),
    }
}

fn uint_text(id: ElementId, value: u64, scope: &Scope<'_>) -> String {
    match id {
        ids::TIMESTAMP | ids::CUE_TIME | ids::CUE_DURATION | ids::BLOCK_DURATION => {
            time_text(value, scope.timestamp_scale)
        }
        ids::CHAPTER_TIME_START | ids::CHAPTER_TIME_END | ids::CODEC_DELAY | ids::SEEK_PRE_ROLL => {
            time_text(value, 1)
        }
        ids::DEFAULT_DURATION => {
            let time = time_text(value, 1);
            if value > 0 && scope.track.is_some_and(|track| track.is_video) {
                format!("{time} ({:.3} fps)", 1e9 / value as f64)
            } else {
                time
            }
        }
        ids::TRACK_NUMBER => match scope.track {
            Some(track) => format!("{value} (track ID {})", track.id),
            None => value.to_string(),
        },
        ids::TRACK_TYPE => format!("{value} ({})", track_type_name(value)),
        _ => value.to_string(),
    }
}

/// `value` times `scale` nanoseconds as a timestamp, or the plain number when that is too large
/// for one.
fn time_text(value: u64, scale: u64) -> String {
    match i64::try_from(u128::from(value) * u128::from(scale)) {
        Ok(ns) => format_timestamp(ns),
        Err(_) => value.to_string(),
    }
}

/// The name of a TrackType.
pub(super) fn track_type_name(track_type: u64) -> &'static str {
    match track_type {
        1 => "video",
        2 => "audio",
        3 => "complex",
        16 => "logo",
        17 => "subtitles",
        18 => "buttons",
        32 => "control",
        33 => "metadata",
        _ => "unknown",
    }
}

fn date_text(ns: i64) -> String {
    let unix_ns = EBML_EPOCH * 1_000_000_000 + i128::from(ns);
    match Timestamp::from_nanosecond(unix_ns) {
        Ok(time) => time.strftime("%Y-%m-%d %H:%M:%S UTC").to_string(),
        Err(_) => ns.to_string(),
    }
}

fn data_text(id: ElementId, data: &[u8], scope: &Scope<'_>, opts: &InfoOptions) -> String {
    match (id, scope.block) {
        (ids::SIMPLE_BLOCK | ids::BLOCK, Some(block)) => block_text(block),
        (ids::FILE_DATA, _) => format!("size {}", data.len()),
        (
            ids::SEGMENT_UUID
            | ids::PREV_UUID
            | ids::NEXT_UUID
            | ids::SEGMENT_FAMILY
            | ids::CHAPTER_SEGMENT_UUID,
            _,
        ) => hex(data, "0x"),
        (ids::SEEK_ID, _) if (1..=4).contains(&data.len()) => {
            let id = data.iter().fold(0, |id, &byte| id << 8 | u32::from(byte));
            format!("0x{id:X} ({})", element_name(ElementId(id)))
        }
        _ => binary_text(data, opts),
    }
}

fn block_text(block: &BlockRecord) -> String {
    let mut text = format!(
        "track {}, {} frame(s), timestamp {}",
        block.track,
        block.frames.len(),
        format_timestamp(block.timestamp)
    );
    if block.simple && block.keyframe {
        text.push_str(", key");
    }
    if block.simple && block.discardable {
        text.push_str(", discardable");
    }
    text
}

fn binary_text(data: &[u8], opts: &InfoOptions) -> String {
    let mut text = format!("length {}, data: ", data.len());
    text.push_str(&dump(data, opts.hexdump == Hexdump::Full, "0x"));
    push_checksum(&mut text, data, opts);
    text
}

/// The value of a `Frame` line.
pub(super) fn frame_text(data: &[u8], opts: &InfoOptions) -> String {
    let mut text = format!("size {}", data.len());
    push_checksum(&mut text, data, opts);
    if opts.hexdump != Hexdump::None {
        text.push_str(" hexdump ");
        text.push_str(&dump(data, opts.hexdump == Hexdump::Full, ""));
    }
    text
}

fn push_checksum(text: &mut String, data: &[u8], opts: &InfoOptions) {
    if opts.checksums {
        push(text, format_args!(" (adler: 0x{:08x})", adler32(data)));
    }
}

/// Like [`hex`], but cut after 16 unless `full`.
fn dump(data: &[u8], full: bool, prefix: &str) -> String {
    if full || data.len() <= SHORT_DUMP {
        return hex(data, prefix);
    }
    hex(&data[..SHORT_DUMP], prefix) + " ..."
}

/// The bytes in hexadecimal, separated by spaces, each with `prefix`.
fn hex(data: &[u8], prefix: &str) -> String {
    let mut text = String::with_capacity(data.len() * (prefix.len() + 3));
    for (i, byte) in data.iter().enumerate() {
        if i > 0 {
            text.push(' ');
        }
        push(&mut text, format_args!("{prefix}{byte:02x}"));
    }
    text
}

fn push(text: &mut String, args: std::fmt::Arguments<'_>) {
    text.write_fmt(args)
        .expect("writing to a String cannot fail");
}

/// The Adler-32 checksum of `data` (RFC 1950).
pub(super) fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    /// The most bytes that can be summed up before `b` could overflow.
    const CHUNK: usize = 5552;
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(CHUNK) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= MODULUS;
        b %= MODULUS;
    }
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOPE: Scope<'_> = Scope {
        timestamp_scale: 1_000_000,
        track: None,
        block: None,
    };

    fn text(element: &Element) -> String {
        value_text(element, &SCOPE, &InfoOptions::default()).unwrap()
    }

    #[test]
    fn adler32_matches_known_values() {
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        // Long enough to overflow without the reduction between chunks; value from zlib.
        assert_eq!(adler32(&[0xFF; 100_000]), 0x149A_302C);
    }

    #[test]
    fn times_are_scaled_where_the_element_is_in_ticks() {
        let ticks = Element::uint(ids::CUE_TIME, 1500);
        assert_eq!(text(&ticks), "00:00:01.500000000");
        let nanoseconds = Element::uint(ids::CODEC_DELAY, 1500);
        assert_eq!(text(&nanoseconds), "00:00:00.000001500");
        let duration = Element::float(ids::DURATION, 1500.5);
        assert_eq!(text(&duration), "00:00:01.500500000");
        let overflow = Element::uint(ids::CUE_TIME, u64::MAX);
        assert_eq!(text(&overflow), "18446744073709551615");
        let overflow = Element::float(ids::DURATION, 1e30);
        assert!(!text(&overflow).contains(':'));
    }

    #[test]
    fn default_duration_shows_the_frame_rate_of_video_only() {
        let element = Element::uint(ids::DEFAULT_DURATION, 41_708_333);
        let with_track = |is_video| {
            let scope = Scope {
                track: Some(TrackScope { id: 0, is_video }),
                ..SCOPE
            };
            value_text(&element, &scope, &InfoOptions::default()).unwrap()
        };
        assert_eq!(with_track(true), "00:00:00.041708333 (23.976 fps)");
        assert_eq!(with_track(false), "00:00:00.041708333");
    }

    #[test]
    fn dates_count_from_2001() {
        assert_eq!(
            text(&Element::date(ids::DATE_UTC, 0)),
            "2001-01-01 00:00:00 UTC"
        );
        assert_eq!(
            text(&Element::date(ids::DATE_UTC, -1_000_000_000)),
            "2000-12-31 23:59:59 UTC"
        );
    }

    #[test]
    fn ids_and_uuids_have_their_own_format() {
        let known = Element::binary(ids::SEEK_ID, [0x16, 0x54, 0xAE, 0x6B]);
        assert_eq!(text(&known), "0x1654AE6B (Tracks)");
        let unknown = Element::binary(ids::SEEK_ID, [0x4D, 0xBC]);
        assert_eq!(text(&unknown), "0x4DBC (Unknown element 0x4DBC)");
        let uuid = Element::binary(ids::SEGMENT_UUID, [0x8A, 0x1F, 0]);
        assert_eq!(text(&uuid), "0x8a 0x1f 0x00");
    }

    #[test]
    fn binary_values_are_cut_after_16_bytes() {
        let data: Vec<u8> = (0..17).collect();
        let short = "length 17, data: 0x00 0x01 0x02 0x03 0x04 0x05 0x06 0x07 \
                     0x08 0x09 0x0a 0x0b 0x0c 0x0d 0x0e 0x0f";
        let checksums = InfoOptions {
            checksums: true,
            ..InfoOptions::default()
        };
        assert_eq!(
            binary_text(&data, &checksums),
            format!("{short} ... (adler: 0x{:08x})", adler32(&data))
        );
        let full = InfoOptions {
            hexdump: Hexdump::Full,
            ..InfoOptions::default()
        };
        assert_eq!(binary_text(&data, &full), format!("{short} 0x10"));
        assert!(!binary_text(&data[..16], &checksums).contains("..."));
    }
}
