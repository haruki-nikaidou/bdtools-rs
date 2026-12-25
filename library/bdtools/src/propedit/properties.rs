//! The properties that can be set by name, and how their values are written.

use std::fmt::Write as _;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::info::date_from_timestamp;
use crate::matroska::schema::{self, ElementId, Kind, ids};
use crate::matroska::track::TrackKind;

/// The groups of properties, by the headers that have them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The Info element.
    Info,
    /// Every TrackEntry.
    Track,
    /// The TrackEntry of a video track.
    VideoTrack,
    /// The TrackEntry of an audio track.
    AudioTrack,
}

/// What a value has to look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Uint,
    Int,
    Float,
    /// `yes`, `true`, `1`, `no`, `false` or `0`, stored as an unsigned integer.
    Bool,
    Text,
    /// ISO 8601.
    Date,
    /// 16 bytes in hexadecimal.
    Uid,
    /// Any number of bytes in hexadecimal.
    Binary,
}

impl ValueType {
    /// The name in the list of properties.
    fn name(self) -> &'static str {
        match self {
            Self::Uint => "unsigned integer",
            Self::Int => "signed integer",
            Self::Float => "floating-point number",
            Self::Bool => "boolean",
            Self::Text => "string",
            Self::Date => "date and time",
            Self::Uid => "128-bit UID in hexadecimal",
            Self::Binary => "binary in hexadecimal",
        }
    }
}

/// An element that can be edited by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Property {
    pub name: &'static str,
    pub target: Target,
    /// The way from the edited master (Info or TrackEntry) to the element, which comes last.
    pub path: &'static [ElementId],
}

impl Property {
    /// The ID of the edited element.
    pub fn id(&self) -> ElementId {
        self.path[self.path.len() - 1]
    }

    pub fn value_type(&self) -> ValueType {
        let kind = schema::def(self.id()).map_or(Kind::Binary, |def| def.kind);
        match kind {
            Kind::Uint if self.name.contains("flag") || self.name == "alpha-mode" => {
                ValueType::Bool
            }
            Kind::Uint => ValueType::Uint,
            Kind::Int => ValueType::Int,
            Kind::Float => ValueType::Float,
            Kind::Ascii | Kind::Utf8 => ValueType::Text,
            Kind::Date => ValueType::Date,
            Kind::Binary if self.name == "projection-private" => ValueType::Binary,
            Kind::Binary | Kind::Master => ValueType::Uid,
        }
    }

    /// Makes the element for a value given as text.
    pub fn parse(&self, value: &str) -> Result<Element, Error> {
        let id = self.id();
        let element = match self.value_type() {
            ValueType::Uint => value.parse().ok().map(|value| Element::uint(id, value)),
            ValueType::Int => value.parse().ok().map(|value| Element::int(id, value)),
            ValueType::Float => value
                .parse()
                .ok()
                .filter(|value: &f64| value.is_finite())
                .map(|value| Element::float(id, value)),
            ValueType::Bool => parse_bool(value).map(|value| Element::uint(id, u64::from(value))),
            ValueType::Text => Some(Element::text(id, value)),
            ValueType::Date => parse_date(value).map(|value| Element::date(id, value)),
            ValueType::Uid => parse_hex(value)
                .filter(|value| value.len() == 16)
                .map(|value| Element::binary(id, value)),
            ValueType::Binary => parse_hex(value).map(|value| Element::binary(id, value)),
        };
        element.ok_or_else(|| {
            Error::Invalid(format!(
                "'{value}' is not a valid value for {} ({})",
                self.name,
                self.value_type().name()
            ))
        })
    }
}

/// Finds a property of the Info element.
pub fn find_info(name: &str) -> Result<Property, Error> {
    find(name, &[Target::Info])
}

/// Finds a property that a track of the given kind has.
pub fn find_track(name: &str, kind: Option<TrackKind>) -> Result<Property, Error> {
    match kind {
        Some(TrackKind::Video) => find(name, &[Target::Track, Target::VideoTrack]),
        Some(TrackKind::Audio) => find(name, &[Target::Track, Target::AudioTrack]),
        Some(TrackKind::Subtitle | TrackKind::Button) | None => find(name, &[Target::Track]),
    }
}

/// `color-…` can also be spelled `colour-…`.
fn find(name: &str, targets: &[Target]) -> Result<Property, Error> {
    let respelled = name
        .strip_prefix("colour-")
        .map(|rest| format!("color-{rest}"));
    let wanted = respelled.as_deref().unwrap_or(name);
    all()
        .find(|property| property.name == wanted && targets.contains(&property.target))
        .ok_or_else(|| {
            Error::Invalid(format!(
                "there is no property '{name}' in the edited headers"
            ))
        })
}

/// All properties, grouped by target.
pub fn all() -> impl Iterator<Item = Property> {
    TABLE.iter().flat_map(|&(target, rows)| {
        rows.iter()
            .map(move |&(name, path)| Property { name, target, path })
    })
}

/// The text of `--list-property-names`: a line `{name} | {type} | {element name}` per property,
/// under a heading for every target.
pub fn listing() -> String {
    let mut text = String::new();
    for (target, _) in TABLE {
        let heading = match target {
            Target::Info => "Segment information (--edit info):",
            Target::Track => "\nAll tracks (--edit track:...):",
            Target::VideoTrack => "\nVideo tracks only:",
            Target::AudioTrack => "\nAudio tracks only:",
        };
        text.push_str(heading);
        text.push('\n');
        for property in all().filter(|property| property.target == *target) {
            let kind = property.value_type().name();
            writeln!(text, "{} | {kind} | {}", property.name, property.id())
                .expect("writing to a String cannot fail");
        }
    }
    text
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// An ISO 8601 date and time as an EBML date. Without an offset it is in UTC.
fn parse_date(value: &str) -> Option<i64> {
    let timestamp = match value.parse::<Timestamp>() {
        Ok(timestamp) => timestamp,
        Err(_) => TimeZone::UTC
            .to_timestamp(value.parse::<DateTime>().ok()?)
            .ok()?,
    };
    date_from_timestamp(timestamp)
}

/// Hexadecimal digits; spaces, `-`, `{`, `}` and `0x` do not count.
fn parse_hex(value: &str) -> Option<Vec<u8>> {
    let digits: Vec<u32> = value
        .replace("0x", "")
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '{' | '}'))
        .map(|c| c.to_digit(16))
        .collect::<Option<_>>()?;
    let (pairs, rest) = digits.as_chunks::<2>();
    rest.is_empty().then(|| {
        pairs
            .iter()
            .map(|[high, low]| (high << 4 | low) as u8)
            .collect()
    })
}

/// The name and the path of a property.
type Row = (&'static str, &'static [ElementId]);

const TABLE: &[(Target, &[Row])] = &[
    (Target::Info, INFO),
    (Target::Track, TRACK),
    (Target::VideoTrack, VIDEO),
    (Target::AudioTrack, AUDIO),
];

#[rustfmt::skip]
const INFO: &[Row] = &[
    ("title", &[ids::TITLE]),
    ("date", &[ids::DATE_UTC]),
    ("segment-filename", &[ids::SEGMENT_FILENAME]),
    ("prev-filename", &[ids::PREV_FILENAME]),
    ("next-filename", &[ids::NEXT_FILENAME]),
    ("segment-uid", &[ids::SEGMENT_UUID]),
    ("prev-uid", &[ids::PREV_UUID]),
    ("next-uid", &[ids::NEXT_UUID]),
    ("muxing-application", &[ids::MUXING_APP]),
    ("writing-application", &[ids::WRITING_APP]),
];

#[rustfmt::skip]
const TRACK: &[Row] = &[
    ("track-number", &[ids::TRACK_NUMBER]),
    ("track-uid", &[ids::TRACK_UID]),
    ("flag-commentary", &[ids::FLAG_COMMENTARY]),
    ("flag-default", &[ids::FLAG_DEFAULT]),
    ("flag-enabled", &[ids::FLAG_ENABLED]),
    ("flag-forced", &[ids::FLAG_FORCED]),
    ("flag-hearing-impaired", &[ids::FLAG_HEARING_IMPAIRED]),
    ("flag-original", &[ids::FLAG_ORIGINAL]),
    ("flag-text-descriptions", &[ids::FLAG_TEXT_DESCRIPTIONS]),
    ("flag-visual-impaired", &[ids::FLAG_VISUAL_IMPAIRED]),
    ("default-duration", &[ids::DEFAULT_DURATION]),
    ("name", &[ids::NAME]),
    ("language", &[ids::LANGUAGE]),
    ("language-ietf", &[ids::LANGUAGE_BCP47]),
    ("codec-id", &[ids::CODEC_ID]),
    ("codec-name", &[ids::CODEC_NAME]),
    ("codec-delay", &[ids::CODEC_DELAY]),
];

#[rustfmt::skip]
const VIDEO: &[Row] = &[
    ("alpha-mode", &[ids::VIDEO, ids::ALPHA_MODE]),
    ("interlaced", &[ids::VIDEO, ids::FLAG_INTERLACED]),
    ("pixel-width", &[ids::VIDEO, ids::PIXEL_WIDTH]),
    ("pixel-height", &[ids::VIDEO, ids::PIXEL_HEIGHT]),
    ("display-width", &[ids::VIDEO, ids::DISPLAY_WIDTH]),
    ("display-height", &[ids::VIDEO, ids::DISPLAY_HEIGHT]),
    ("display-unit", &[ids::VIDEO, ids::DISPLAY_UNIT]),
    ("pixel-crop-left", &[ids::VIDEO, ids::PIXEL_CROP_LEFT]),
    ("pixel-crop-top", &[ids::VIDEO, ids::PIXEL_CROP_TOP]),
    ("pixel-crop-right", &[ids::VIDEO, ids::PIXEL_CROP_RIGHT]),
    ("pixel-crop-bottom", &[ids::VIDEO, ids::PIXEL_CROP_BOTTOM]),
    ("aspect-ratio-type", &[ids::VIDEO, ids::ASPECT_RATIO_TYPE]),
    ("field-order", &[ids::VIDEO, ids::FIELD_ORDER]),
    ("stereo-mode", &[ids::VIDEO, ids::STEREO_MODE]),
    ("color-matrix-coefficients", &[ids::VIDEO, ids::COLOUR, ids::MATRIX_COEFFICIENTS]),
    ("color-bits-per-channel", &[ids::VIDEO, ids::COLOUR, ids::BITS_PER_CHANNEL]),
    ("chroma-subsample-horizontal", &[ids::VIDEO, ids::COLOUR, ids::CHROMA_SUBSAMPLING_HORZ]),
    ("chroma-subsample-vertical", &[ids::VIDEO, ids::COLOUR, ids::CHROMA_SUBSAMPLING_VERT]),
    ("cb-subsample-horizontal", &[ids::VIDEO, ids::COLOUR, ids::CB_SUBSAMPLING_HORZ]),
    ("cb-subsample-vertical", &[ids::VIDEO, ids::COLOUR, ids::CB_SUBSAMPLING_VERT]),
    ("chroma-siting-horizontal", &[ids::VIDEO, ids::COLOUR, ids::CHROMA_SITING_HORZ]),
    ("chroma-siting-vertical", &[ids::VIDEO, ids::COLOUR, ids::CHROMA_SITING_VERT]),
    ("color-range", &[ids::VIDEO, ids::COLOUR, ids::RANGE]),
    ("color-transfer-characteristics", &[ids::VIDEO, ids::COLOUR, ids::TRANSFER_CHARACTERISTICS]),
    ("color-primaries", &[ids::VIDEO, ids::COLOUR, ids::PRIMARIES]),
    ("max-content-light", &[ids::VIDEO, ids::COLOUR, ids::MAX_CLL]),
    ("max-frame-light", &[ids::VIDEO, ids::COLOUR, ids::MAX_FALL]),
    ("chromaticity-coordinates-red-x", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::PRIMARY_R_CHROMATICITY_X]),
    ("chromaticity-coordinates-red-y", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::PRIMARY_R_CHROMATICITY_Y]),
    ("chromaticity-coordinates-green-x", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::PRIMARY_G_CHROMATICITY_X]),
    ("chromaticity-coordinates-green-y", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::PRIMARY_G_CHROMATICITY_Y]),
    ("chromaticity-coordinates-blue-x", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::PRIMARY_B_CHROMATICITY_X]),
    ("chromaticity-coordinates-blue-y", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::PRIMARY_B_CHROMATICITY_Y]),
    ("white-coordinates-x", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::WHITE_POINT_CHROMATICITY_X]),
    ("white-coordinates-y", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::WHITE_POINT_CHROMATICITY_Y]),
    ("max-luminance", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::LUMINANCE_MAX]),
    ("min-luminance", &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA, ids::LUMINANCE_MIN]),
    ("projection-type", &[ids::VIDEO, ids::PROJECTION, ids::PROJECTION_TYPE]),
    ("projection-private", &[ids::VIDEO, ids::PROJECTION, ids::PROJECTION_PRIVATE]),
    ("projection-pose-yaw", &[ids::VIDEO, ids::PROJECTION, ids::PROJECTION_POSE_YAW]),
    ("projection-pose-pitch", &[ids::VIDEO, ids::PROJECTION, ids::PROJECTION_POSE_PITCH]),
    ("projection-pose-roll", &[ids::VIDEO, ids::PROJECTION, ids::PROJECTION_POSE_ROLL]),
];

#[rustfmt::skip]
const AUDIO: &[Row] = &[
    ("sampling-frequency", &[ids::AUDIO, ids::SAMPLING_FREQUENCY]),
    ("output-sampling-frequency", &[ids::AUDIO, ids::OUTPUT_SAMPLING_FREQUENCY]),
    ("channels", &[ids::AUDIO, ids::CHANNELS]),
    ("bit-depth", &[ids::AUDIO, ids::BIT_DEPTH]),
    ("emphasis", &[ids::AUDIO, ids::EMPHASIS]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ebml::Value;

    #[test]
    fn every_path_follows_the_schema() {
        for property in all() {
            let root = match property.target {
                Target::Info => ids::INFO,
                _ => ids::TRACK_ENTRY,
            };
            let mut parent = root;
            for &id in property.path {
                assert!(schema::def(id).unwrap().is_child_of(parent), "{property:?}");
                parent = id;
            }
            let same_name = all().filter(|other| other.name == property.name);
            assert_eq!(same_name.count(), 1, "{property:?}");
        }
    }

    #[test]
    fn every_property_takes_values_of_its_type() {
        let uid = "00112233445566778899aabbccddeeff";
        for property in all() {
            let (good, bad): (&[&str], &[&str]) = match property.value_type() {
                ValueType::Uint => (&["0", "18446744073709551615"], &["", "-1", "1.5", "yes"]),
                ValueType::Int => (&["-1"], &["x"]),
                ValueType::Float => (&["0.708", "-90", "1e3"], &["", "nan", "inf", "1/2"]),
                ValueType::Bool => (&["1", "0", "yes", "No", "true"], &["", "2", "on"]),
                ValueType::Text => (&["", "空"], &[]),
                ValueType::Date => (&["2024-02-29T12:00:00Z"], &["", "2023-02-29T12:00:00Z"]),
                ValueType::Uid => (&[uid], &["", "0011", "zz"]),
                ValueType::Binary => (&["", "0011"], &["001", "zz"]),
            };
            for value in good {
                let element = property.parse(value).unwrap();
                assert_eq!(element.id, property.id());
            }
            for value in bad {
                assert!(property.parse(value).is_err(), "{property:?} {value}");
            }
        }
    }

    #[test]
    fn only_flags_are_boolean() {
        let types = |name: &str| {
            all()
                .find(|property| property.name == name)
                .unwrap()
                .value_type()
        };
        assert_eq!(types("flag-default"), ValueType::Bool);
        assert_eq!(types("alpha-mode"), ValueType::Bool);
        // The element is called FlagInterlaced, but has three values.
        assert_eq!(types("interlaced"), ValueType::Uint);
        assert_eq!(types("projection-private"), ValueType::Binary);
        assert_eq!(types("segment-uid"), ValueType::Uid);
    }

    #[test]
    fn hexadecimal_values_may_be_decorated() {
        let expected: Vec<u8> = (0..16).collect();
        for value in [
            "000102030405060708090a0b0c0d0e0f",
            "{00010203-0405-0607-0809-0A0B0C0D0E0F}",
            "0x00 0x01 0x02 0x03 0x04 0x05 0x06 0x07 0x08 0x09 0x0a 0x0b 0x0c 0x0d 0x0e 0x0f",
        ] {
            let element = find_info("prev-uid").unwrap().parse(value).unwrap();
            assert_eq!(element.as_binary(), Some(&expected[..]), "{value}");
        }
    }

    #[test]
    fn dates_with_and_without_an_offset() {
        let date = |value| find_info("date").unwrap().parse(value).unwrap().value;
        let expected = Value::Date(3_600_500_000_000);
        assert_eq!(date("2001-01-01T01:00:00.5Z"), expected);
        assert_eq!(date("2001-01-01T10:00:00.5+09:00"), expected);
        assert_eq!(date("2001-01-01T01:00:00.5"), expected);
    }

    #[test]
    fn a_property_is_found_only_where_it_exists() {
        assert!(find_info("title").is_ok());
        assert!(find_info("name").is_err());
        assert!(find_track("title", Some(TrackKind::Video)).is_err());
        assert!(find_track("name", None).is_ok());
        assert!(find_track("pixel-width", Some(TrackKind::Video)).is_ok());
        assert!(find_track("pixel-width", Some(TrackKind::Audio)).is_err());
        assert!(find_track("channels", Some(TrackKind::Audio)).is_ok());
        assert!(find_track("channels", Some(TrackKind::Subtitle)).is_err());
        let color = find_track("color-range", Some(TrackKind::Video)).unwrap();
        let colour = find_track("colour-range", Some(TrackKind::Video)).unwrap();
        assert_eq!(color, colour);
    }

    #[test]
    fn the_listing_has_a_row_for_every_property() {
        let text = listing();
        let rows = text.lines().filter(|line| line.contains(" | "));
        assert_eq!(rows.count(), all().count());
        assert!(text.starts_with(
            "Segment information (--edit info):\n\
             title | string | Title\n\
             date | date and time | DateUTC\n"
        ));
        assert!(text.contains(
            "\n\nAudio tracks only:\n\
             sampling-frequency | floating-point number | SamplingFrequency\n"
        ));
        assert!(text.contains("\nflag-default | boolean | FlagDefault\n"));
        assert!(text.contains("\nmax-luminance | floating-point number | LuminanceMax\n"));
    }
}
