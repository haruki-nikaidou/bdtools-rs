//! The lines about tracks and frames.

use super::format::{adler32, track_type_name};
use crate::ebml::Element;
use crate::matroska::cluster::{BlockRecord, frame_times};
use crate::matroska::schema::ids;
use crate::matroska::track;
use crate::time::format_timestamp;

/// Describes the track with the ID `id`. A missing element that has a default counts as present.
pub(super) fn track_line(id: usize, entry: &Element) -> String {
    let mut line = format!(
        "Track {}: {}, {}, ID {id}",
        track::number(entry).unwrap_or(0),
        track_type_name(entry.uint_of(ids::TRACK_TYPE).unwrap_or(0)),
        track::codec_id(entry),
    );
    let language = track::language_ietf(entry).unwrap_or_else(|| track::language(entry));
    line += &format!(", language {language}");
    if let Some(duration) = track::default_duration(entry) {
        line += &format!(", default duration {:.3} ms", duration as f64 / 1e6);
    }
    if let Some((width, height)) = track::pixel_dimensions(entry) {
        line += &format!(", pixels {width}x{height}");
    }
    if let Some((width, height)) = track::display_dimensions(entry) {
        line += &format!(", display {width}x{height}");
    }
    if let Some(frequency) = track::sampling_frequency(entry) {
        line += &format!(", {frequency} Hz");
    }
    if let Some(channels) = track::channels(entry) {
        line += &format!(", {channels} channels");
    }
    if let Some(bits) = track::bit_depth(entry) {
        line += &format!(", {bits} bits");
    }
    line
}

/// One line per frame. Sizes and checksums are those of the stored bytes.
pub(super) fn frame_lines(
    block: &BlockRecord,
    default_duration: Option<u64>,
) -> impl Iterator<Item = String> {
    let letter = if block.keyframe {
        'I'
    } else if block.discardable || block.reference_count == 2 {
        'B'
    } else {
        'P'
    };
    frame_times(block, default_duration)
        .into_iter()
        .zip(&block.frames)
        .map(move |((timestamp, duration), frame)| {
            let duration = duration
                .and_then(|duration| i64::try_from(duration).ok())
                .map_or_else(|| "-".to_owned(), format_timestamp);
            format!(
                "{letter} track {}, timestamp {}, duration {duration}, size {}, adler 0x{:08x}",
                block.track,
                format_timestamp(timestamp),
                frame.len(),
                adler32(frame)
            )
        })
}

/// What the blocks of a track add up to.
#[derive(Debug, Default)]
pub(super) struct TrackTotals {
    pub number: u64,
    /// The DefaultDuration in nanoseconds.
    pub default_duration: Option<u64>,
    blocks: u64,
    bytes: u64,
    /// The latest end of a frame in nanoseconds.
    end: i64,
}

impl TrackTotals {
    pub fn new(entry: &Element) -> Self {
        Self {
            number: track::number(entry).unwrap_or(0),
            default_duration: track::default_duration(entry),
            ..Self::default()
        }
    }

    /// For blocks that name a track without a TrackEntry.
    pub fn unlisted(number: u64) -> Self {
        Self {
            number,
            ..Self::default()
        }
    }

    pub fn add(&mut self, block: &BlockRecord) {
        self.blocks += 1;
        for frame in &block.frames {
            self.bytes += frame.len() as u64;
        }
        for (timestamp, duration) in frame_times(block, self.default_duration) {
            let end = timestamp.saturating_add_unsigned(duration.unwrap_or(0));
            self.end = self.end.max(end);
        }
    }

    pub fn line(&self) -> String {
        let seconds = self.end as f64 / 1e9;
        let bit_rate = if self.end > 0 {
            (self.bytes as f64 * 8.0 / seconds).round()
        } else {
            0.0
        };
        format!(
            "Track {}: {} blocks, {} bytes, {seconds:.9} s, {bit_rate} bit/s",
            self.number, self.blocks, self.bytes
        )
    }
}
