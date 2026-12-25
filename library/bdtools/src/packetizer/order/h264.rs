use std::collections::BTreeMap;

use super::super::h264::{PPS, SPS, SampleFormat, unit_type};
use super::super::nal::{self, BitReader};
use super::{Picture, complete_count, slice_header};

const SLICE: u8 = 1;
const SLICE_PARTITION: u8 = 2;
const IDR_SLICE: u8 = 5;

/// The state of the decoding process for the picture order count, section 8.2.1 of the standard.
/// A reset within a sequence (memory management operation 5) is not noticed.
#[derive(Default)]
pub(in super::super) struct H264Order {
    sps: BTreeMap<u32, Sps>,
    pps: BTreeMap<u32, Pps>,
    /// The count of the previous reference picture, for [`CountType::Coded`].
    previous: i64,
    frame_num: i64,
    /// What wraps of the frame number add to it.
    frame_num_offset: i64,
}

struct Sps {
    separate_planes: bool,
    frame_num_bits: u32,
    count_type: CountType,
    frames_only: bool,
}

struct Pps {
    sps: u32,
    has_bottom_delta: bool,
}

enum CountType {
    /// The slices have this many bits of the count.
    Coded { bits: u32 },
    /// The count follows from the frame number and a pattern.
    Cycle(Cycle),
    /// Pictures are shown in decoding order.
    DecodingOrder,
}

struct Cycle {
    has_deltas: bool,
    offset_for_non_reference: i64,
    offset_for_bottom: i64,
    offsets: Vec<i64>,
}

impl H264Order {
    /// Reads the parameter sets and the first slice of a packet.
    pub(in super::super) fn read(&mut self, data: &[u8]) -> Option<Picture> {
        for unit in nal::units(data) {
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
                SLICE | SLICE_PARTITION | IDR_SLICE => return self.read_slice(unit),
                _ => {}
            }
        }
        None
    }

    fn read_slice(&mut self, unit: &[u8]) -> Option<Picture> {
        let is_idr = unit_type(unit) == IDR_SLICE;
        let is_reference = unit[0] & 0x60 != 0;
        let payload = slice_header(unit);
        let mut reader = BitReader::new(&payload);
        reader.skip(8)?;
        reader.skip_ue(2)?; // first_mb_in_slice, slice_type
        let pps = self.pps.get(&reader.ue()?)?;
        let sps = self.sps.get(&pps.sps)?;
        if sps.separate_planes {
            reader.skip(2)?; // colour_plane_id
        }
        let frame_num = reader.number(sps.frame_num_bits)?;
        let is_field = !sps.frames_only && reader.flag()?;
        let is_bottom = is_field && reader.flag()?;
        if is_idr {
            reader.ue()?; // idr_pic_id
            self.previous = 0;
            self.frame_num_offset = 0;
        } else if frame_num < self.frame_num {
            self.frame_num_offset += 1 << sps.frame_num_bits;
        }
        self.frame_num = frame_num;
        let frame_num = self.frame_num_offset + frame_num;

        let has_bottom_delta = pps.has_bottom_delta && !is_field;
        let (base, bottom_offset) = match &sps.count_type {
            CountType::Coded { bits } => {
                let count = complete_count(self.previous, reader.number(*bits)?, *bits);
                if is_reference {
                    self.previous = count;
                }
                let delta = if has_bottom_delta { reader.se()? } else { 0 };
                (count, if is_field { 0 } else { delta })
            }
            CountType::Cycle(cycle) => {
                let mut deltas = [0; 2];
                if cycle.has_deltas {
                    deltas[0] = reader.se()?;
                    if has_bottom_delta {
                        deltas[1] = reader.se()?;
                    }
                }
                let base = cycle.expected(frame_num, is_reference) + deltas[0];
                (base, cycle.offset_for_bottom + deltas[1])
            }
            CountType::DecodingOrder => (2 * frame_num - i64::from(!is_reference), 0),
        };
        let count = if is_bottom {
            base + bottom_offset
        } else if is_field {
            base
        } else {
            base.min(base + bottom_offset)
        };
        Some(Picture {
            starts_sequence: is_idr,
            count,
        })
    }
}

impl Cycle {
    /// The count of the top field without the deltas of the slice.
    fn expected(&self, frame_num: i64, is_reference: bool) -> i64 {
        let len = self.offsets.len() as i64;
        let mut frame_num = if len == 0 { 0 } else { frame_num };
        if !is_reference && frame_num > 0 {
            frame_num -= 1;
        }
        let mut count = 0;
        if frame_num > 0 {
            let (cycles, position) = ((frame_num - 1) / len, (frame_num - 1) % len);
            count = cycles * self.offsets.iter().sum::<i64>()
                + self.offsets[..=position as usize].iter().sum::<i64>();
        }
        if !is_reference {
            count += self.offset_for_non_reference;
        }
        count
    }
}

impl Sps {
    fn read(payload: &[u8]) -> Option<(u32, Self)> {
        let mut reader = BitReader::new(payload);
        let format = SampleFormat::read(&mut reader)?;
        if format.is_high_profile {
            reader.skip(1)?; // qpprime_y_zero_transform_bypass_flag
            if reader.flag()? {
                skip_scaling_lists(&mut reader, format.chroma_format)?;
            }
        }
        let bits = |value: u32| Some(value + 4).filter(|&bits| bits <= 16);
        let frame_num_bits = bits(reader.ue()?)?;
        let count_type = match reader.ue()? {
            0 => CountType::Coded {
                bits: bits(reader.ue()?)?,
            },
            1 => CountType::Cycle(Cycle {
                has_deltas: !reader.flag()?,
                offset_for_non_reference: reader.se()?,
                offset_for_bottom: reader.se()?,
                offsets: (0..reader.ue()?.min(255))
                    .map(|_| reader.se())
                    .collect::<Option<_>>()?,
            }),
            _ => CountType::DecodingOrder,
        };
        reader.ue()?; // max_num_ref_frames
        reader.skip(1)?; // gaps_in_frame_num_value_allowed_flag
        reader.skip_ue(2)?; // the size
        let sps = Self {
            separate_planes: format.separate_planes,
            frame_num_bits,
            count_type,
            frames_only: reader.flag()?,
        };
        Some((format.sps_id, sps))
    }
}

fn skip_scaling_lists(reader: &mut BitReader<'_>, chroma_format: u8) -> Option<()> {
    let count = if chroma_format == 3 { 12 } else { 8 };
    for i in 0..count {
        if !reader.flag()? {
            continue;
        }
        let len = if i < 6 { 16 } else { 64 };
        // The rest of a list is left out after a scale of 0.
        let mut scale = 8;
        for _ in 0..len {
            scale = (scale + reader.se()?).rem_euclid(256);
            if scale == 0 {
                break;
            }
        }
    }
    Some(())
}

impl Pps {
    fn read(payload: &[u8]) -> Option<(u32, Self)> {
        let mut reader = BitReader::new(payload);
        reader.skip(8)?;
        let id = reader.ue()?;
        let sps = reader.ue()?;
        reader.skip(1)?; // entropy_coding_mode_flag
        let has_bottom_delta = reader.flag()?;
        Some((
            id,
            Self {
                sps,
                has_bottom_delta,
            },
        ))
    }
}
