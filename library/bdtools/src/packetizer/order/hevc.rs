use std::collections::BTreeMap;

use super::super::hevc::sps::{Fields, SpsHead};
use super::super::hevc::{PPS, SPS, is_base_layer, unit_type};
use super::super::nal::{self, BitReader};
use super::{Picture, complete_count, slice_header};

/// The state of the decoding process for the picture order count, section 8.3.1 of the standard.
#[derive(Default)]
pub(in super::super) struct HevcOrder {
    sps: BTreeMap<u32, Sps>,
    pps: BTreeMap<u32, Pps>,
    /// The count of the previous picture that all others can refer to.
    previous: i64,
    /// Whether a sequence is open, so that a CRA picture does not start one.
    in_sequence: bool,
}

struct Sps {
    separate_planes: bool,
    count_bits: u32,
}

struct Pps {
    sps: u32,
    has_output_flag: bool,
    extra_bits: usize,
}

impl HevcOrder {
    /// Reads the parameter sets and the first slice of a packet.
    pub(in super::super) fn read(&mut self, data: &[u8]) -> Option<Picture> {
        let mut picture = None;
        for unit in nal::units(data).filter(|unit| is_base_layer(unit)) {
            match unit_type(unit) {
                SPS => {
                    if let Some((id, sps)) = Sps::read(&nal::unescape(unit)) {
                        self.sps.insert(id, sps);
                    }
                }
                PPS => {
                    if let Some((id, pps)) = Pps::read(&nal::unescape(unit)) {
                        self.pps.insert(id, pps);
                    }
                }
                0..=9 | 16..=21 if picture.is_none() => picture = self.read_slice(unit),
                // The end of the sequence or of the stream.
                36 | 37 => self.in_sequence = false,
                _ => {}
            }
        }
        picture
    }

    fn read_slice(&mut self, unit: &[u8]) -> Option<Picture> {
        let kind = unit_type(unit);
        let payload = slice_header(unit);
        let mut reader = BitReader::new(&payload);
        reader.skip(16)?;
        if !reader.flag()? {
            return None; // not the first slice of the picture
        }
        let is_random_access = kind >= 16;
        if is_random_access {
            reader.skip(1)?; // no_output_of_prior_pics_flag
        }
        let pps = self.pps.get(&reader.ue()?)?;
        let sps = self.sps.get(&pps.sps)?;
        reader.skip(pps.extra_bits)?;
        reader.ue()?; // slice_type
        if pps.has_output_flag {
            reader.skip(1)?;
        }
        if sps.separate_planes {
            reader.skip(2)?; // colour_plane_id
        }
        let is_idr = matches!(kind, 19 | 20);
        let low = if is_idr {
            0
        } else {
            reader.number(sps.count_bits)?
        };
        let starts_sequence = !self.in_sequence || (is_random_access && kind != 21);
        self.in_sequence = true;
        let count = if starts_sequence {
            low
        } else {
            complete_count(self.previous, low, sps.count_bits)
        };
        // Leading pictures and those of a sub-layer that others do not refer to do not count.
        let is_first_sub_layer = unit[1] & 7 == 1;
        if is_first_sub_layer && !matches!(kind, 0 | 2 | 4 | 6..=9) {
            self.previous = count;
        }
        Some(Picture {
            starts_sequence,
            count,
        })
    }
}

impl Sps {
    fn read(payload: &[u8]) -> Option<(u32, Self)> {
        let mut reader = BitReader::new(payload.get(2..)?);
        let (
            _,
            SpsHead {
                id,
                separate_planes,
            },
        ) = Fields::read_sps(&mut reader)?;
        let count_bits = Some(reader.ue()? + 4).filter(|&bits| bits <= 16)?;
        Some((
            id,
            Self {
                separate_planes,
                count_bits,
            },
        ))
    }
}

impl Pps {
    fn read(payload: &[u8]) -> Option<(u32, Self)> {
        let mut reader = BitReader::new(payload);
        reader.skip(16)?;
        let id = reader.ue()?;
        let sps = reader.ue()?;
        reader.skip(1)?; // dependent_slice_segments_enabled_flag
        let pps = Self {
            sps,
            has_output_flag: reader.flag()?,
            extra_bits: reader.byte(3)?.into(),
        };
        Some((id, pps))
    }
}
