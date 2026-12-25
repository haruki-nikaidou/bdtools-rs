use std::collections::BTreeMap;

use super::super::nal::{self, BitReader};
use super::super::vvc::{PPS, Record, SPS, unit_type};
use super::{Picture, complete_count, slice_header};

const PICTURE_HEADER: u8 = 19;

/// The state of the decoding process for the picture order count, section 8.3.1 of the standard.
#[derive(Default)]
pub(in super::super) struct VvcOrder {
    /// The number of bits of a count in the picture header, by the ID of the SPS.
    sps: BTreeMap<u8, u32>,
    /// The ID of the SPS, by that of the PPS.
    pps: BTreeMap<u32, u8>,
    /// The count of the previous picture that all others can refer to.
    previous: i64,
    /// Whether a sequence is open, so that a CRA or GDR picture does not start one.
    in_sequence: bool,
}

#[derive(Clone, Copy)]
struct Header {
    is_reference: bool,
    low: i64,
    count_bits: u32,
}

impl VvcOrder {
    /// Reads the parameter sets, the picture header and the first slice of a packet.
    pub(in super::super) fn read(&mut self, data: &[u8]) -> Option<Picture> {
        let mut picture = None;
        let mut header = None;
        // Only the lowest layer.
        for unit in nal::units(data).filter(|unit| unit[0] & 0x3F == 0) {
            let kind = unit_type(unit);
            match kind {
                SPS => {
                    if let Some((id, count_bits)) = read_sps(&nal::unescape(unit)) {
                        self.sps.insert(id, count_bits);
                    }
                }
                PPS => {
                    if let Some((id, sps)) = read_pps(&nal::unescape(unit)) {
                        self.pps.insert(id, sps);
                    }
                }
                PICTURE_HEADER => {
                    let payload = slice_header(unit);
                    let mut reader = BitReader::new(payload.get(2..)?);
                    header = self.read_header(&mut reader);
                }
                0..=10 if picture.is_none() => {
                    let payload = slice_header(unit);
                    let mut reader = BitReader::new(payload.get(2..)?);
                    let has_header = reader.flag()?;
                    if has_header {
                        header = self.read_header(&mut reader);
                    }
                    picture = Some(self.place(unit, kind, header?));
                }
                // The end of the sequence or of the stream.
                21 | 22 => self.in_sequence = false,
                _ => {}
            }
        }
        picture
    }

    fn read_header(&self, reader: &mut BitReader<'_>) -> Option<Header> {
        let is_random_access = reader.flag()?;
        let is_reference = !reader.flag()?;
        if is_random_access {
            reader.skip(1)?; // ph_gdr_pic_flag
        }
        if reader.flag()? {
            reader.skip(1)?; // ph_intra_slice_allowed_flag
        }
        let sps = self.pps.get(&reader.ue()?)?;
        let count_bits = *self.sps.get(sps)?;
        Some(Header {
            is_reference,
            low: reader.number(count_bits)?,
            count_bits,
        })
    }

    fn place(&mut self, unit: &[u8], kind: u8, header: Header) -> Picture {
        let is_idr = matches!(kind, 7 | 8);
        let starts_sequence = is_idr || !self.in_sequence;
        self.in_sequence = true;
        let count = if starts_sequence {
            header.low
        } else {
            complete_count(self.previous, header.low, header.count_bits)
        };
        let is_leading = matches!(kind, 2 | 3);
        let is_first_sublayer = unit[1] & 7 == 1;
        if is_first_sublayer && header.is_reference && !is_leading {
            self.previous = count;
        }
        Picture {
            starts_sequence,
            count,
        }
    }
}

fn read_sps(payload: &[u8]) -> Option<(u8, u32)> {
    let id = payload.get(2)? >> 4;
    let mut reader = BitReader::new(payload);
    reader.skip(16)?;
    Record::default().read_sps(&mut reader)?;
    // sps_entropy_coding_sync_enabled_flag, sps_entry_point_offsets_present_flag
    reader.skip(2)?;
    let count_bits = u32::from(reader.byte(4)?) + 4;
    (count_bits <= 16).then_some((id, count_bits))
}

fn read_pps(payload: &[u8]) -> Option<(u32, u8)> {
    let mut reader = BitReader::new(payload);
    reader.skip(16)?;
    Some((reader.byte(6)?.into(), reader.byte(4)?))
}
