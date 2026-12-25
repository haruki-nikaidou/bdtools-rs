//! Builders for the access units of the scanner tests.

use super::scan;
use crate::bits::BitBuffer;
use crate::bits::testing::buf;
use crate::stream::{Pid, TsStreamType, TsVideoStream};

/// MSB-first bit writer for building HEVC RBSP test vectors.
#[derive(Default)]
pub(super) struct Writer {
    bits: Vec<bool>,
}

impl Writer {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Appends one bit.
    pub(super) fn bit(&mut self, value: bool) {
        self.bits.push(value);
    }

    /// Appends the low `n` bits of `value`, most-significant first (`u(n)`).
    pub(super) fn u(&mut self, value: u64, n: u32) {
        let mut i = n;
        while i > 0 {
            i = i.wrapping_sub(1);
            self.bit((value.wrapping_shr(i) & 1) == 1);
        }
    }

    /// Appends an unsigned Exp-Golomb code `ue(v)`.
    pub(super) fn ue(&mut self, v: u32) {
        let code = v.wrapping_add(1);
        let len = 32_u32.wrapping_sub(code.leading_zeros());
        let mut zeros = len.wrapping_sub(1);
        while zeros > 0 {
            self.bit(false);
            zeros = zeros.wrapping_sub(1);
        }
        self.u(u64::from(code), len);
    }

    /// Appends a whole byte (8 bits).
    pub(super) fn byte(&mut self, value: u8) {
        self.u(u64::from(value), 8);
    }

    /// Appends every bit of another writer.
    pub(super) fn append(&mut self, other: &Self) {
        for &b in &other.bits {
            self.bit(b);
        }
    }

    /// Packs the bits MSB-first into bytes, left-aligning a trailing partial.
    pub(super) fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cur: u8 = 0;
        let mut n: u32 = 0;
        for &b in &self.bits {
            cur = cur.wrapping_shl(1).wrapping_add(u8::from(b));
            n = n.wrapping_add(1);
            if n == 8 {
                out.push(cur);
                cur = 0;
                n = 0;
            }
        }
        if n > 0 {
            out.push(cur.wrapping_shl(8_u32.wrapping_sub(n)));
        }
        out
    }
}

/// Inserts H.26x emulation-prevention bytes (`00 00` followed by `<= 03` gets a
/// `03`) so a payload never forms a false start code.
pub(super) fn emulation_encode(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut zeros: u32 = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(0x03);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros.wrapping_add(1) } else { 0 };
    }
    out
}

/// Wraps an RBSP bit writer in a NAL unit: `00 00 01` start code, then the
/// emulation-encoded NAL header (`forbidden=0`, type, layer 0, temporal 1) and
/// RBSP payload.
pub(super) fn nal(nal_unit_type: u8, rbsp: &Writer) -> Vec<u8> {
    let mut w = Writer::new();
    w.bit(false); // forbidden_zero_bit
    w.u(u64::from(nal_unit_type), 6); // nal_unit_type
    w.u(0, 6); // nuh_layer_id
    w.u(1, 3); // nuh_temporal_id_plus1
    w.append(rbsp);
    let mut out = vec![0x00, 0x00, 0x01];
    out.extend_from_slice(&emulation_encode(&w.bytes()));
    out
}

/// Builds a single SEI message (`payload_type`, one-byte `payload_size`, body).
pub(super) fn sei_message(payload_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut m = vec![payload_type, u8::try_from(payload.len()).unwrap()];
    m.extend_from_slice(payload);
    m
}

/// Builds an SEI NAL (type 39) from concatenated messages plus the
/// `rbsp_trailing_bits` (`0x80`) the boundary scan excludes.
pub(super) fn sei_nal(messages: &[Vec<u8>]) -> Vec<u8> {
    let mut w = Writer::new();
    for message in messages {
        for &b in message {
            w.byte(b);
        }
    }
    w.byte(0x80); // rbsp_trailing_bits
    nal(39, &w)
}

/// The 24-byte ST 2086 mastering-display payload: eight 16-bit display
/// primaries / white-point coordinates (display order G, B, R, W), then the
/// 32-bit max and 32-bit min luminance.
pub(super) fn mastering_payload(coords: [u16; 8], max_lum: u32, min_lum: u32) -> Vec<u8> {
    let mut p = Vec::new();
    for c in coords {
        p.extend_from_slice(&c.to_be_bytes());
    }
    p.extend_from_slice(&max_lum.to_be_bytes());
    p.extend_from_slice(&min_lum.to_be_bytes());
    p
}

/// The Display P3 mastering coordinates (display order G, B, R, white point) —
/// matches table code 12.
pub(super) const DISPLAY_P3_COORDS: [u16; 8] =
    [13250, 34500, 7500, 3000, 34000, 16000, 15635, 16450];

/// The 4-byte `content_light_level_info` payload (`MaxCLL`, `MaxFALL`).
pub(super) fn light_level_payload(max_cll: u16, max_fall: u16) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&max_cll.to_be_bytes());
    p.extend_from_slice(&max_fall.to_be_bytes());
    p
}

/// The 8-byte ST 2094-40 HDR10+ ITU-T T.35 payload (country `0xB5`, provider
/// `0x003C`, oriented `0x0001`, application id 4, version 0, one window).
pub(super) fn hdr10_plus_payload() -> Vec<u8> {
    vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x00, 0x40]
}

/// A VPS NAL (type 32) registering video parameter set `id` — the body past the
/// id is output-dead, so only the 4-bit id plus a stop bit is written.
pub(super) fn vps(id: u64) -> Vec<u8> {
    let mut w = Writer::new();
    w.u(id, 4); // vps_video_parameter_set_id
    w.byte(0x80); // filler / trailing
    nal(32, &w)
}

/// The VUI colour-description knobs an [`SpsConfig`] carries.
#[derive(Clone, Copy)]
pub(super) struct VuiConfig {
    pub(super) aspect_ratio_present: bool,
    pub(super) aspect_ratio_idc: u64,
    pub(super) overscan_present: bool,
    pub(super) video_signal_type_present: bool,
    pub(super) full_range: u64,
    pub(super) colour_description_present: bool,
    pub(super) colour_primaries: u64,
    pub(super) transfer_characteristics: u64,
    pub(super) matrix_coefficients: u64,
}

impl Default for VuiConfig {
    fn default() -> Self {
        Self {
            aspect_ratio_present: false,
            aspect_ratio_idc: 1,
            overscan_present: false,
            video_signal_type_present: true,
            full_range: 0,
            colour_description_present: true,
            colour_primaries: 9,
            transfer_characteristics: 16,
            matrix_coefficients: 9,
        }
    }
}

/// A reference picture set count that is far too large, without the entries.
#[derive(Clone, Copy)]
pub(super) enum MalformedRps {
    /// `num_short_term_ref_pic_sets` ~2^31 (no sets follow) — drives the outer
    /// loop.
    OuterCount,
    /// `num_short_term_ref_pic_sets = 1`, then the first set declares
    /// `num_negative_pics`/`num_positive_pics` ~2^31 each (no entries follow).
    InnerPicCounts,
    /// `long_term_ref_pics_present_flag = 1`, then `num_long_term_ref_pics_sps`
    /// ~2^31 (no entries follow).
    LongTermCount,
}

/// Knobs for building a sequence-parameter-set NAL — defaults describe a 10-bit
/// 4:2:0 BT.2020 PQ Main-10 Level-5.1 High-tier HDR stream.
#[derive(Clone)]
pub(super) struct SpsConfig {
    pub(super) vps_id: u64,
    pub(super) max_sub_layers_minus1: u16,
    pub(super) profile_space: u64,
    pub(super) tier_flag: bool,
    pub(super) profile_idc: u64,
    pub(super) level_idc: u64,
    pub(super) sub_layer_flags: Vec<(bool, bool)>,
    pub(super) sps_id: u32,
    pub(super) chroma_format_idc: u32,
    pub(super) separate_colour_plane: bool,
    pub(super) conformance_window: bool,
    pub(super) bit_depth_luma_minus8: u32,
    pub(super) bit_depth_chroma_minus8: u32,
    pub(super) log2_max_poc_minus4: u32,
    pub(super) sub_layer_ordering_present: bool,
    pub(super) scaling_list_enabled: bool,
    pub(super) scaling_list_present: bool,
    pub(super) scaling_list_pred_mode: bool,
    pub(super) pcm_enabled: bool,
    pub(super) short_term_ref_pic_sets: u32,
    pub(super) inter_pred_rps: bool,
    pub(super) long_term_present: bool,
    pub(super) num_long_term: u32,
    pub(super) vui_present: bool,
    pub(super) vui: VuiConfig,
    /// When set, emit a malformed ref-pic-set count (see [`MalformedRps`]).
    pub(super) malformed_rps: Option<MalformedRps>,
}

impl Default for SpsConfig {
    fn default() -> Self {
        Self {
            vps_id: 0,
            max_sub_layers_minus1: 0,
            profile_space: 0,
            tier_flag: true,
            profile_idc: 2,
            level_idc: 153,
            sub_layer_flags: Vec::new(),
            sps_id: 0,
            chroma_format_idc: 1,
            separate_colour_plane: false,
            conformance_window: false,
            bit_depth_luma_minus8: 2,
            bit_depth_chroma_minus8: 2,
            log2_max_poc_minus4: 4,
            sub_layer_ordering_present: true,
            scaling_list_enabled: false,
            scaling_list_present: false,
            scaling_list_pred_mode: false,
            pcm_enabled: false,
            short_term_ref_pic_sets: 0,
            inter_pred_rps: false,
            long_term_present: false,
            num_long_term: 0,
            vui_present: true,
            vui: VuiConfig::default(),
            malformed_rps: None,
        }
    }
}

/// Writes `profile_tier_level` into `w`.
pub(super) fn write_profile_tier_level(w: &mut Writer, cfg: &SpsConfig) {
    w.u(cfg.profile_space, 2); // general_profile_space
    w.bit(cfg.tier_flag); // general_tier_flag
    w.u(cfg.profile_idc, 5); // general_profile_idc
    w.u(0, 32); // general_profile_compatibility_flags
    w.u(0, 4); // progressive/interlaced/non_packed/frame_only flags
    w.u(0, 32); // general_reserved_zero (first 32 of 44)
    w.u(0, 12); // general_reserved_zero (last 12 of 44)
    w.u(cfg.level_idc, 8); // general_level_idc
    for &(profile_present, level_present) in &cfg.sub_layer_flags {
        w.bit(profile_present);
        w.bit(level_present);
    }
    if cfg.max_sub_layers_minus1 > 0 {
        // reserved_zero_2bits[i] for i in [max_sub_layers_minus1, 8) — the reader
        // consumes (8 - max_sub_layers_minus1) two-bit fields, so emit that many.
        let mut i = cfg.max_sub_layers_minus1;
        while i < 8 {
            w.u(0, 2);
            i = i.wrapping_add(1);
        }
    }
    for &(profile_present, level_present) in &cfg.sub_layer_flags {
        if profile_present {
            w.u(0, 32); // sub_layer profile data (88 bits)
            w.u(0, 32);
            w.u(0, 24);
        }
        if level_present {
            w.u(0, 8); // sub_layer_level_idc
        }
    }
}

/// Builds a sequence-parameter-set NAL (type 33) from `cfg`.
pub(super) fn sps(cfg: &SpsConfig) -> Vec<u8> {
    let mut w = Writer::new();
    w.u(cfg.vps_id, 4); // sps_video_parameter_set_id
    w.u(u64::from(cfg.max_sub_layers_minus1), 3); // sps_max_sub_layers_minus1
    w.bit(false); // sps_temporal_id_nesting_flag
    write_profile_tier_level(&mut w, cfg);
    w.ue(cfg.sps_id); // sps_seq_parameter_set_id
    w.ue(cfg.chroma_format_idc); // chroma_format_idc
    if cfg.chroma_format_idc == 3 {
        w.bit(cfg.separate_colour_plane); // separate_colour_plane_flag
    }
    w.ue(0); // pic_width_in_luma_samples
    w.ue(0); // pic_height_in_luma_samples
    w.bit(cfg.conformance_window); // conformance_window_flag
    if cfg.conformance_window {
        w.ue(0); // conf_win_left_offset
        w.ue(0); // conf_win_right_offset
        w.ue(0); // conf_win_top_offset
        w.ue(0); // conf_win_bottom_offset
    }
    w.ue(cfg.bit_depth_luma_minus8); // bit_depth_luma_minus8
    w.ue(cfg.bit_depth_chroma_minus8); // bit_depth_chroma_minus8
    w.ue(cfg.log2_max_poc_minus4); // log2_max_pic_order_cnt_lsb_minus4
    w.bit(cfg.sub_layer_ordering_present); // sps_sub_layer_ordering_info_present_flag
    let iterations = if cfg.sub_layer_ordering_present {
        cfg.max_sub_layers_minus1.wrapping_add(1)
    } else {
        1
    };
    for _ in 0..iterations {
        w.ue(0); // sps_max_dec_pic_buffering_minus1
        w.ue(0); // sps_max_num_reorder_pics
        w.ue(0); // sps_max_latency_increase_plus1
    }
    for _ in 0..6 {
        w.ue(0); // log2 CB/TB sizes + max transform hierarchy depths
    }
    w.bit(cfg.scaling_list_enabled); // scaling_list_enabled_flag
    if cfg.scaling_list_enabled {
        w.bit(cfg.scaling_list_present); // sps_scaling_list_data_present_flag
        if cfg.scaling_list_present {
            if cfg.scaling_list_pred_mode {
                write_scaling_list_pred(&mut w);
            } else {
                write_scaling_list_data(&mut w);
            }
        }
    }
    w.u(0, 2); // amp_enabled_flag, sample_adaptive_offset_enabled_flag
    w.bit(cfg.pcm_enabled); // pcm_enabled_flag
    if cfg.pcm_enabled {
        w.u(0, 8); // pcm bit depths + log2 sizes split
        w.ue(0);
        w.ue(0);
        w.bit(false); // pcm_loop_filter_disabled_flag
    }
    if matches!(cfg.malformed_rps, Some(MalformedRps::OuterCount)) {
        w.ue(0x7FFF_FFFF); // num_short_term_ref_pic_sets — astronomically large, no sets
    } else if matches!(cfg.malformed_rps, Some(MalformedRps::InnerPicCounts)) {
        w.ue(1); // num_short_term_ref_pic_sets = 1 (one explicit set)
        w.ue(0x7FFF_FFFF); // num_negative_pics — astronomically large, no entries
        w.ue(0x7FFF_FFFF); // num_positive_pics — astronomically large, no entries
    } else if cfg.inter_pred_rps {
        w.ue(3); // num_short_term_ref_pic_sets (one explicit, two inter-predicted)
        write_inter_pred_rps(&mut w);
    } else {
        w.ue(cfg.short_term_ref_pic_sets); // num_short_term_ref_pic_sets
        write_short_term_ref_pic_sets(&mut w, cfg.short_term_ref_pic_sets);
    }
    if matches!(cfg.malformed_rps, Some(MalformedRps::LongTermCount)) {
        w.bit(true); // long_term_ref_pics_present_flag
        w.ue(0x7FFF_FFFF); // num_long_term_ref_pics_sps — astronomically large, no entries
    } else {
        w.bit(cfg.long_term_present); // long_term_ref_pics_present_flag
        if cfg.long_term_present {
            w.ue(cfg.num_long_term); // num_long_term_ref_pics_sps
            for _ in 0..cfg.num_long_term {
                w.u(0, cfg.log2_max_poc_minus4.wrapping_add(4)); // lt_ref_pic_poc_lsb_sps
                w.bit(false); // used_by_curr_pic_lt_sps_flag
            }
        }
    }
    w.u(0, 2); // sps_temporal_mvp_enabled, strong_intra_smoothing_enabled
    w.bit(cfg.vui_present); // vui_parameters_present_flag
    if cfg.vui_present {
        write_vui(&mut w, &cfg.vui);
    }
    w.byte(0x80); // trailing
    nal(33, &w)
}

/// Writes a minimal explicit `scaling_list_data` block (every
/// `scaling_list_pred_mode_flag` clear → one `ue` per matrix).
pub(super) fn write_scaling_list_data(w: &mut Writer) {
    for size_id in 0..4 {
        let matrices = if size_id == 3 { 2 } else { 6 };
        for _ in 0..matrices {
            w.bit(false); // scaling_list_pred_mode_flag = 0
            w.ue(0); // scaling_list_pred_matrix_id_delta
        }
    }
}

/// Writes a `scaling_list_data` block with every `scaling_list_pred_mode_flag`
/// set (the coefficient-list branch, with the DC coefficient for `size_id > 1`).
pub(super) fn write_scaling_list_pred(w: &mut Writer) {
    for size_id in 0..4_u32 {
        let matrices = if size_id == 3 { 2 } else { 6 };
        let coef_num = 64_u32.min(1_u32.wrapping_shl(4_u32.wrapping_add(size_id.wrapping_mul(2))));
        for _ in 0..matrices {
            w.bit(true); // scaling_list_pred_mode_flag = 1
            if size_id > 1 {
                w.ue(0); // scaling_list_dc_coef_minus8
            }
            for _ in 0..coef_num {
                w.ue(0); // scaling_list_delta_coef
            }
        }
    }
}

/// Like [`nal`] but with a four-byte (`00 00 00 01`) start code, exercising the
/// four-byte branch of both the main and SEI start-code scans.
pub(super) fn nal4(nal_unit_type: u8, rbsp: &Writer) -> Vec<u8> {
    let mut out = vec![0x00];
    out.extend_from_slice(&nal(nal_unit_type, rbsp));
    out
}

/// Writes `num` simple explicit short-term reference picture sets (one negative
/// picture each; no inter-set prediction).
pub(super) fn write_short_term_ref_pic_sets(w: &mut Writer, num: u32) {
    for idx in 0..num {
        if idx > 0 {
            w.bit(false); // inter_ref_pic_set_prediction_flag = 0
        }
        w.ue(1); // num_negative_pics
        w.ue(0); // num_positive_pics
        w.ue(0); // delta_poc_s0_minus1
        w.bit(true); // used_by_curr_pic_s0_flag
    }
}

/// Writes three chained short-term reference picture sets — an explicit one
/// (three pictures), then two inter-predicted ones. Set 1's per-picture flags
/// cover the used / use-delta / neither branches and yield a picture count of 2,
/// which set 2 then consumes — so a reader that miscounts set 1 (e.g.
/// `|| -> &&`) makes set 2 read the wrong number of bits and corrupts the VUI
/// that follows.
pub(super) fn write_inter_pred_rps(w: &mut Writer) {
    // st_rps_idx 0: explicit, num_pics = 2 + 1 = 3.
    w.ue(2); // num_negative_pics
    w.ue(1); // num_positive_pics
    for _ in 0..3 {
        w.ue(0); // delta_poc_sN_minus1
        w.bit(true); // used_by_curr_pic_sN_flag
    }
    // st_rps_idx 1: inter-predicted (loops pic_pos 0..=3); num_pics_new = 2.
    w.bit(true); // inter_ref_pic_set_prediction_flag
    w.bit(false); // delta_rps_sign
    w.ue(0); // abs_delta_rps_minus1
    w.bit(true); // pic 0: used_by_curr_pic_flag = 1
    w.bit(true); // pic 1: used_by_curr_pic_flag = 1
    w.bit(false); // pic 2: used_by_curr_pic_flag = 0
    w.bit(false); //         use_delta_flag = 0
    w.bit(false); // pic 3: used_by_curr_pic_flag = 0
    w.bit(false); //         use_delta_flag = 0
    // st_rps_idx 2: inter-predicted (loops pic_pos 0..=2 with the count of 2).
    w.bit(true); // inter_ref_pic_set_prediction_flag
    w.bit(false); // delta_rps_sign
    w.ue(0); // abs_delta_rps_minus1
    w.bit(true); // pic 0: used_by_curr_pic_flag = 1
    w.bit(true); // pic 1: used_by_curr_pic_flag = 1
    w.bit(true); // pic 2: used_by_curr_pic_flag = 1
}

/// Writes `vui_parameters` through the colour description.
pub(super) fn write_vui(w: &mut Writer, vui: &VuiConfig) {
    w.bit(vui.aspect_ratio_present); // aspect_ratio_info_present_flag
    if vui.aspect_ratio_present {
        w.u(vui.aspect_ratio_idc, 8); // aspect_ratio_idc
        if vui.aspect_ratio_idc == 0xFF {
            w.u(0, 16); // sar_width
            w.u(0, 16); // sar_height
        }
    }
    w.bit(vui.overscan_present); // overscan_info_present_flag
    if vui.overscan_present {
        w.bit(false); // overscan_appropriate_flag
    }
    w.bit(vui.video_signal_type_present); // video_signal_type_present_flag
    if vui.video_signal_type_present {
        w.u(0, 3); // video_format
        w.u(vui.full_range, 1); // video_full_range_flag
        w.bit(vui.colour_description_present); // colour_description_present_flag
        if vui.colour_description_present {
            w.u(vui.colour_primaries, 8); // colour_primaries
            w.u(vui.transfer_characteristics, 8); // transfer_characteristics
            w.u(vui.matrix_coefficients, 8); // matrix_coeffs
        }
    }
    w.byte(0x80); // trailing past the colour description (parser stops earlier)
}

/// A picture-parameter-set NAL (type 34) with the given ids and slice header
/// knobs.
pub(super) fn pps(pps_id: u32, sps_id: u32, dependent: bool, num_extra_bits: u64) -> Vec<u8> {
    let mut w = Writer::new();
    w.ue(pps_id); // pps_pic_parameter_set_id
    w.ue(sps_id); // pps_seq_parameter_set_id
    w.bit(dependent); // dependent_slice_segments_enabled_flag
    w.bit(false); // output_flag_present_flag
    w.u(num_extra_bits, 3); // num_extra_slice_header_bits
    w.byte(0x80); // trailing
    nal(34, &w)
}

/// A first-slice-segment NAL of `nal_unit_type` carrying `slice_type`
/// (0 = P, 1 = B, 2 = I) for picture-parameter-set `pps_id`.
pub(super) fn slice(nal_unit_type: u8, pps_id: u32, slice_type: u32) -> Vec<u8> {
    slice_seg(nal_unit_type, true, pps_id, 0, slice_type)
}

/// A slice-segment NAL with full control over the first-slice flag and the
/// picture-parameter-set's `num_extra_slice_header_bits` reserved bits.
pub(super) fn slice_seg(
    nal_unit_type: u8,
    first: bool,
    pps_id: u32,
    num_extra: u32,
    slice_type: u32,
) -> Vec<u8> {
    let mut w = Writer::new();
    w.bit(first); // first_slice_segment_in_pic_flag
    if (16..=23).contains(&nal_unit_type) {
        w.bit(false); // no_output_of_prior_pics_flag
    }
    w.ue(pps_id); // slice_pic_parameter_set_id
    if first {
        w.u(0, num_extra); // slice_reserved_flag[i]
        w.ue(slice_type); // slice_type
    } else {
        w.bit(false); // dependent_slice_segment_flag (read only if PPS dependent)
    }
    w.byte(0x80); // trailing
    nal(nal_unit_type, &w)
}

/// An SEI message with an explicit (possibly multi-byte / oversized)
/// `declared_size` rather than the real payload length.
pub(super) fn sei_message_raw(payload_type: u8, declared_size: usize, payload: &[u8]) -> Vec<u8> {
    let mut m = vec![payload_type];
    let mut remaining = declared_size;
    while remaining >= 255 {
        m.push(0xFF);
        remaining = remaining.wrapping_sub(255);
    }
    m.push(u8::try_from(remaining).unwrap());
    m.extend_from_slice(payload);
    m
}

/// Concatenates NAL units plus trailing filler into one access-unit buffer.
pub(super) fn buffer_of(nals: &[Vec<u8>]) -> BitBuffer {
    let mut data = nals.concat();
    data.extend_from_slice(&[0xFF; 8]); // trailing filler (no start code)
    buf(&data)
}

/// Runs [`scan`] over `nals` for a stream at `pid`, returning `(stream, tag)`.
pub(super) fn run(pid: u16, nals: &[Vec<u8>]) -> (TsVideoStream, Option<String>) {
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::HevcVideo;
    s.base.pid = Pid::new(pid);
    let mut b = buffer_of(nals);
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    (s, tag)
}

/// The standard HDR access unit (VPS, SPS, PPS, SEI, IDR slice) at `pid`, with
/// the SEI messages built from `messages`.
pub(super) fn hdr_unit(pid: u16, messages: &[Vec<u8>]) -> (TsVideoStream, Option<String>) {
    run(
        pid,
        &[
            vps(0),
            sps(&SpsConfig::default()),
            pps(0, 0, false, 0),
            sei_nal(messages),
            slice(19, 0, 2),
        ],
    )
}

/// The two SEI messages of the reference HDR10 unit (mastering + light level)
/// with a real disc's luminance / light values.
pub(super) fn hdr_messages() -> Vec<Vec<u8>> {
    vec![
        sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 1)),
        sei_message(144, &light_level_payload(1033, 311)),
    ]
}

/// The HDR10+ disc's SEI set (mastering min 10 → 0.0010, `MaxCLL` 969 / 311
/// `MaxFALL` 230, plus the T.35).
pub(super) fn hdr_messages_hdr10_plus() -> Vec<Vec<u8>> {
    vec![
        sei_message(137, &mastering_payload(DISPLAY_P3_COORDS, 10_000_000, 10)),
        sei_message(144, &light_level_payload(969, 230)),
        sei_message(4, &hdr10_plus_payload()),
    ]
}

/// Runs `[vps(0), sps(cfg)]` and returns the resulting stream.
pub(super) fn sps_stream(cfg: &SpsConfig) -> TsVideoStream {
    run(4113, &[vps(0), sps(cfg)]).0
}

/// The `desc` of a `[vps(0), sps(cfg)]` unit (no resolution / SEI).
pub(super) fn sps_desc(cfg: &SpsConfig) -> String {
    sps_stream(cfg).description()
}

/// Like [`hdr_unit`] but the SEI messages are given directly (no light-level
/// default), at `pid`.
pub(super) fn hdr_unit_with(pid: u16, messages: &[Vec<u8>]) -> (TsVideoStream, Option<String>) {
    run(
        pid,
        &[
            vps(0),
            sps(&SpsConfig::default()),
            pps(0, 0, false, 0),
            sei_nal(messages),
            slice(19, 0, 2),
        ],
    )
}
