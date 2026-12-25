//! H.265 / HEVC. The configuration record follows `libavformat/hevc.c` of FFmpeg
//! (LGPL-2.1-or-later).

use super::entry::{self, Hdr, Mastering};
use super::nal::{self, BitReader, ParameterSets};
use super::order::HevcOrder;
use super::{
    AvPacket, Codec, Output, Packetizer, PacketizerOptions, boxed, invalid, no_enhancement,
    nominal_frame_rate,
};
use crate::av::stream_info::AvStreamInfo;
use crate::bluray::dovi::{self, Merger};
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::writer::Frame;

pub(super) mod sps;

const VPS: u8 = 32;
pub(super) const SPS: u8 = 33;
pub(super) const PPS: u8 = 34;
const PREFIX_SEI: u8 = 39;
const SUFFIX_SEI: u8 = 40;
/// The types of units in the record, in this order.
const RECORD_TYPES: [u8; 5] = [VPS, SPS, PPS, PREFIX_SEI, SUFFIX_SEI];

/// The frame rate of a stream that does not state it; almost all discs with Dolby Vision have it.
const FILM_RATE: (u64, u64) = (24_000, 1001);

const MASTERING_DISPLAY: u32 = 137;
const CONTENT_LIGHT_LEVEL: u32 = 144;

pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::video(info, opts, "V_MPEGH/ISO/HEVC");
    let mut out = Output::incomplete(info, entry);
    let hdr = Hdr::from_side_data(info);
    let pixels = u64::from(info.width) * u64::from(info.height);
    let frame_rate = nominal_frame_rate(info, opts).unwrap_or(FILM_RATE);
    let mut hevc = Hevc {
        sets: None,
        length_size: 4,
        order: HevcOrder::default(),
        hdr: (!hdr.is_complete()).then_some(hdr),
        has_record: false,
        dolby_vision_level: dovi::level(pixels, frame_rate),
        enhancement: None,
    };
    if has_length_fields(info) {
        hevc.length_size = length_size(&info.extradata);
        hevc.has_record = true;
        out.set_private(info.extradata.clone());
    } else {
        let mut sets = ParameterSets::default();
        sets.collect(&info.extradata, |unit| {
            is_base_layer(unit) && RECORD_TYPES.contains(&unit_type(unit))
        });
        hevc.sets = Some(sets);
        hevc.order.read(&info.extradata);
        hevc.build_record(&mut out)?;
    }
    hevc.update_ready(&mut out);
    boxed(out, hevc)
}

struct Hevc {
    /// The units for the record found so far; `None` when the stream is not a byte stream.
    sets: Option<ParameterSets>,
    /// The bytes of a length field when the stream is not a byte stream.
    length_size: usize,
    order: HevcOrder,
    /// What is known of the HDR metadata while the first keyframe may have more.
    hdr: Option<Hdr>,
    has_record: bool,
    /// The level when there is an enhancement layer.
    dolby_vision_level: u8,
    enhancement: Option<Enhancement>,
}

/// The enhancement layer of Dolby Vision.
struct Enhancement {
    /// The parameter sets found so far; `None` when the stream is not a byte stream.
    sets: Option<ParameterSets>,
    /// The bytes of a length field when the stream is not a byte stream.
    length_size: usize,
    /// Whether the entry has the configuration of the layer.
    has_record: bool,
    merger: Merger,
}

impl Codec for Hevc {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        let data = &packet.data;
        if let Some(sets) = &mut self.sets
            && !self.has_record
        {
            sets.collect(data, |unit| {
                is_base_layer(unit) && matches!(unit_type(unit), VPS | SPS | PPS)
            });
            self.build_record(out)?;
        }
        if packet.key
            && let Some(mut hdr) = self.hdr.take()
        {
            if self.sets.is_some() {
                read_hdr(nal::units(data), &mut hdr);
            } else {
                read_hdr(length_prefixed_units(data, self.length_size), &mut hdr);
            }
            entry::add_hdr(&mut out.entry, &hdr);
        }
        self.update_ready(out);
        let mut picture = None;
        if self.sets.is_some() {
            if out.is_reordering(&packet) {
                picture = self.order.read(data);
            }
            packet.data = nal::to_length_prefixed(data, is_stored);
        }
        if !packet.data.is_empty() {
            out.push_picture(packet, picture);
        }
        Ok(())
    }

    fn flush(&mut self, out: &mut Output) -> Result<(), Error> {
        // There was no keyframe.
        self.hdr = None;
        if let Some(enhancement) = &mut self.enhancement {
            enhancement.merger.end();
        }
        // Without its parameter sets the enhancement layer stays out of the entry.
        out.ready = self.has_record;
        Ok(())
    }

    fn add_enhancement(&mut self, info: &AvStreamInfo, out: &mut Output) -> Result<(), Error> {
        let mut enhancement = Enhancement {
            sets: None,
            length_size: 4,
            has_record: false,
            merger: Merger::default(),
        };
        let record = if has_length_fields(info) {
            enhancement.length_size = length_size(&info.extradata);
            Some(info.extradata.clone())
        } else {
            let sets = enhancement.sets.insert(ParameterSets::default());
            collect_parameter_sets(sets, &info.extradata)?
        };
        self.enhancement = Some(enhancement);
        self.add_mappings(record, out);
        self.update_ready(out);
        Ok(())
    }

    fn push_enhancement(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        let enhancement = self.enhancement.as_mut().ok_or_else(no_enhancement)?;
        let (units, record) = match &mut enhancement.sets {
            Some(sets) => {
                let units = dovi::wrap(nal::units(&packet.data), self.length_size)?;
                let record = if enhancement.has_record {
                    None
                } else {
                    collect_parameter_sets(sets, &packet.data)?
                };
                (units, record)
            }
            None => {
                let units = length_prefixed_units(&packet.data, enhancement.length_size);
                (dovi::wrap(units, self.length_size)?, None)
            }
        };
        let time = packet.pts.or(packet.dts);
        // The caller may not have fetched the frames yet.
        enhancement.merger.push_base(out.queue.drain(..));
        enhancement.merger.push_enhancement(time, units);
        self.add_mappings(record, out);
        self.update_ready(out);
        Ok(())
    }

    fn unmatched_enhancements(&self) -> u64 {
        let enhancement = self.enhancement.as_ref();
        enhancement.map_or(0, |enhancement| enhancement.merger.unmatched())
    }

    fn pop(&mut self, out: &mut Output) -> Option<(i64, Frame)> {
        let Some(enhancement) = &mut self.enhancement else {
            return out.queue.pop_front();
        };
        enhancement.merger.push_base(out.queue.drain(..));
        enhancement.merger.pop()
    }
}

impl Hevc {
    /// Builds the record when all kinds of parameter sets are there.
    fn build_record(&mut self, out: &mut Output) -> Result<(), Error> {
        if let Some(sets) = &self.sets
            && let Some(record) = complete_record(sets)?
        {
            out.set_private(record);
            self.has_record = true;
        }
        Ok(())
    }

    /// Describes both layers in the entry when the record of the enhancement layer is there. This
    /// replaces what the container says about Dolby Vision.
    fn add_mappings(&mut self, record: Option<Vec<u8>>, out: &mut Output) {
        if let (Some(mut record), Some(enhancement)) = (record, &mut self.enhancement) {
            // The units of the layer get the length fields of the base layer.
            if let Some(byte) = record.get_mut(LENGTH_SIZE_POS) {
                *byte = *byte & !3 | (self.length_size as u8 - 1);
            }
            out.entry.remove_all(ids::BLOCK_ADDITION_MAPPING);
            let mappings = dovi::mappings(self.dolby_vision_level, &record);
            out.entry.children_mut().extend(mappings);
            enhancement.has_record = true;
        }
    }

    fn update_ready(&self, out: &mut Output) {
        let enhancement = self.enhancement.as_ref();
        out.ready = self.has_record
            && self.hdr.is_none()
            && enhancement.is_none_or(|enhancement| enhancement.has_record);
    }
}

/// Where a configuration record has the size of the length fields, minus one, in the lowest two
/// bits.
const LENGTH_SIZE_POS: usize = 21;

/// Whether the extradata is a configuration record. The packets have length fields then.
fn has_length_fields(info: &AvStreamInfo) -> bool {
    info.extradata.first() == Some(&1)
}

/// The bytes of a length field according to a configuration record.
fn length_size(record: &[u8]) -> usize {
    let byte = record.get(LENGTH_SIZE_POS);
    byte.map_or(4, |byte| usize::from(byte & 3) + 1)
}

/// Adds the parameter sets of a byte stream. Returns the configuration record when all kinds are
/// there.
fn collect_parameter_sets(sets: &mut ParameterSets, data: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    sets.collect(data, |unit| {
        is_base_layer(unit) && matches!(unit_type(unit), VPS | SPS | PPS)
    });
    complete_record(sets)
}

/// The configuration record when all kinds of parameter sets are there.
fn complete_record(sets: &ParameterSets) -> Result<Option<Vec<u8>>, Error> {
    let has = |wanted| sets.units().any(|unit| unit_type(unit) == wanted);
    if !(has(VPS) && has(SPS) && has(PPS)) {
        return Ok(None);
    }
    let record = configuration_record(sets.units());
    record
        .map(Some)
        .ok_or_else(|| invalid("HEVC parameter sets"))
}

pub(super) fn unit_type(unit: &[u8]) -> u8 {
    unit[0] >> 1 & 0x3F
}

/// Whether the unit has a complete header and does not belong to another view or an alpha layer.
pub(super) fn is_base_layer(unit: &[u8]) -> bool {
    matches!(unit, [first, second, ..] if first & 1 == 0 && second >> 3 == 0)
}

/// Matroska leaves out access unit delimiters, the ends of sequences and streams, and filler
/// data.
fn is_stored(unit: &[u8]) -> bool {
    !matches!(unit_type(unit), 35..=38)
}

/// The units of a packet with length fields; ends at the first field that is wrong.
fn length_prefixed_units(mut data: &[u8], length_size: usize) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (len, rest) = data.split_at_checked(length_size)?;
        let len = len
            .iter()
            .fold(0, |len, &byte| len << 8 | usize::from(byte));
        let (unit, rest) = rest.split_at_checked(len)?;
        data = rest;
        Some(unit)
    })
    .filter(|unit| !unit.is_empty())
}

/// The `HEVCDecoderConfigurationRecord` of ISO/IEC 14496-15 for units with 4 length bytes. The
/// units must have a SPS; those of other types than parameter sets and SEI are left out. `None`
/// when a parameter set is broken.
pub(crate) fn configuration_record<'a>(
    units: impl Iterator<Item = &'a [u8]> + Clone,
) -> Option<Vec<u8>> {
    let fields = sps::Fields::read(units.clone())?;
    let mut record = vec![1];
    let profile = &fields.profile;
    record.push(profile.space << 6 | u8::from(profile.high_tier) << 5 | profile.profile);
    record.extend_from_slice(&profile.compatibility.to_be_bytes());
    record.extend_from_slice(&profile.constraints.to_be_bytes()[2..]);
    record.push(profile.level);
    record.extend_from_slice(&(0xF000 | fields.min_spatial_segmentation).to_be_bytes());
    record.push(0xFC | fields.parallelism);
    record.push(0xFC | fields.chroma_format);
    record.push(0xF8 | fields.luma_depth);
    record.push(0xF8 | fields.chroma_depth);
    // Neither an average nor a constant frame rate is stated.
    record.extend_from_slice(&[0, 0]);
    record.push(fields.temporal_layers << 3 | u8::from(fields.temporal_id_nested) << 2 | 3);

    let of_type = |wanted| units.clone().filter(move |unit| unit_type(unit) == wanted);
    let present = RECORD_TYPES.map(|unit_type| of_type(unit_type).count());
    record.push(present.iter().map(|&count| u8::from(count > 0)).sum());
    for (unit_type, count) in RECORD_TYPES.into_iter().zip(present) {
        if count > 0 {
            record.push(unit_type);
            record.extend_from_slice(&u16::try_from(count).ok()?.to_be_bytes());
            of_type(unit_type).try_for_each(|unit| nal::write_short_unit(&mut record, unit))?;
        }
    }
    Some(record)
}

/// Fills in the HDR metadata that `hdr` lacks from SEI messages.
fn read_hdr<'a>(units: impl Iterator<Item = &'a [u8]>, hdr: &mut Hdr) {
    for unit in units.filter(|unit| unit_type(unit) == PREFIX_SEI) {
        let payload = nal::unescape(unit);
        for (kind, message) in sei_messages(payload.get(2..).unwrap_or_default()) {
            match kind {
                MASTERING_DISPLAY if hdr.mastering.is_none() => {
                    hdr.mastering = mastering_display(message);
                }
                CONTENT_LIGHT_LEVEL if hdr.light.is_none() => {
                    hdr.light = content_light_level(message);
                }
                _ => {}
            }
        }
    }
}

/// The types and payloads of the messages in a SEI unit without its header.
fn sei_messages(mut data: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        // What remains at the end are the trailing bits.
        if data.len() < 2 {
            return None;
        }
        let kind = sei_number(&mut data)?;
        let len = sei_number(&mut data)?;
        let (message, rest) = data.split_at_checked(len as usize)?;
        data = rest;
        Some((kind, message))
    })
}

/// Reads a number that is the sum of bytes up to the first one that is not 255.
fn sei_number(data: &mut &[u8]) -> Option<u32> {
    let mut number = 0_u32;
    loop {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        number = number.checked_add(byte.into())?;
        if byte != 0xFF {
            return Some(number);
        }
    }
}

/// Chromaticities in units of 0.00002 in the order green, blue, red, white; then the highest and
/// the lowest luminance in units of 0.0001 cd/m².
fn mastering_display(message: &[u8]) -> Option<Mastering> {
    let mut reader = BitReader::new(message);
    let mut point = || {
        let x = f64::from(u16::try_from(reader.bits(16)?).ok()?);
        let y = f64::from(u16::try_from(reader.bits(16)?).ok()?);
        Some((x / 50_000.0, y / 50_000.0))
    };
    let [green, blue, red, white] = [point()?, point()?, point()?, point()?];
    let mut luminance = || {
        let value = u32::try_from(reader.bits(32)?).ok()?;
        Some(f64::from(value) / 10_000.0)
    };
    Some(Mastering {
        chromaticities: Some([red, green, blue, white]),
        luminance: Some((luminance()?, luminance()?)),
    })
}

/// MaxCLL and MaxFALL.
fn content_light_level(message: &[u8]) -> Option<(u32, u32)> {
    let &[a, b, c, d] = message.first_chunk()?;
    Some((
        u16::from_be_bytes([a, b]).into(),
        u16::from_be_bytes([c, d]).into(),
    ))
}

#[cfg(test)]
mod tests;
