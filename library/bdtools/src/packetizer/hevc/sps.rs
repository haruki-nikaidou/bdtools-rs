//! The fields of HEVC parameter sets that the configuration record repeats.

use super::super::nal::{self, BitReader};
use super::{PPS, SPS, VPS, unit_type};

/// What the record says about all parameter sets together.
#[derive(Debug, PartialEq)]
pub(in super::super) struct Fields {
    pub profile: Profile,
    pub min_spatial_segmentation: u16,
    /// How the parts of a picture can be decoded in parallel: 0 unknown or mixed, 1 slices,
    /// 2 tiles, 3 wavefronts.
    pub parallelism: u8,
    pub chroma_format: u8,
    /// Bits per sample above 8.
    pub luma_depth: u8,
    pub chroma_depth: u8,
    pub temporal_layers: u8,
    pub temporal_id_nested: bool,
}

/// The general part of `profile_tier_level()`.
#[derive(Debug, Clone, PartialEq)]
pub(in super::super) struct Profile {
    pub space: u8,
    pub high_tier: bool,
    pub profile: u8,
    pub compatibility: u32,
    /// 48 bits.
    pub constraints: u64,
    pub level: u8,
}

/// What only the readers of slice headers need of a SPS.
pub(in super::super) struct SpsHead {
    pub id: u32,
    pub separate_planes: bool,
}

impl Fields {
    /// Reads all parameter sets. `None` when there is no SPS or when one of the needed fields is
    /// missing.
    pub(super) fn read<'a>(units: impl Iterator<Item = &'a [u8]>) -> Option<Self> {
        let mut fields: Option<Self> = None;
        let mut vps_profiles = Vec::new();
        let mut temporal_layers = 0;
        let mut parallelism = 0;
        // Of all sequence parameter sets; `None` as long as none states a value.
        let mut segmentation = None;
        for unit in units {
            let payload = nal::unescape(unit);
            let mut reader = BitReader::new(payload.get(2..)?);
            match unit_type(unit) {
                VPS => {
                    let (layers, profile) = read_vps(&mut reader)?;
                    temporal_layers = temporal_layers.max(layers);
                    vps_profiles.push(profile);
                }
                SPS => {
                    let (mut new, _) = Self::read_sps(&mut reader)?;
                    let max_sub_layer = new.temporal_layers - 1;
                    if let Some(value) = min_spatial_segmentation(&mut reader, max_sub_layer) {
                        segmentation = Some(segmentation.map_or(value, |old: u16| old.min(value)));
                    }
                    if let Some(old) = &fields {
                        new.profile.merge(&old.profile);
                        new.temporal_layers = new.temporal_layers.max(old.temporal_layers);
                    }
                    fields = Some(new);
                }
                PPS => parallelism = read_parallelism(&mut reader).unwrap_or(0),
                _ => {}
            }
        }
        let mut fields = fields?;
        for profile in &vps_profiles {
            fields.profile.merge(profile);
        }
        fields.temporal_layers = fields.temporal_layers.max(temporal_layers);
        if let Some(segmentation @ 1..) = segmentation {
            fields.min_spatial_segmentation = segmentation;
            fields.parallelism = parallelism;
        }
        Some(fields)
    }

    /// Reads a SPS up to the bit depths.
    /// Reads up to `log2_max_pic_order_cnt_lsb_minus4`.
    pub(in super::super) fn read_sps(reader: &mut BitReader<'_>) -> Option<(Self, SpsHead)> {
        reader.skip(4)?; // sps_video_parameter_set_id
        let max_sub_layer = reader.byte(3).filter(|&layer| layer < 7)?;
        let temporal_id_nested = reader.flag()?;
        let profile = Profile::read(reader, max_sub_layer)?;
        let id = reader.ue()?;
        let small = |value: u32, max| u8::try_from(value).ok().filter(|&value| value <= max);
        let chroma_format = small(reader.ue()?, 3)?;
        let separate_planes = chroma_format == 3 && reader.flag()?;
        reader.skip_ue(2)?; // the size
        if reader.flag()? {
            reader.skip_ue(4)?; // the conformance window
        }
        let fields = Self {
            profile,
            min_spatial_segmentation: 0,
            parallelism: 0,
            chroma_format,
            luma_depth: small(reader.ue()?, 7)?,
            chroma_depth: small(reader.ue()?, 7)?,
            temporal_layers: max_sub_layer + 1,
            temporal_id_nested,
        };
        let head = SpsHead {
            id,
            separate_planes,
        };
        Some((fields, head))
    }
}

impl Profile {
    /// Reads `profile_tier_level(1, max_sub_layer)`.
    fn read(reader: &mut BitReader<'_>, max_sub_layer: u8) -> Option<Self> {
        let profile = Self {
            space: reader.byte(2)?,
            high_tier: reader.flag()?,
            profile: reader.byte(5)?,
            compatibility: u32::try_from(reader.bits(32)?).ok()?,
            constraints: reader.bits(48)?,
            level: reader.byte(8)?,
        };
        if max_sub_layer > 0 {
            let mut len = 0;
            for _ in 0..max_sub_layer {
                len += if reader.flag()? { 88 } else { 0 };
                len += if reader.flag()? { 8 } else { 0 };
            }
            reader.skip(2 * (8 - usize::from(max_sub_layer)))?;
            reader.skip(len)?;
        }
        Some(profile)
    }

    /// Changes the profile so that it also covers `other`.
    fn merge(&mut self, other: &Self) {
        if self.high_tier == other.high_tier {
            self.level = self.level.max(other.level);
        } else if other.high_tier {
            self.level = other.level;
        }
        self.high_tier |= other.high_tier;
        self.profile = self.profile.max(other.profile);
        self.compatibility &= other.compatibility;
        self.constraints &= other.constraints;
    }
}

/// The number of temporal layers and the profile.
fn read_vps(reader: &mut BitReader<'_>) -> Option<(u8, Profile)> {
    reader.skip(4 + 2 + 6)?; // the ID, flags for the base layer and the number of layers
    let max_sub_layer = reader.byte(3).filter(|&layer| layer < 7)?;
    reader.skip(1 + 16)?; // temporal ID nesting, reserved bits
    Some((max_sub_layer + 1, Profile::read(reader, max_sub_layer)?))
}

/// The kind of parallelism a PPS allows.
fn read_parallelism(reader: &mut BitReader<'_>) -> Option<u8> {
    reader.skip_ue(2)?; // the IDs of this set and of the SPS
    // dependent slices, output flag, 3 extra bits, sign data hiding, CABAC initialization
    reader.skip(7)?;
    reader.skip_ue(3)?; // reference indices, initial QP
    reader.skip(2)?; // constrained intra prediction, transform skip
    if reader.flag()? {
        reader.ue()?; // diff_cu_qp_delta_depth
    }
    reader.skip_ue(2)?; // chroma QP offsets
    // QP offsets in slices, weighted prediction (2), transform and quantization bypass
    reader.skip(4)?;
    let tiles = reader.flag()?;
    let wavefronts = reader.flag()?;
    Some(match (tiles, wavefronts) {
        (true, true) => 0,
        (false, true) => 3,
        (true, false) => 2,
        (false, false) => 1,
    })
}

/// Reads the rest of a SPS after the bit depths and returns `min_spatial_segmentation_idc`.
/// `None` when it is not there or cannot be read; no value then means no promise.
fn min_spatial_segmentation(reader: &mut BitReader<'_>, max_sub_layer: u8) -> Option<u16> {
    let poc_bits = reader.ue()?.checked_add(4)?.min(16);
    let layers = if reader.flag()? { max_sub_layer + 1 } else { 1 };
    reader.skip_ue(3 * usize::from(layers))?; // the picture buffer for each layer
    reader.skip_ue(6)?; // sizes of coding and transform blocks
    if reader.flag()? && reader.flag()? {
        skip_scaling_lists(reader)?;
    }
    reader.skip(2)?; // asymmetric motion partitions, sample adaptive offset
    if reader.flag()? {
        reader.skip(8)?; // PCM bit depths
        reader.skip_ue(2)?; // PCM block sizes
        reader.skip(1)?; // PCM loop filter
    }
    skip_short_term_sets(reader)?;
    if reader.flag()? {
        let count = reader.ue().filter(|&count| count <= 32)?;
        reader.skip(count as usize * (poc_bits as usize + 1))?;
    }
    reader.skip(2)?; // temporal motion vector prediction, strong intra smoothing
    if !reader.flag()? {
        return None;
    }

    // vui_parameters()
    if reader.flag()? && reader.byte(8)? == 255 {
        reader.skip(32)?; // the sample aspect ratio
    }
    if reader.flag()? {
        reader.skip(1)?; // overscan
    }
    if reader.flag()? {
        reader.skip(4)?; // video format and range
        if reader.flag()? {
            reader.skip(24)?; // colour description
        }
    }
    if reader.flag()? {
        reader.skip_ue(2)?; // chroma location
    }
    reader.skip(3)?; // neutral chroma, field sequence, frame and field information
    if reader.flag()? {
        reader.skip_ue(4)?; // the default display window
    }
    if reader.flag()? {
        reader.skip(64)?; // num_units_in_tick, time_scale
        if reader.flag()? {
            reader.ue()?; // num_ticks_poc_diff_one_minus1
        }
        if reader.flag()? {
            skip_hrd(reader, max_sub_layer)?;
        }
    }
    if !reader.flag()? {
        return None;
    }
    reader.skip(3)?; // tiles, motion vectors over boundaries, reference lists
    u16::try_from(reader.ue()?).ok().filter(|&idc| idc < 4096)
}

/// `scaling_list_data()`
fn skip_scaling_lists(reader: &mut BitReader<'_>) -> Option<()> {
    for size in 0..4 {
        let matrices = if size == 3 { 2 } else { 6 };
        for _ in 0..matrices {
            if reader.flag()? {
                let coefficients = 64.min(1 << (4 + 2 * size));
                reader.skip_ue(coefficients + usize::from(size > 1))?;
            } else {
                reader.ue()?; // the matrix to copy
            }
        }
    }
    Some(())
}

/// The list of `st_ref_pic_set()` in a SPS.
fn skip_short_term_sets(reader: &mut BitReader<'_>) -> Option<()> {
    let count = reader.ue().filter(|&count| count <= 64)?;
    // The number of pictures in the previous set.
    let mut pictures = 0;
    for i in 0..count {
        if i > 0 && reader.flag()? {
            // The set is made from the previous one.
            reader.skip(1)?; // delta_rps_sign
            reader.ue()?; // abs_delta_rps_minus1
            let mut kept = 0;
            for _ in 0..=pictures {
                let used = reader.flag()?;
                if used || reader.flag()? {
                    kept += 1;
                }
            }
            pictures = kept;
        } else {
            let negative = reader.ue().filter(|&count| count <= 16)?;
            let positive = reader.ue().filter(|&count| count <= 16)?;
            pictures = negative + positive;
            for _ in 0..pictures {
                reader.ue()?; // the distance to the picture before
                reader.skip(1)?; // whether the picture is used
            }
        }
    }
    Some(())
}

/// `hrd_parameters(1, max_sub_layer)`
fn skip_hrd(reader: &mut BitReader<'_>, max_sub_layer: u8) -> Option<()> {
    let nal = reader.flag()?;
    let vcl = reader.flag()?;
    let mut sub_pictures = false;
    if nal || vcl {
        sub_pictures = reader.flag()?;
        if sub_pictures {
            reader.skip(8 + 5 + 1 + 5)?;
        }
        reader.skip(4 + 4)?;
        if sub_pictures {
            reader.skip(4)?;
        }
        reader.skip(5 + 5 + 5)?;
    }
    for _ in 0..=max_sub_layer {
        let fixed_general = reader.flag()?;
        let fixed = fixed_general || reader.flag()?;
        let mut low_delay = false;
        if fixed {
            reader.ue()?; // elemental_duration_in_tc_minus1
        } else {
            low_delay = reader.flag()?;
        }
        let buffers = if low_delay { 1 } else { reader.ue()? + 1 };
        let kinds = usize::from(nal) + usize::from(vcl);
        for _ in 0..kinds * buffers as usize {
            reader.skip_ue(if sub_pictures { 4 } else { 2 })?;
            reader.skip(1)?; // cbr_flag
        }
    }
    Some(())
}
