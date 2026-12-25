//! H.266 / VVC. The configuration record follows `libavformat/vvc.c` of FFmpeg
//! (LGPL-2.1-or-later).

use super::nal::{self, BitReader, ParameterSets};
use super::order::VvcOrder;
use super::{AvPacket, Codec, Output, Packetizer, PacketizerOptions, boxed, entry, invalid};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

const VPS: u8 = 14;
pub(super) const SPS: u8 = 15;
pub(super) const PPS: u8 = 16;
/// The types of units in the record, in this order: operating points, parameter sets, SEI before
/// and after the picture.
const RECORD_TYPES: [u8; 6] = [12, VPS, SPS, PPS, 23, 24];
/// Units of this type have no count in the record.
const OPERATING_POINTS: u8 = RECORD_TYPES[0];

pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::video(info, opts, "V_MPEGI/ISO/VVC");
    // A record starts with 5 bits that are set.
    if info.extradata.first().is_some_and(|byte| byte >> 3 == 0x1F) {
        let mut out = Output::new(info, entry);
        out.set_private(info.extradata.clone());
        return boxed(out, Vvc::default());
    }
    let mut out = Output::incomplete(info, entry);
    let mut sets = ParameterSets::default();
    look_for_headers(&mut sets, &info.extradata, &mut out)?;
    let mut order = VvcOrder::default();
    order.read(&info.extradata);
    let sets = Some(sets);
    boxed(out, Vvc { sets, order })
}

#[derive(Default)]
struct Vvc {
    /// The parameter sets found so far; `None` when the stream is not a byte stream.
    sets: Option<ParameterSets>,
    order: VvcOrder,
}

impl Codec for Vvc {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        let mut picture = None;
        if let Some(sets) = &mut self.sets {
            if !out.ready {
                look_for_headers(sets, &packet.data, out)?;
            }
            if out.is_reordering(&packet) {
                picture = self.order.read(&packet.data);
            }
            packet.data = nal::to_length_prefixed(&packet.data, |_| true);
        }
        if !packet.data.is_empty() {
            out.push_picture(packet, picture);
        }
        Ok(())
    }
}

/// Completes the entry when `data` brings the last missing parameter set.
fn look_for_headers(sets: &mut ParameterSets, data: &[u8], out: &mut Output) -> Result<(), Error> {
    sets.collect(data, |unit| RECORD_TYPES.contains(&unit_type(unit)));
    let has = |wanted| sets.units().any(|unit| unit_type(unit) == wanted);
    if has(SPS) && has(PPS) {
        let record = configuration_record(sets).ok_or_else(|| invalid("VVC parameter sets"))?;
        out.set_private(record);
        out.ready = true;
    }
    Ok(())
}

/// 0, which is a slice, for a unit without a complete header.
pub(super) fn unit_type(unit: &[u8]) -> u8 {
    unit.get(1).map_or(0, |byte| byte >> 3)
}

/// The fields of the `VVCDecoderConfigurationRecord` of ISO/IEC 14496-15 that come from the
/// parameter sets.
#[derive(Default)]
pub(super) struct Record {
    sublayers: u8,
    chroma_format: u8,
    /// Bits per sample above 8.
    depth: u8,
    /// The largest size of a picture.
    width: u16,
    height: u16,
    profile: Option<Profile>,
}

/// `profile_tier_level()` or, in the record, `VvcPTLRecord`.
#[derive(Clone, Default)]
struct Profile {
    profile: u8,
    high_tier: bool,
    level: u8,
    frame_only: bool,
    multilayer: bool,
    /// The constraint bits, right after the two flags above; one byte when there are none.
    constraints: Vec<u8>,
    /// The levels of the sublayers from the highest to the lowest, without the top one.
    sublayer_levels: Vec<Option<u8>>,
    sub_profiles: Vec<u32>,
}

fn configuration_record(sets: &ParameterSets) -> Option<Vec<u8>> {
    let mut fields = Record::default();
    for unit in sets.units() {
        let payload = nal::unescape(unit);
        let mut reader = BitReader::new(&payload);
        reader.skip(16)?;
        match unit_type(unit) {
            VPS => fields.read_vps(&mut reader)?,
            SPS => fields.read_sps(&mut reader)?,
            _ => {}
        }
    }

    let mut record = vec![0xF8 | 3 << 1 | u8::from(fields.profile.is_some())];
    if let Some(profile) = &fields.profile {
        // The operating point 0 with a constant frame rate.
        let format = u16::from(fields.sublayers) << 4 | 1 << 2 | u16::from(fields.chroma_format);
        record.extend_from_slice(&format.to_be_bytes());
        record.push(fields.depth << 5 | 0x1F);
        profile.write(&mut record)?;
        record.extend_from_slice(&fields.width.to_be_bytes());
        record.extend_from_slice(&fields.height.to_be_bytes());
        record.extend_from_slice(&[0, 0]); // the average frame rate is not known
    }
    let of_type = |wanted| sets.units().filter(move |unit| unit_type(unit) == wanted);
    let present = RECORD_TYPES.map(|unit_type| of_type(unit_type).count());
    record.push(present.iter().map(|&count| u8::from(count > 0)).sum());
    for (unit_type, count) in RECORD_TYPES.into_iter().zip(present) {
        if count == 0 {
            continue;
        }
        record.push(unit_type);
        if unit_type != OPERATING_POINTS {
            record.extend_from_slice(&u16::try_from(count).ok()?.to_be_bytes());
        }
        of_type(unit_type).try_for_each(|unit| nal::write_short_unit(&mut record, unit))?;
    }
    Some(record)
}

impl Record {
    fn read_vps(&mut self, reader: &mut BitReader<'_>) -> Option<()> {
        reader.skip(4)?; // vps_video_parameter_set_id
        let max_layer = reader.byte(6)?;
        let max_sublayer = reader.byte(3).filter(|&layer| layer < 7)?;
        self.sublayers = self.sublayers.max(max_sublayer + 1);

        let same_sublayers = max_layer == 0 || max_sublayer == 0 || reader.flag()?;
        let independent = max_layer == 0 || reader.flag()?;
        for layer in 0..=max_layer {
            reader.skip(6)?; // vps_layer_id
            if layer > 0 && !independent && !reader.flag()? {
                let has_max_ids = reader.flag()?;
                for _ in 0..layer {
                    let is_reference = reader.flag()?;
                    if has_max_ids && is_reference {
                        reader.skip(3)?;
                    }
                }
            }
        }
        let mut profiles = 1;
        if max_layer > 0 {
            let each_layer_is_a_set = independent && reader.flag()?;
            if !each_layer_is_a_set {
                let mode = if independent { 2 } else { reader.byte(2)? };
                if mode == 2 {
                    let layer_sets = reader.byte(8)?;
                    reader.skip((usize::from(layer_sets) + 1) * (usize::from(max_layer) + 1))?;
                }
            }
            profiles = usize::from(reader.byte(8)?) + 1;
        }
        let mut parts = Vec::with_capacity(profiles);
        for i in 0..profiles {
            let has_profile = i == 0 || reader.flag()?;
            let top_sublayer = if same_sublayers {
                max_sublayer
            } else {
                reader.byte(3)?
            };
            parts.push((has_profile, top_sublayer));
        }
        reader.align();
        for (has_profile, top_sublayer) in parts {
            self.merge(Profile::read(reader, has_profile, top_sublayer)?);
        }
        Some(())
    }

    /// Reads up to the bit depth.
    pub(super) fn read_sps(&mut self, reader: &mut BitReader<'_>) -> Option<()> {
        reader.skip(8)?; // the IDs of this set and of the VPS
        let max_sublayer = reader.byte(3).filter(|&layer| layer < 7)?;
        self.sublayers = self.sublayers.max(max_sublayer + 1);
        self.chroma_format = reader.byte(2)?;
        let ctu_bits = reader.byte(2)? + 5;
        if reader.flag()? {
            self.merge(Profile::read(reader, true, max_sublayer)?);
        }
        reader.skip(1)?; // sps_gdr_enabled_flag
        if reader.flag()? {
            reader.skip(1)?; // sps_res_change_in_clvs_allowed_flag
        }
        let width = reader.ue()?;
        let height = reader.ue()?;
        self.width = self.width.max(u16::try_from(width).ok()?);
        self.height = self.height.max(u16::try_from(height).ok()?);
        if reader.flag()? {
            reader.skip_ue(4)?; // the conformance window
        }
        if reader.flag()? {
            skip_subpictures(reader, [width, height], ctu_bits)?;
        }
        self.depth = u8::try_from(reader.ue()?).ok().filter(|&depth| depth < 8)?;
        Some(())
    }

    /// Combines the profiles of several parameter sets into one that covers all.
    fn merge(&mut self, new: Profile) {
        let Some(old) = &mut self.profile else {
            self.profile = Some(new);
            return;
        };
        old.level = if old.high_tier == new.high_tier {
            old.level.max(new.level)
        } else if new.high_tier {
            new.level
        } else {
            old.level
        };
        old.high_tier |= new.high_tier;
        old.profile = old.profile.max(new.profile);
        old.frame_only &= new.frame_only;
        old.multilayer &= new.multilayer;
        old.constraints = new.constraints;
        if new.sublayer_levels.len() >= old.sublayer_levels.len() {
            old.sublayer_levels = new.sublayer_levels;
        }
        if new.sub_profiles.len() >= old.sub_profiles.len() {
            old.sub_profiles = new.sub_profiles;
        }
    }
}

impl Profile {
    fn read(reader: &mut BitReader<'_>, has_profile: bool, max_sublayer: u8) -> Option<Self> {
        let mut profile = Self::default();
        if has_profile {
            profile.profile = reader.byte(7)?;
            profile.high_tier = reader.flag()?;
        }
        profile.level = reader.byte(8)?;
        profile.frame_only = reader.flag()?;
        profile.multilayer = reader.flag()?;
        profile.constraints = vec![0];
        if has_profile {
            if reader.flag()? {
                // 71 bits, the last 7 of them in a byte of their own.
                profile.constraints = (0..8).map(|_| reader.byte(8)).collect::<Option<_>>()?;
                profile.constraints.push(reader.byte(7)?);
                let reserved = reader.byte(8)?;
                reader.skip(reserved.into())?;
            }
            reader.align();
        }
        let present = (0..max_sublayer)
            .map(|_| reader.flag())
            .collect::<Option<Vec<_>>>()?;
        reader.align();
        for present in present {
            let level = if present { Some(reader.byte(8)?) } else { None };
            profile.sublayer_levels.push(level);
        }
        if has_profile {
            let count = reader.byte(8)?;
            for _ in 0..count {
                let sub_profile = u32::try_from(reader.bits(32)?).ok()?;
                profile.sub_profiles.push(sub_profile);
            }
        }
        Some(profile)
    }

    fn write(&self, record: &mut Vec<u8>) -> Option<()> {
        record.push(u8::try_from(self.constraints.len()).ok()? & 0x3F);
        record.push(self.profile << 1 | u8::from(self.high_tier));
        record.push(self.level);
        // The two flags push the constraint bits back; the last byte loses its two highest bits.
        let flags = u8::from(self.frame_only) << 1 | u8::from(self.multilayer);
        let (last, others) = self.constraints.split_last()?;
        let mut carry = flags;
        for byte in others {
            record.push(carry << 6 | byte >> 2);
            carry = byte & 3;
        }
        record.push(carry << 6 | last & 0x3F);
        if !self.sublayer_levels.is_empty() {
            let present = self
                .sublayer_levels
                .iter()
                .fold(0, |bits, level| bits << 1 | u8::from(level.is_some()));
            record.push(present);
        }
        record.extend(self.sublayer_levels.iter().flatten());
        record.push(u8::try_from(self.sub_profiles.len()).ok()?);
        for sub_profile in &self.sub_profiles {
            record.extend_from_slice(&sub_profile.to_be_bytes());
        }
        Some(())
    }
}

/// Skips the description of the subpictures in a sequence parameter set.
fn skip_subpictures(reader: &mut BitReader<'_>, size: [u32; 2], ctu_bits: u8) -> Option<()> {
    let last = reader.ue()?;
    // The bits of a position in CTUs; none when the picture is not larger than a CTU.
    let [x_bits, y_bits] = size.map(|size| {
        let blocks = size.div_ceil(1 << ctu_bits);
        blocks.next_power_of_two().trailing_zeros() as usize
    });
    if last > 0 {
        let independent = reader.flag()?;
        let same_size = reader.flag()?;
        for i in 0..=last {
            if !same_size || i == 0 {
                if i > 0 {
                    reader.skip(x_bits + y_bits)?;
                }
                if i < last {
                    reader.skip(x_bits + y_bits)?;
                }
            }
            if !independent {
                reader.skip(2)?;
            }
        }
    }
    let id_len = reader.ue()? as usize + 1;
    if reader.flag()? && reader.flag()? {
        for _ in 0..=last {
            reader.skip(id_len)?;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests;
