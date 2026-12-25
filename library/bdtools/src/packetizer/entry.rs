//! The elements of a TrackEntry that do not depend on the codec.

use ffmpeg_next::codec::packet::side_data::Type as SideData;

use super::PacketizerOptions;
use super::dovi;
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::TrackKind;

const SECOND: u64 = 1_000_000_000;

/// An entry with only TrackType and CodecID.
pub(super) fn base(kind: TrackKind, codec_id: &str) -> Element {
    Element::master(
        ids::TRACK_ENTRY,
        vec![
            Element::uint(ids::TRACK_TYPE, kind.track_type()),
            Element::text(ids::CODEC_ID, codec_id),
        ],
    )
}

/// The entry of a video track.
pub(super) fn video(info: &AvStreamInfo, opts: &PacketizerOptions, codec_id: &str) -> Element {
    let mut entry = base(TrackKind::Video, codec_id);
    let default_duration = opts
        .default_duration
        .or_else(|| frame_rate(info).map(|(num, den)| rounded_ratio(SECOND * den, num)));
    if let Some(duration) = default_duration {
        entry.set(Element::uint(ids::DEFAULT_DURATION, duration));
    }

    let mut video = vec![
        Element::uint(ids::PIXEL_WIDTH, info.width.into()),
        Element::uint(ids::PIXEL_HEIGHT, info.height.into()),
    ];
    if let (num @ 1.., den @ 1..) = info.sar
        && num != den
    {
        let width = u64::from(info.width) * u64::from(num.unsigned_abs());
        let width = rounded_ratio(width, den.unsigned_abs().into());
        video.push(Element::uint(ids::DISPLAY_WIDTH, width.max(1)));
        video.push(Element::uint(ids::DISPLAY_HEIGHT, info.height.into()));
    }
    video.extend(field_order(info.field_order));
    let colour = colour(info);
    if !colour.is_empty() {
        video.push(Element::master(ids::COLOUR, colour));
    }
    entry.set(Element::master(ids::VIDEO, video));
    add_hdr(&mut entry, &Hdr::from_side_data(info));

    let config = side_data(info, SideData::DOVI_CONF).and_then(dovi::Config::from_side_data);
    if let Some(config) = config {
        entry.children_mut().push(config.mapping());
    }
    entry
}

/// The entry of an audio track.
pub(super) fn audio(info: &AvStreamInfo, codec_id: &str) -> Element {
    let mut entry = base(TrackKind::Audio, codec_id);
    if info.frame_size > 0 {
        let duration = samples_to_ns(info.frame_size.into(), info.sample_rate);
        entry.set(Element::uint(ids::DEFAULT_DURATION, duration));
    }
    if info.initial_padding > 0 {
        entry.set(Element::uint(ids::CODEC_DELAY, codec_delay(info)));
    }
    let mut audio = vec![
        Element::float(ids::SAMPLING_FREQUENCY, info.sample_rate.into()),
        Element::uint(ids::CHANNELS, info.channels.into()),
    ];
    if let Ok(bits @ 1..) = u64::try_from(info.bits_per_raw_sample) {
        audio.push(Element::uint(ids::BIT_DEPTH, bits));
    }
    entry.set(Element::master(ids::AUDIO, audio));
    entry
}

/// Replaces an element inside the Video or Audio element of an entry.
pub(super) fn set_in(entry: &mut Element, master: ElementId, child: Element) {
    let mut children = entry.children_mut().iter_mut();
    if let Some(master) = children.find(|element| element.id == master) {
        master.set(child);
    }
}

/// The time the decoder needs before the first sample, in nanoseconds. Matroska timestamps are
/// that much later than the real ones.
pub(super) fn codec_delay(info: &AvStreamInfo) -> u64 {
    samples_to_ns(info.initial_padding.into(), info.sample_rate)
}

pub(super) fn samples_to_ns(samples: u64, sample_rate: u32) -> u64 {
    rounded_ratio(samples * SECOND, sample_rate.into())
}

/// The frame rate the stream states: the average one, else the base rate.
pub(super) fn frame_rate(info: &AvStreamInfo) -> Option<(u64, u64)> {
    [info.avg_frame_rate, info.r_frame_rate]
        .into_iter()
        .find_map(|(num, den)| {
            let num = u64::try_from(num).ok().filter(|&num| num > 0)?;
            let den = u64::try_from(den).ok().filter(|&den| den > 0)?;
            Some((num, den))
        })
}

/// The data of the first side data of a kind that applies to the whole stream.
fn side_data(info: &AvStreamInfo, wanted: SideData) -> Option<&[u8]> {
    info.side_data
        .iter()
        .find(|(kind, _)| *kind == wanted)
        .map(|(_, data)| data.as_slice())
}

/// `num / den`, 0 when `den` is 0.
pub(super) fn rounded_ratio(num: u64, den: u64) -> u64 {
    match den {
        0 => 0,
        den => num.saturating_add(den / 2) / den,
    }
}

/// FlagInterlaced and FieldOrder for an `AVFieldOrder`.
fn field_order(value: i32) -> Vec<Element> {
    const INTERLACED: u64 = 1;
    const PROGRESSIVE: u64 = 2;
    let order = match value {
        1 => return vec![Element::uint(ids::FLAG_INTERLACED, PROGRESSIVE)],
        // The field that is stored and shown first: top and top, bottom and bottom, top and
        // bottom, bottom and top.
        2 => 1,
        3 => 6,
        4 => 9,
        5 => 14,
        _ => return Vec::new(),
    };
    vec![
        Element::uint(ids::FLAG_INTERLACED, INTERLACED),
        Element::uint(ids::FIELD_ORDER, order),
    ]
}

/// The children of Colour for the colour fields that are specified. FFmpeg and Matroska use the
/// same numbers, those of ITU-T H.273.
fn colour(info: &AvStreamInfo) -> Vec<Element> {
    const UNSPECIFIED: i32 = 2;
    let mut colour = Vec::new();
    let mut push = |id, value: i32, specified: bool| {
        if let (true, Ok(value)) = (specified, u64::try_from(value)) {
            colour.push(Element::uint(id, value));
        }
    };
    // 0 is RGB for the matrix and reserved for the others.
    let matrix = info.color_space;
    push(ids::MATRIX_COEFFICIENTS, matrix, matrix != UNSPECIFIED);
    push(ids::RANGE, info.color_range, info.color_range > 0);
    let transfer = info.color_trc;
    let specified = transfer > 0 && transfer != UNSPECIFIED;
    push(ids::TRANSFER_CHARACTERISTICS, transfer, specified);
    let primaries = info.color_primaries;
    let specified = primaries > 0 && primaries != UNSPECIFIED;
    push(ids::PRIMARIES, primaries, specified);
    // AVCHROMA_LOC_LEFT, CENTER, TOPLEFT and TOP; 1 is left or top, 2 is half way.
    let siting = match info.chroma_location {
        1 => Some((1, 2)),
        2 => Some((2, 2)),
        3 => Some((1, 1)),
        4 => Some((2, 1)),
        _ => None,
    };
    if let Some((horizontal, vertical)) = siting {
        colour.push(Element::uint(ids::CHROMA_SITING_HORZ, horizontal));
        colour.push(Element::uint(ids::CHROMA_SITING_VERT, vertical));
    }
    colour
}

/// The static HDR metadata of a stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Hdr {
    pub mastering: Option<Mastering>,
    /// MaxCLL and MaxFALL.
    pub light: Option<(u32, u32)>,
}

/// The display a video was made on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Mastering {
    /// x and y of red, green, blue and the white point.
    pub chromaticities: Option<[(f64, f64); 4]>,
    /// The highest and the lowest luminance in cd/m².
    pub luminance: Option<(f64, f64)>,
}

impl Hdr {
    pub(super) fn is_complete(&self) -> bool {
        self.mastering.is_some() && self.light.is_some()
    }

    pub(super) fn from_side_data(info: &AvStreamInfo) -> Self {
        Self {
            mastering: side_data(info, SideData::MasteringDisplayMetadata)
                .and_then(mastering_from_side_data),
            light: side_data(info, SideData::ContentLightLevel).and_then(|data| {
                let max_cll = data.first_chunk()?;
                let max_fall = data.get(4..)?.first_chunk()?;
                Some((u32::from_ne_bytes(*max_cll), u32::from_ne_bytes(*max_fall)))
            }),
        }
    }
}

/// Reads an `AVMasteringDisplayMetadata`: the primaries, the white point, the lowest and the
/// highest luminance as fractions, then a flag for the first two and one for the others.
fn mastering_from_side_data(data: &[u8]) -> Option<Mastering> {
    let (numbers, _) = data.as_chunks::<4>();
    let numbers: Vec<i32> = numbers.iter().map(|&n| i32::from_ne_bytes(n)).collect();
    let &[ref fractions @ .., has_primaries, has_luminance] = numbers.as_slice() else {
        return None;
    };
    let (fractions, _) = fractions.as_chunks::<2>();
    let values: Vec<f64> = fractions
        .iter()
        .map(|&[num, den]| match den {
            0 => 0.0,
            den => f64::from(num) / f64::from(den),
        })
        .collect();
    let &[rx, ry, gx, gy, bx, by, wx, wy, min, max] = values.as_slice() else {
        return None;
    };
    Some(Mastering {
        chromaticities: (has_primaries != 0).then_some([(rx, ry), (gx, gy), (bx, by), (wx, wy)]),
        luminance: (has_luminance != 0).then_some((max, min)),
    })
}

/// Puts the known values into the Colour element of a video entry.
pub(super) fn add_hdr(entry: &mut Element, hdr: &Hdr) {
    let mut children = Vec::new();
    if let Some((max_cll, max_fall)) = hdr.light {
        // 0 stands for unknown.
        for (id, value) in [(ids::MAX_CLL, max_cll), (ids::MAX_FALL, max_fall)] {
            if value > 0 {
                children.push(Element::uint(id, value.into()));
            }
        }
    }
    if let Some(mastering) = &hdr.mastering {
        let mut values = Vec::new();
        if let Some([(rx, ry), (gx, gy), (bx, by), (wx, wy)]) = mastering.chromaticities {
            values.extend([
                Element::float(ids::PRIMARY_R_CHROMATICITY_X, rx),
                Element::float(ids::PRIMARY_R_CHROMATICITY_Y, ry),
                Element::float(ids::PRIMARY_G_CHROMATICITY_X, gx),
                Element::float(ids::PRIMARY_G_CHROMATICITY_Y, gy),
                Element::float(ids::PRIMARY_B_CHROMATICITY_X, bx),
                Element::float(ids::PRIMARY_B_CHROMATICITY_Y, by),
                Element::float(ids::WHITE_POINT_CHROMATICITY_X, wx),
                Element::float(ids::WHITE_POINT_CHROMATICITY_Y, wy),
            ]);
        }
        if let Some((max, min)) = mastering.luminance {
            values.push(Element::float(ids::LUMINANCE_MAX, max));
            values.push(Element::float(ids::LUMINANCE_MIN, min));
        }
        if !values.is_empty() {
            children.push(Element::master(ids::MASTERING_METADATA, values));
        }
    }
    if children.is_empty() {
        return;
    }
    let mut colour = entry
        .find(ids::VIDEO)
        .and_then(|video| video.find(ids::COLOUR))
        .cloned()
        .unwrap_or_else(|| Element::master(ids::COLOUR, Vec::new()));
    for child in children {
        colour.set(child);
    }
    set_in(entry, ids::VIDEO, colour);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packetizer::testing::{audio_info, video_info};
    use ffmpeg_next::codec::Id;

    fn video_of(info: &AvStreamInfo) -> Element {
        let entry = video(info, &PacketizerOptions::default(), "V_X");
        entry.find(ids::VIDEO).unwrap().clone()
    }

    #[test]
    fn a_plain_video_entry_has_only_the_size() {
        let mut info = video_info(Id::VP8);
        let entry = video(&info, &PacketizerOptions::default(), "V_VP8");
        let expected = Element::master(
            ids::TRACK_ENTRY,
            vec![
                Element::uint(ids::TRACK_TYPE, 1),
                Element::text(ids::CODEC_ID, "V_VP8"),
                Element::uint(ids::DEFAULT_DURATION, 41_708_333),
                Element::master(
                    ids::VIDEO,
                    vec![
                        Element::uint(ids::PIXEL_WIDTH, 320),
                        Element::uint(ids::PIXEL_HEIGHT, 240),
                    ],
                ),
            ],
        );
        assert_eq!(entry, expected);

        info.avg_frame_rate = (0, 0);
        info.r_frame_rate = (50, 1);
        let duration = |info: &AvStreamInfo, default_duration| {
            let opts = PacketizerOptions {
                default_duration,
                ..PacketizerOptions::default()
            };
            video(info, &opts, "V_VP8").uint_of(ids::DEFAULT_DURATION)
        };
        assert_eq!(duration(&info, None), Some(20_000_000));
        assert_eq!(duration(&info, Some(7)), Some(7));
        info.r_frame_rate = (0, 0);
        assert_eq!(duration(&info, None), None);
    }

    #[test]
    fn the_display_size_keeps_the_height() {
        let mut info = video_info(Id::H264);
        (info.width, info.height, info.sar) = (720, 576, (64, 45));
        let video = video_of(&info);
        assert_eq!(video.uint_of(ids::DISPLAY_WIDTH), Some(1024));
        assert_eq!(video.uint_of(ids::DISPLAY_HEIGHT), Some(576));
        info.sar = (1, 1);
        assert_eq!(video_of(&info).uint_of(ids::DISPLAY_WIDTH), None);
    }

    #[test]
    fn field_orders_have_their_matroska_numbers() {
        let mut info = video_info(Id::H264);
        let mut numbers = |field_order| {
            info.field_order = field_order;
            let video = video_of(&info);
            (
                video.uint_of(ids::FLAG_INTERLACED),
                video.uint_of(ids::FIELD_ORDER),
            )
        };
        assert_eq!(numbers(0), (None, None));
        assert_eq!(numbers(1), (Some(2), None));
        assert_eq!(numbers(2), (Some(1), Some(1)));
        assert_eq!(numbers(3), (Some(1), Some(6)));
        assert_eq!(numbers(4), (Some(1), Some(9)));
        assert_eq!(numbers(5), (Some(1), Some(14)));
    }

    #[test]
    fn colour_has_the_specified_fields_and_the_side_data() {
        let mut info = video_info(Id::HEVC);
        info.color_primaries = 9;
        info.color_trc = 16;
        info.color_space = 9;
        info.color_range = 1;
        info.chroma_location = 3;
        let fraction = |num: i32, den: i32| [num.to_ne_bytes(), den.to_ne_bytes()].concat();
        let chromaticity = |value| fraction(value, 50_000);
        let mastering = [
            [34_000, 16_000, 13_250, 34_500, 7_500, 3_000, 15_635, 16_450]
                .map(chromaticity)
                .concat(),
            fraction(1, 10_000),
            fraction(10_000_000, 10_000),
            1_i32.to_ne_bytes().to_vec(),
            1_i32.to_ne_bytes().to_vec(),
        ]
        .concat();
        let light = [1000_u32.to_ne_bytes(), 400_u32.to_ne_bytes()].concat();
        info.side_data = vec![
            (SideData::MasteringDisplayMetadata, mastering),
            (SideData::ContentLightLevel, light),
        ];
        let expected = Element::master(
            ids::COLOUR,
            vec![
                Element::uint(ids::MATRIX_COEFFICIENTS, 9),
                Element::uint(ids::RANGE, 1),
                Element::uint(ids::TRANSFER_CHARACTERISTICS, 16),
                Element::uint(ids::PRIMARIES, 9),
                Element::uint(ids::CHROMA_SITING_HORZ, 1),
                Element::uint(ids::CHROMA_SITING_VERT, 1),
                Element::uint(ids::MAX_CLL, 1000),
                Element::uint(ids::MAX_FALL, 400),
                Element::master(
                    ids::MASTERING_METADATA,
                    vec![
                        Element::float(ids::PRIMARY_R_CHROMATICITY_X, 0.68),
                        Element::float(ids::PRIMARY_R_CHROMATICITY_Y, 0.32),
                        Element::float(ids::PRIMARY_G_CHROMATICITY_X, 0.265),
                        Element::float(ids::PRIMARY_G_CHROMATICITY_Y, 0.69),
                        Element::float(ids::PRIMARY_B_CHROMATICITY_X, 0.15),
                        Element::float(ids::PRIMARY_B_CHROMATICITY_Y, 0.06),
                        Element::float(ids::WHITE_POINT_CHROMATICITY_X, 0.3127),
                        Element::float(ids::WHITE_POINT_CHROMATICITY_Y, 0.329),
                        Element::float(ids::LUMINANCE_MAX, 1000.0),
                        Element::float(ids::LUMINANCE_MIN, 0.0001),
                    ],
                ),
            ],
        );
        assert_eq!(video_of(&info).find(ids::COLOUR), Some(&expected));
    }

    #[test]
    fn an_audio_entry_has_the_delay_and_the_frame_duration() {
        let mut info = audio_info(Id::AC3);
        info.frame_size = 1536;
        info.initial_padding = 312;
        info.bits_per_raw_sample = 24;
        let expected = Element::master(
            ids::TRACK_ENTRY,
            vec![
                Element::uint(ids::TRACK_TYPE, 2),
                Element::text(ids::CODEC_ID, "A_AC3"),
                Element::uint(ids::DEFAULT_DURATION, 32_000_000),
                Element::uint(ids::CODEC_DELAY, 6_500_000),
                Element::master(
                    ids::AUDIO,
                    vec![
                        Element::float(ids::SAMPLING_FREQUENCY, 48000.0),
                        Element::uint(ids::CHANNELS, 2),
                        Element::uint(ids::BIT_DEPTH, 24),
                    ],
                ),
            ],
        );
        assert_eq!(audio(&info, "A_AC3"), expected);
    }
}
