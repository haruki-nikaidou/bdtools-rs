//! Values of a TrackEntry. Where the schema has a default, a missing element reads as that.

use crate::ebml::Element;
use crate::matroska::schema::{self, DefaultValue, ElementId, ids};

/// The track types this library handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
    Button,
}

impl TrackKind {
    /// The kind for a TrackType; `None` for the types that have no kind (complex, logo, control,
    /// metadata and unknown ones).
    pub fn from_track_type(track_type: u64) -> Option<Self> {
        match track_type {
            1 => Some(Self::Video),
            2 => Some(Self::Audio),
            17 => Some(Self::Subtitle),
            18 => Some(Self::Button),
            _ => None,
        }
    }

    /// The value of the TrackType element.
    pub fn track_type(self) -> u64 {
        match self {
            Self::Video => 1,
            Self::Audio => 2,
            Self::Subtitle => 17,
            Self::Button => 18,
        }
    }
}

/// The TrackEntry elements of a Tracks element; the place in this order is the track ID.
pub fn entries(tracks: &Element) -> impl Iterator<Item = &Element> {
    tracks.find_all(ids::TRACK_ENTRY)
}

/// The TrackNumber, which blocks and Cues refer to.
pub fn number(entry: &Element) -> Option<u64> {
    entry.uint_of(ids::TRACK_NUMBER)
}

/// The TrackUID, which tags and chapters refer to.
pub fn uid(entry: &Element) -> Option<u64> {
    entry.uint_of(ids::TRACK_UID)
}

pub fn kind(entry: &Element) -> Option<TrackKind> {
    TrackKind::from_track_type(entry.uint_of(ids::TRACK_TYPE)?)
}

/// The CodecID, empty when it is missing.
pub fn codec_id(entry: &Element) -> &str {
    entry.text_of(ids::CODEC_ID).unwrap_or_default()
}

/// The CodecPrivate as stored; see
/// [`compression::decode_codec_private`](crate::matroska::compression::decode_codec_private).
pub fn codec_private(entry: &Element) -> Option<&[u8]> {
    entry.binary_of(ids::CODEC_PRIVATE)
}

pub fn name(entry: &Element) -> Option<&str> {
    entry.text_of(ids::NAME)
}

/// The Language element (ISO 639-2).
pub fn language(entry: &Element) -> &str {
    entry.text_of(ids::LANGUAGE).unwrap_or("eng")
}

/// The LanguageBCP47 element, which takes precedence over Language.
pub fn language_ietf(entry: &Element) -> Option<&str> {
    entry.text_of(ids::LANGUAGE_BCP47)
}

/// The duration of a frame in nanoseconds.
pub fn default_duration(entry: &Element) -> Option<u64> {
    entry
        .uint_of(ids::DEFAULT_DURATION)
        .filter(|&duration| duration > 0)
}

/// The CodecDelay in nanoseconds.
pub fn codec_delay(entry: &Element) -> u64 {
    entry.uint_of(ids::CODEC_DELAY).unwrap_or(0)
}

/// The SeekPreRoll in nanoseconds.
pub fn seek_pre_roll(entry: &Element) -> u64 {
    entry.uint_of(ids::SEEK_PRE_ROLL).unwrap_or(0)
}

/// The largest BlockAddID in the blocks of the track.
pub fn max_block_addition_id(entry: &Element) -> u64 {
    entry.uint_of(ids::MAX_BLOCK_ADDITION_ID).unwrap_or(0)
}

/// A Flag… element of the entry; a missing one without a default is `false`.
pub fn flag(entry: &Element, id: ElementId) -> bool {
    match entry.uint_of(id) {
        Some(value) => value != 0,
        None => schema::def(id).is_some_and(|def| def.default == DefaultValue::Uint(1)),
    }
}

/// PixelWidth and PixelHeight.
pub fn pixel_dimensions(entry: &Element) -> Option<(u64, u64)> {
    let video = entry.find(ids::VIDEO)?;
    Some((
        video.uint_of(ids::PIXEL_WIDTH)?,
        video.uint_of(ids::PIXEL_HEIGHT)?,
    ))
}

/// DisplayWidth and DisplayHeight. When DisplayUnit says pixels, a missing one is the pixel size
/// without the cropped parts.
pub fn display_dimensions(entry: &Element) -> Option<(u64, u64)> {
    let video = entry.find(ids::VIDEO)?;
    let in_pixels = video.uint_of(ids::DISPLAY_UNIT).unwrap_or(0) == 0;
    let dimension = |display, pixels, crop: [ElementId; 2]| {
        video.uint_of(display).or_else(|| {
            let cropped: u64 = crop
                .iter()
                .map(|&id| video.uint_of(id).unwrap_or(0))
                .fold(0, u64::saturating_add);
            in_pixels
                .then(|| video.uint_of(pixels))
                .flatten()
                .map(|size| size.saturating_sub(cropped))
        })
    };
    Some((
        dimension(
            ids::DISPLAY_WIDTH,
            ids::PIXEL_WIDTH,
            [ids::PIXEL_CROP_LEFT, ids::PIXEL_CROP_RIGHT],
        )?,
        dimension(
            ids::DISPLAY_HEIGHT,
            ids::PIXEL_HEIGHT,
            [ids::PIXEL_CROP_TOP, ids::PIXEL_CROP_BOTTOM],
        )?,
    ))
}

/// The SamplingFrequency in Hz; `None` when the track has no Audio element.
pub fn sampling_frequency(entry: &Element) -> Option<f64> {
    let audio = entry.find(ids::AUDIO)?;
    Some(audio.float_of(ids::SAMPLING_FREQUENCY).unwrap_or(8000.0))
}

/// The number of channels; `None` when the track has no Audio element.
pub fn channels(entry: &Element) -> Option<u64> {
    let audio = entry.find(ids::AUDIO)?;
    Some(audio.uint_of(ids::CHANNELS).unwrap_or(1))
}

pub fn bit_depth(entry: &Element) -> Option<u64> {
    entry.find(ids::AUDIO)?.uint_of(ids::BIT_DEPTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_flags_have_the_schema_default() {
        let entry = Element::master(
            ids::TRACK_ENTRY,
            vec![
                Element::uint(ids::FLAG_ENABLED, 0),
                Element::uint(ids::FLAG_ORIGINAL, 1),
            ],
        );
        assert!(!flag(&entry, ids::FLAG_ENABLED));
        assert!(flag(&entry, ids::FLAG_DEFAULT));
        assert!(!flag(&entry, ids::FLAG_FORCED));
        assert!(flag(&entry, ids::FLAG_ORIGINAL));
        assert!(!flag(&entry, ids::FLAG_COMMENTARY));
    }

    #[test]
    fn missing_display_dimensions_are_the_cropped_pixels() {
        let entry = |mut others: Vec<Element>| {
            others.push(Element::uint(ids::PIXEL_WIDTH, 1920));
            others.push(Element::uint(ids::PIXEL_HEIGHT, 1088));
            Element::master(ids::TRACK_ENTRY, vec![Element::master(ids::VIDEO, others)])
        };
        let cropped = entry(vec![Element::uint(ids::PIXEL_CROP_BOTTOM, 8)]);
        assert_eq!(display_dimensions(&cropped), Some((1920, 1080)));
        let explicit = entry(vec![Element::uint(ids::DISPLAY_WIDTH, 2560)]);
        assert_eq!(display_dimensions(&explicit), Some((2560, 1088)));
        let centimeters = entry(vec![Element::uint(ids::DISPLAY_UNIT, 1)]);
        assert_eq!(display_dimensions(&centimeters), None);
        assert_eq!(pixel_dimensions(&cropped), Some((1920, 1088)));
    }
}
