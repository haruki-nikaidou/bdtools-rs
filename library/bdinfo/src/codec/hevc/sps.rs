//! Parameter sets, read as far as the report and the slice headers need them.
//!
//! The counts of a sequence parameter set are limited to their legal maxima, so
//! that a damaged one cannot stall the scan.
//!
//! Which field is read by which call matters: a [`BitBuffer`] read that drops an
//! emulation prevention byte moves the cursor by its whole window, so joining or
//! splitting reads gives other results.

use crate::bits::BitBuffer;

const MAX_SHORT_TERM_REF_PIC_SETS: u32 = 64;
const MAX_PICS_PER_SET: u32 = 16;
const MAX_LONG_TERM_REF_PICS: u32 = 32;

/// A sequence parameter set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct SeqParameterSet {
    pub(super) profile_space: u16,
    profile: ProfileTierLevel,
    /// 1 is 4:2:0, 2 is 4:2:2 and 3 is 4:4:4.
    pub(super) chroma_format_idc: u32,
    pub(super) bit_depth_luma_minus8: u32,
    bit_depth_chroma_minus8: u32,
    video_signal: Option<VideoSignal>,
}

/// General profile, tier and level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ProfileTierLevel {
    is_high_tier: bool,
    profile_idc: u16,
    level_idc: u16,
}

/// The video signal type of the video usability information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VideoSignal {
    is_full_range: bool,
    colour: Option<Colour>,
}

/// Colour description by its ISO/IEC 23091-2 codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Colour {
    pub(super) primaries: u8,
    pub(super) transfer: u8,
    pub(super) matrix: u8,
}

/// A picture parameter set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct PicParameterSet {
    pub(super) extra_slice_header_bits: usize,
}

impl SeqParameterSet {
    /// Profile, level and tier, such as `Main 10 @ Level 5.1 @ High`.
    pub(super) fn encoding_profile(&self) -> String {
        let ProfileTierLevel {
            is_high_tier,
            profile_idc,
            level_idc,
        } = self.profile;
        let name = match profile_idc {
            1 => "Main",
            2 => "Main 10",
            3 => "Main Still",
            _ => "",
        };
        if level_idc == 0 {
            return name.to_owned();
        }
        let level = f32::from(level_idc) / 30.0;
        let decimals = usize::from(level_idc % 10 != 0);
        let tier = if is_high_tier { "High" } else { "Main" };
        format!("{name} @ Level {level:.decimals$} @ {tier}")
    }

    /// Chroma format, and the bit depth when luma and chroma share one.
    pub(super) fn sample_format(&self) -> Vec<String> {
        let mut info = Vec::new();
        match self.chroma_format_idc {
            1 => info.push("4:2:0".to_owned()),
            2 => info.push("4:2:2".to_owned()),
            3 => info.push("4:4:4".to_owned()),
            _ => {}
        }
        if self.bit_depth_luma_minus8 == self.bit_depth_chroma_minus8 {
            info.push(format!("{} bits", self.bit_depth_luma_minus8 + 8));
        }
        info
    }

    pub(super) fn colour(&self) -> Option<Colour> {
        self.video_signal?.colour
    }

    /// Range and, when they are signalled, primaries, transfer and matrix.
    /// Undefined codes give empty entries.
    pub(super) fn colour_format(&self) -> impl Iterator<Item = &'static str> {
        let range = self.video_signal.map(|signal| {
            if signal.is_full_range {
                "Full Range"
            } else {
                "Limited Range"
            }
        });
        let names = self.colour().map(|colour| {
            [
                colour_primaries(colour.primaries),
                transfer_characteristics(colour.transfer),
                matrix_coefficients(colour.matrix),
            ]
        });
        range.into_iter().chain(names.into_iter().flatten())
    }
}

/// Reads a sequence parameter set up to its colour description and returns it with
/// its identifier. `None` when a value is out of range or the video parameter set
/// it refers to is not among the first `vps_count`.
pub(super) fn read_sps(buffer: &mut BitBuffer, vps_count: usize) -> Option<(u32, SeqParameterSet)> {
    if usize::from(buffer.read_bits2(4, true)) >= vps_count {
        return None;
    }
    let max_sub_layer = buffer.read_bits2(3, true);
    buffer.skip_bits(1, true); // sps_temporal_id_nesting_flag
    let (profile_space, profile) = read_profile_tier_level(buffer, max_sub_layer);
    let id = buffer.read_exp(true);
    let chroma_format_idc = read_limited(buffer, 3)?;
    if chroma_format_idc == 3 {
        buffer.skip_bits(1, true); // separate_colour_plane_flag
    }
    buffer.skip_exp(2, true); // pic_width_in_luma_samples, pic_height_in_luma_samples
    if buffer.read_bool(true) {
        buffer.skip_exp(4, true); // conformance window
    }
    let bit_depth_luma_minus8 = read_limited(buffer, 6)?;
    let bit_depth_chroma_minus8 = read_limited(buffer, 6)?;
    let poc_lsb_bits = 4 + usize::try_from(read_limited(buffer, 12)?).ok()?;
    let has_sub_layer_ordering = buffer.read_bool(true);
    let first_sub_layer = if has_sub_layer_ordering {
        0
    } else {
        max_sub_layer
    };
    for _ in first_sub_layer..=max_sub_layer {
        buffer.skip_exp(3, true); // decoded picture buffer size, reordering, latency
    }
    buffer.skip_exp(6, true); // coding and transform block sizes
    if buffer.read_bool(true) && buffer.read_bool(true) {
        skip_scaling_lists(buffer);
    }
    buffer.skip_bits(2, true); // amp_enabled_flag, sample_adaptive_offset_enabled_flag
    if buffer.read_bool(true) {
        buffer.skip_bits(8, true); // PCM bit depths
        buffer.skip_exp(2, true); // PCM block sizes
        buffer.skip_bits(1, true); // pcm_loop_filter_disabled_flag
    }
    skip_short_term_ref_pic_sets(buffer);
    if buffer.read_bool(true) {
        let count = buffer.read_exp(true).min(MAX_LONG_TERM_REF_PICS);
        for _ in 0..count {
            buffer.skip_bits(poc_lsb_bits, true); // lt_ref_pic_poc_lsb_sps
            buffer.skip_bits(1, true); // used_by_curr_pic_lt_sps_flag
        }
    }
    buffer.skip_bits(2, true); // temporal motion vectors, intra smoothing
    let video_signal = if buffer.read_bool(true) {
        read_video_signal(buffer)
    } else {
        None
    };
    let sps = SeqParameterSet {
        profile_space,
        profile,
        chroma_format_idc,
        bit_depth_luma_minus8,
        bit_depth_chroma_minus8,
        video_signal,
    };
    Some((id, sps))
}

/// Reads a picture parameter set and returns it with its identifier. `None` when an
/// identifier is out of range or the sequence parameter set is not among the first
/// `sps_count`.
pub(super) fn read_pps(buffer: &mut BitBuffer, sps_count: usize) -> Option<(u32, PicParameterSet)> {
    let id = read_limited(buffer, 63)?;
    let sps_id = read_limited(buffer, 15)?;
    if usize::try_from(sps_id).ok()? >= sps_count {
        return None;
    }
    let _ = buffer.read_bool(true); // dependent_slice_segments_enabled_flag
    buffer.skip_bits(1, true); // output_flag_present_flag
    let extra_slice_header_bits = usize::from(buffer.read_bits2(3, true));
    let pps = PicParameterSet {
        extra_slice_header_bits,
    };
    Some((id, pps))
}

/// Reads an Exp-Golomb code; `None` when it is above `max`.
fn read_limited(buffer: &mut BitBuffer, max: u32) -> Option<u32> {
    Some(buffer.read_exp(true)).filter(|&value| value <= max)
}

/// Reads the general profile space, profile, tier and level.
fn read_profile_tier_level(buffer: &mut BitBuffer, max_sub_layer: u16) -> (u16, ProfileTierLevel) {
    let profile_space = buffer.read_bits2(2, true);
    let is_high_tier = buffer.read_bool(true);
    let mut profile_idc = buffer.read_bits2(5, true);
    // Flag n is set when the stream conforms to profile n. The lowest one but 0
    // stands in for a missing profile.
    let compatibility_flags = buffer.read_bits4(32, true) & 0x7FFF_FFFF;
    if profile_idc == 0 && compatibility_flags != 0 {
        profile_idc = compatibility_flags.leading_zeros() as u16;
    }
    buffer.skip_bits(4, true); // source flags
    buffer.skip_bits(44, true); // constraint flags
    let level_idc = buffer.read_bits2(8, true);

    let mut present = [(false, false); 8];
    for (has_profile, has_level) in present.iter_mut().take(usize::from(max_sub_layer)) {
        *has_profile = buffer.read_bool(true);
        *has_level = buffer.read_bool(true);
    }
    if max_sub_layer > 0 {
        for _ in max_sub_layer..8 {
            buffer.skip_bits(2, true); // reserved_zero_2bits
        }
    }
    for (has_profile, has_level) in present {
        if has_profile {
            buffer.skip_bits(88, true);
        }
        if has_level {
            buffer.skip_bits(8, true);
        }
    }
    let profile = ProfileTierLevel {
        is_high_tier,
        profile_idc,
        level_idc,
    };
    (profile_space, profile)
}

fn skip_scaling_lists(buffer: &mut BitBuffer) {
    for size_id in 0..4 {
        let matrix_count = if size_id == 3 { 2 } else { 6 };
        let coefficient_count = if size_id == 0 { 16 } else { 64 };
        for _ in 0..matrix_count {
            if !buffer.read_bool(true) {
                buffer.skip_exp(1, true); // scaling_list_pred_matrix_id_delta
                continue;
            }
            if size_id > 1 {
                buffer.skip_exp(1, true); // scaling_list_dc_coef_minus8
            }
            buffer.skip_exp(coefficient_count, true);
        }
    }
}

fn skip_short_term_ref_pic_sets(buffer: &mut BitBuffer) {
    let set_count = buffer.read_exp(true).min(MAX_SHORT_TERM_REF_PIC_SETS);
    // Pictures in the previous set, from which the next one may be predicted.
    let mut pic_count = 0;
    for index in 0..set_count {
        if index > 0 && buffer.read_bool(true) {
            buffer.skip_bits(1, true); // delta_rps_sign
            buffer.skip_exp(1, true); // abs_delta_rps_minus1
            let mut predicted = 0;
            for _ in 0..=pic_count {
                // used_by_curr_pic_flag, use_delta_flag
                if buffer.read_bool(true) || buffer.read_bool(true) {
                    predicted += 1;
                }
            }
            pic_count = predicted;
        } else {
            let negative = buffer.read_exp(true).min(MAX_PICS_PER_SET);
            let positive = buffer.read_exp(true).min(MAX_PICS_PER_SET);
            pic_count = negative + positive;
            for _ in 0..pic_count {
                buffer.skip_exp(1, true); // delta_poc_minus1
                buffer.skip_bits(1, true); // used_by_curr_pic_flag
            }
        }
    }
}

/// Reads the video usability information up to the colour description.
fn read_video_signal(buffer: &mut BitBuffer) -> Option<VideoSignal> {
    // aspect_ratio_idc 255 is followed by the ratio itself.
    if buffer.read_bool(true) && buffer.read_bits2(8, true) == 0xFF {
        buffer.skip_bits(32, true);
    }
    if buffer.read_bool(true) {
        buffer.skip_bits(1, true); // overscan_appropriate_flag
    }
    if !buffer.read_bool(true) {
        return None;
    }
    buffer.skip_bits(3, true); // video_format
    let is_full_range = buffer.read_bits2(1, true) == 1;
    let colour = if buffer.read_bool(true) {
        Some(Colour {
            primaries: buffer.read_bits2(8, true) as u8,
            transfer: buffer.read_bits2(8, true) as u8,
            matrix: buffer.read_bits2(8, true) as u8,
        })
    } else {
        None
    };
    Some(VideoSignal {
        is_full_range,
        colour,
    })
}

pub(super) const fn colour_primaries(code: u8) -> &'static str {
    match code {
        1 => "BT.709",
        4 => "BT.470 System M",
        5 => "BT.601 PAL",
        6 => "BT.601 NTSC",
        7 => "SMPTE 240M",
        8 => "Generic film",
        9 => "BT.2020",
        10 => "XYZ",
        11 => "DCI P3",
        12 => "Display P3",
        22 => "EBU Tech 3213",
        _ => "",
    }
}

const fn transfer_characteristics(code: u8) -> &'static str {
    match code {
        1 => "BT.709",
        4 => "BT.470 System M",
        5 => "BT.470 System B/G",
        6 => "BT.601",
        7 => "SMPTE 240M",
        8 => "Linear",
        9 => "Logarithmic (100:1)",
        10 => "Logarithmic (316.22777:1)",
        11 => "xvYCC",
        12 => "BT.1361",
        13 => "sRGB/sYCC",
        14 => "BT.2020 (10-bit)",
        15 => "BT.2020 (12-bit)",
        16 => "PQ",
        17 => "SMPTE 428M",
        18 => "HLG",
        _ => "",
    }
}

const fn matrix_coefficients(code: u8) -> &'static str {
    match code {
        0 => "Identity",
        1 => "BT.709",
        4 => "FCC 73.682",
        5 => "BT.470 System B/G",
        6 => "BT.601",
        7 => "SMPTE 240M",
        8 => "YCgCo",
        9 => "BT.2020 non-constant",
        10 => "BT.2020 constant",
        11 => "Y'D'zD'x",
        12 => "Chromaticity-derived non-constant",
        13 => "Chromaticity-derived constant",
        14 => "ICtCp",
        _ => "",
    }
}

#[cfg(test)]
mod tests;
