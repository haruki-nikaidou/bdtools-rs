//! Values of the Info element.

use jiff::Timestamp;

use crate::ebml::Element;
use crate::matroska::schema::{ElementId, ids};

const DEFAULT_TIMESTAMP_SCALE: u64 = 1_000_000;

/// Nanoseconds from the Unix epoch to 2001-01-01T00:00:00Z, which EBML dates count from.
const EBML_EPOCH: i128 = 978_307_200 * 1_000_000_000;

/// The point in time of an EBML date; `None` when it is out of range.
pub fn timestamp_from_date(date: i64) -> Option<Timestamp> {
    Timestamp::from_nanosecond(EBML_EPOCH + i128::from(date)).ok()
}

/// The EBML date of a point in time; `None` when it is out of range (about 1708 to 2293).
pub fn date_from_timestamp(timestamp: Timestamp) -> Option<i64> {
    i64::try_from(timestamp.as_nanosecond() - EBML_EPOCH).ok()
}

/// The length of a Segment tick in nanoseconds.
pub fn timestamp_scale(info: &Element) -> u64 {
    info.uint_of(ids::TIMESTAMP_SCALE)
        .filter(|&scale| scale > 0)
        .unwrap_or(DEFAULT_TIMESTAMP_SCALE)
}

/// The Duration in nanoseconds.
pub fn duration(info: &Element) -> Option<u64> {
    let ticks = info.float_of(ids::DURATION)?;
    Some((ticks * timestamp_scale(info) as f64).round() as u64)
}

pub fn title(info: &Element) -> Option<&str> {
    info.text_of(ids::TITLE)
}

pub fn muxing_app(info: &Element) -> Option<&str> {
    info.text_of(ids::MUXING_APP)
}

pub fn writing_app(info: &Element) -> Option<&str> {
    info.text_of(ids::WRITING_APP)
}

/// The DateUTC in nanoseconds since 2001-01-01T00:00:00Z.
pub fn date_utc(info: &Element) -> Option<i64> {
    info.date_of(ids::DATE_UTC)
}

pub fn segment_uuid(info: &Element) -> Option<[u8; 16]> {
    uuid(info, ids::SEGMENT_UUID)
}

pub fn prev_uuid(info: &Element) -> Option<[u8; 16]> {
    uuid(info, ids::PREV_UUID)
}

pub fn next_uuid(info: &Element) -> Option<[u8; 16]> {
    uuid(info, ids::NEXT_UUID)
}

fn uuid(info: &Element, id: ElementId) -> Option<[u8; 16]> {
    info.binary_of(id)?.try_into().ok()
}
