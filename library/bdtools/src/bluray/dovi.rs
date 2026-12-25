//! Dolby Vision in two layers: the enhancement layer is a video stream of its own on a disc and
//! becomes a part of the frames of the base layer.

use std::collections::VecDeque;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::writer::Frame;
use crate::packetizer::dovi::{Config, block_addition_mapping};

/// The type of the NAL units with the metadata, the "reference processing unit".
const RPU: u8 = 62;
/// The header of a NAL unit of type 63 that wraps a unit of the enhancement layer.
const WRAPPER: [u8; 2] = [0x7E, 0x01];

/// How many pictures of one layer wait for the other layer, about 5 seconds.
const MAX_WAITING: usize = 128;

/// The highest numbers of pixels per second for the levels from 1 on.
const LEVEL_LIMITS: [u64; 10] = [
    22_118_400,
    27_648_000,
    49_766_400,
    62_208_000,
    124_416_000,
    199_065_600,
    248_832_000,
    398_131_200,
    497_664_000,
    995_328_000,
];
const HIGHEST_LEVEL: u8 = 13;

/// The lowest Dolby Vision level for pictures of that many pixels at `num / den` per second.
pub(crate) fn level(pixels: u64, (num, den): (u64, u64)) -> u8 {
    let rate = u128::from(pixels) * u128::from(num);
    let fits = |limit: &u64| rate <= u128::from(*limit) * u128::from(den);
    (1..)
        .zip(&LEVEL_LIMITS)
        .find(|(_, limit)| fits(limit))
        .map_or(HIGHEST_LEVEL, |(level, _)| level)
}

/// The BlockAdditionMappings of a track with both layers. `record` is the
/// `HEVCDecoderConfigurationRecord` of the enhancement layer.
pub(crate) fn mappings(level: u8, record: &[u8]) -> [Element; 2] {
    let config = Config {
        version: (1, 0),
        profile: 7,
        level,
        rpu_present: true,
        enhancement_present: true,
        base_present: true,
        compatibility_id: 6,
        compression: 0,
    };
    let name = "Dolby Vision enhancement-layer HEVC configuration";
    [
        config.mapping(),
        block_addition_mapping(name, b"hvcE", record),
    ]
}

/// Turns the NAL units of an enhancement picture into what is appended to the base picture, with
/// length fields of `length_size` bytes.
pub(crate) fn wrap<'a>(
    units: impl Iterator<Item = &'a [u8]>,
    length_size: usize,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for unit in units {
        let header: &[u8] = if unit[0] >> 1 & 0x3F == RPU {
            &[]
        } else {
            &WRAPPER
        };
        let len = (header.len() + unit.len()).to_be_bytes();
        let (unused, len) = len.split_at(len.len() - length_size);
        if unused.iter().any(|&byte| byte != 0) {
            return Err(Error::Invalid(
                "a unit of the enhancement layer is too long for the base layer".to_owned(),
            ));
        }
        out.extend_from_slice(len);
        out.extend_from_slice(header);
        out.extend_from_slice(unit);
    }
    Ok(out)
}

/// Appends the pictures of the enhancement layer to those of the base layer with the same
/// presentation time.
///
/// Both layers have the same decoding order (one frame has both, so a file cannot express
/// anything else), but one can be ahead of the other. So a picture
/// has no counterpart when one behind it has: a base picture is then passed on as it is, and an
/// enhancement picture is dropped. The same happens when too many pictures wait.
#[derive(Debug, Default)]
pub(crate) struct Merger {
    /// Pictures that wait for their enhancement, with the time for interleaving.
    base: VecDeque<(i64, Frame)>,
    /// Presentation times and wrapped units.
    enhancement: VecDeque<(i64, Vec<u8>)>,
    done: VecDeque<(i64, Frame)>,
    dropped: u64,
    /// No more pictures of either layer will come.
    is_ended: bool,
}

impl Merger {
    pub(crate) fn push_base(&mut self, frames: impl Iterator<Item = (i64, Frame)>) {
        self.base.extend(frames);
        self.merge();
    }

    /// A picture without a time is dropped.
    pub(crate) fn push_enhancement(&mut self, time: Option<i64>, units: Vec<u8>) {
        match time {
            Some(time) => self.enhancement.push_back((time, units)),
            None => self.dropped += 1,
        }
        self.merge();
    }

    /// Notes the end of the enhancement layer, so that no picture waits any longer.
    pub(crate) fn end(&mut self) {
        self.is_ended = true;
        self.merge();
    }

    pub(crate) fn pop(&mut self) -> Option<(i64, Frame)> {
        self.done.pop_front()
    }

    /// How many enhancement pictures had no base picture.
    pub(crate) fn unmatched(&self) -> u64 {
        let left = if self.is_ended {
            self.enhancement.len()
        } else {
            0
        };
        self.dropped + left as u64
    }

    fn merge(&mut self) {
        while let Some((base, enhancement)) = self.first_pair() {
            self.done.extend(self.base.drain(..base));
            self.drop_enhancement(enhancement);
            if let (Some((time, mut frame)), Some((_, units))) =
                (self.base.pop_front(), self.enhancement.pop_front())
            {
                frame.data.extend_from_slice(&units);
                self.done.push_back((time, frame));
            }
        }
        let waiting = if self.is_ended { 0 } else { MAX_WAITING };
        let ready = self.base.len().saturating_sub(waiting);
        self.done.extend(self.base.drain(..ready));
        self.drop_enhancement(self.enhancement.len().saturating_sub(MAX_WAITING));
    }

    /// The positions of the first base picture whose enhancement is there, and of the latter.
    fn first_pair(&self) -> Option<(usize, usize)> {
        let position = |time| {
            self.enhancement
                .iter()
                .position(|&(other, _)| other == time)
        };
        let mut frames = self.base.iter().enumerate();
        frames.find_map(|(i, (_, frame))| Some((i, position(frame.timestamp)?)))
    }

    fn drop_enhancement(&mut self, count: usize) {
        self.enhancement.drain(..count);
        self.dropped += count as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::schema::ids;

    const FILM: (u64, u64) = (24_000, 1001);

    #[test]
    fn levels_depend_on_the_pixel_rate() {
        assert_eq!(level(3840 * 2160, FILM), 6);
        assert_eq!(level(1920 * 1080, FILM), 3);
        assert_eq!(level(3840 * 2160, (60_000, 1001)), 9);
        for (limit, expected) in LEVEL_LIMITS.into_iter().zip(1..) {
            assert_eq!(level(limit, (1, 1)), expected);
            let next = if expected == 10 { 13 } else { expected + 1 };
            assert_eq!(level(limit + 1, (1, 1)), next);
            // A fraction above the limit.
            assert_eq!(level(limit * 2 + 1, (1, 2)), next);
        }
        assert_eq!(level(u64::MAX, (u64::MAX, 1)), 13);
    }

    #[test]
    fn the_mappings_have_both_records() {
        let [dolby_vision, hevc] = mappings(6, b"record");
        let mut record = [0; 24];
        record[..5].copy_from_slice(&[1, 0, 0x0E, 0x37, 0x60]);
        let expected = |name, four_cc: u64, record: &[u8]| {
            Element::master(
                ids::BLOCK_ADDITION_MAPPING,
                vec![
                    Element::text(ids::BLOCK_ADD_ID_NAME, name),
                    Element::uint(ids::BLOCK_ADD_ID_TYPE, four_cc),
                    Element::binary(ids::BLOCK_ADD_ID_EXTRA_DATA, record),
                ],
            )
        };
        let name = "Dolby Vision configuration";
        assert_eq!(dolby_vision, expected(name, 0x6476_6343, &record));
        let name = "Dolby Vision enhancement-layer HEVC configuration";
        assert_eq!(hevc, expected(name, 0x6876_6345, b"record"));
    }

    #[test]
    fn all_units_but_the_metadata_are_wrapped() {
        let units = [&[0x26, 1, 0xAA][..], &[0x7C, 1, 0x19]];
        assert_eq!(
            wrap(units.into_iter(), 4).unwrap(),
            [
                0, 0, 0, 5, 0x7E, 1, 0x26, 1, 0xAA, 0, 0, 0, 3, 0x7C, 1, 0x19
            ]
        );
        assert_eq!(
            wrap(units.into_iter(), 2).unwrap(),
            [0, 5, 0x7E, 1, 0x26, 1, 0xAA, 0, 3, 0x7C, 1, 0x19]
        );
        // The wrapper counts.
        let slice = [0x26; 0xFFFE];
        assert!(wrap([&slice[..0xFFFD]].into_iter(), 2).is_ok());
        assert!(wrap([&slice[..]].into_iter(), 2).is_err());
        assert!(wrap([&slice[..]].into_iter(), 4).is_ok());
    }

    fn base(time: i64) -> (i64, Frame) {
        let frame = Frame {
            track: 0,
            timestamp: time,
            duration: None,
            keyframe: false,
            discardable: false,
            data: b"b".to_vec(),
            additions: Vec::new(),
            discard_padding: None,
            codec_state: None,
        };
        (0, frame)
    }

    /// Adds a picture of the base layer, or of the enhancement layer.
    fn add(merger: &mut Merger, is_base: bool, time: i64) {
        if is_base {
            merger.push_base([base(time)].into_iter());
        } else {
            merger.push_enhancement(Some(time), format!("e{time}").into_bytes());
        }
    }

    fn pop_all(merger: &mut Merger) -> Vec<(i64, String)> {
        std::iter::from_fn(|| merger.pop())
            .map(|(_, frame)| {
                let data = String::from_utf8(frame.data).unwrap();
                (frame.timestamp, data)
            })
            .collect()
    }

    fn pairs(times: &[i64]) -> Vec<(i64, String)> {
        let pair = |&time| (time, format!("be{time}"));
        times.iter().map(pair).collect()
    }

    #[test]
    fn either_layer_may_be_ahead() {
        // Decoding order of a group with B-frames.
        let times = [0, 4, 2, 1, 3];
        for first_is_base in [true, false] {
            for lead in 1..=times.len() {
                let mut merger = Merger::default();
                let mut done = Vec::new();
                for i in 0..times.len() + lead {
                    if let Some(&time) = times.get(i) {
                        add(&mut merger, first_is_base, time);
                    }
                    if let Some(&time) = i.checked_sub(lead).and_then(|i| times.get(i)) {
                        add(&mut merger, !first_is_base, time);
                        done.extend(pop_all(&mut merger));
                        // A pair is passed on at once.
                        assert_eq!(done.len(), i + 1 - lead);
                    }
                }
                assert_eq!(done, pairs(&times));
                merger.end();
                assert_eq!(merger.unmatched(), 0);
            }
        }
    }

    #[test]
    fn pictures_without_a_counterpart_do_not_stop_the_others() {
        let mut merger = Merger::default();
        for time in [0, 4, 2] {
            add(&mut merger, true, time);
        }
        // 4 has no enhancement and 9 has no base.
        add(&mut merger, false, 0);
        add(&mut merger, false, 9);
        assert_eq!(pop_all(&mut merger), pairs(&[0]));
        add(&mut merger, false, 2);
        let plain = |time| (time, "b".to_owned());
        assert_eq!(pop_all(&mut merger), [vec![plain(4)], pairs(&[2])].concat());
        assert_eq!(merger.unmatched(), 1);

        add(&mut merger, true, 6);
        add(&mut merger, false, 8);
        merger.push_enhancement(None, Vec::new());
        assert_eq!(pop_all(&mut merger), []);
        merger.end();
        assert_eq!(pop_all(&mut merger), [plain(6)]);
        assert_eq!(merger.unmatched(), 3);
    }

    #[test]
    fn a_missing_layer_does_not_fill_the_memory() {
        let count = MAX_WAITING as i64 + 10;
        let mut merger = Merger::default();
        for time in 0..count {
            add(&mut merger, false, time);
        }
        assert_eq!(merger.enhancement.len(), MAX_WAITING);
        assert_eq!(merger.unmatched(), 10);

        let mut merger = Merger::default();
        for time in 0..count {
            add(&mut merger, true, time);
        }
        assert_eq!(merger.base.len(), MAX_WAITING);
        assert_eq!(pop_all(&mut merger).len(), 10);
        // These are too late, but the next one is not.
        add(&mut merger, false, 8);
        add(&mut merger, false, 9);
        assert_eq!(pop_all(&mut merger), []);
        add(&mut merger, false, 10);
        assert_eq!(pop_all(&mut merger), pairs(&[10]));
        assert_eq!(merger.unmatched(), 2);
    }
}
