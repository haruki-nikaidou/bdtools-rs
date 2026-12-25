//! H.265, with HDR10, HDR10+ and Dolby Vision.
//!
//! The parameter sets are read until the stream is initialized. HDR messages can
//! be seconds apart, so they are collected from every access unit.

mod dovi;
mod sei;
mod sps;

use crate::bits::{BitBuffer, SeekOrigin};
use crate::stream::{Pid, TsVideoStream};
use sei::HdrMetadata;
use sps::{PicParameterSet, SeqParameterSet};

/// What is kept of a stream between its access units.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ScanState {
    /// One more than the highest video parameter set identifier.
    video_parameter_sets: usize,
    /// By identifier; a gap holds a default set.
    seq_parameter_sets: Vec<SeqParameterSet>,
    /// By identifier; a gap holds a default set.
    pic_parameter_sets: Vec<PicParameterSet>,
    hdr: HdrMetadata,
}

impl ScanState {
    /// The mastering luminance with four decimals on both bounds.
    pub(crate) fn exact_luminance(&self) -> Option<String> {
        Some(self.hdr.mastering_display.as_ref()?.exact_luminance())
    }

    #[cfg(test)]
    pub(crate) fn with_luminance(min: u32, max: u32) -> Self {
        Self {
            hdr: HdrMetadata::with_luminance(min, max),
            ..Self::default()
        }
    }
}

/// Takes the picture type for the tag from the first slice, profile and format from
/// the parameter sets, and the HDR details from the SEI messages.
pub fn scan(stream: &mut TsVideoStream, buffer: &mut BitBuffer, tag: &mut Option<String>) {
    let was_initialized = stream.base.is_initialized;
    let data = stream.extended_data.get_or_insert_default();
    let state = &mut data.state;
    let old_hdr = state.hdr;
    read_nal_units(state, buffer, was_initialized, tag);

    if let Some(sps) = state.seq_parameter_sets.first() {
        // Only profile space 0 is defined.
        if sps.profile_space == 0 {
            if !was_initialized {
                stream.encoding_profile = Some(sps.encoding_profile());
            }
            if !was_initialized || state.hdr != old_hdr {
                data.extended_format_info = format_info(sps, &state.hdr, stream.base.pid);
            }
        }
        stream.base.is_initialized = true;
    }
    stream.base.is_vbr = true;
}

/// The entries that the report joins to the description, in their order.
fn format_info(sps: &SeqParameterSet, hdr: &HdrMetadata, pid: Pid) -> Vec<String> {
    let mut info = sps.sample_format();
    if let Some(name) = dovi::hdr_format(sps, hdr, pid) {
        info.push(name.to_owned());
    }
    info.extend(sps.colour_format().map(str::to_owned));
    info.extend(hdr.format_info());
    info
}

/// Walks the NAL units. In an initialized stream this ends at the first slice whose
/// type is known.
fn read_nal_units(
    state: &mut ScanState,
    buffer: &mut BitBuffer,
    is_initialized: bool,
    tag: &mut Option<String>,
) {
    let mut has_picture_type = false;
    while find_start_code(buffer, is_initialized && has_picture_type) {
        let start = buffer.position();
        if start >= buffer.length() {
            break;
        }
        buffer.skip_bits(1, true); // forbidden_zero_bit
        let nal_unit_type = buffer.read_bits2(6, true);
        buffer.skip_bits(9, true); // nuh_layer_id, nuh_temporal_id_plus1
        match nal_unit_type {
            0..=9 | 16..=21 => {
                *tag = read_slice_type(state, buffer, nal_unit_type).map(str::to_owned);
                has_picture_type = tag.is_some();
            }
            32 if !is_initialized => {
                let count = usize::from(buffer.read_bits2(4, true)) + 1;
                state.video_parameter_sets = state.video_parameter_sets.max(count);
            }
            33 if !is_initialized => {
                if let Some((id, sps)) = sps::read_sps(buffer, state.video_parameter_sets) {
                    register(&mut state.seq_parameter_sets, id, sps);
                }
            }
            34 if !is_initialized => {
                if let Some((id, pps)) = sps::read_pps(buffer, state.seq_parameter_sets.len()) {
                    register(&mut state.pic_parameter_sets, id, pps);
                }
            }
            39 | 40 => sei::read_sei(buffer, &mut state.hdr),
            _ => {}
        }
        // The next start code is searched from the header on, because the readers
        // may stop anywhere, even behind it.
        buffer.seek(to_offset(start), SeekOrigin::Begin);
        buffer.reset_bit_offset();
    }
}

/// Moves behind the next start code. `false` when there is none that leaves room
/// for a NAL unit, or when the walk is done.
fn find_start_code(buffer: &mut BitBuffer, is_done: bool) -> bool {
    while has_nal_left(buffer, is_done) {
        if probe_start_code(buffer).is_some() {
            return true;
        }
    }
    false
}

fn has_nal_left(buffer: &BitBuffer, is_done: bool) -> bool {
    !is_done && buffer.position() < buffer.length().saturating_sub(3)
}

/// Moves behind a start code at the cursor and returns its length, or moves one
/// byte on when there is none.
fn probe_start_code(buffer: &mut BitBuffer) -> Option<usize> {
    let rest = buffer.content().get(buffer.position()..).unwrap_or(&[]);
    let length = if rest.starts_with(&[0, 0, 0, 1]) {
        Some(4)
    } else if rest.starts_with(&[0, 0, 1]) {
        Some(3)
    } else {
        None
    };
    buffer.seek(to_offset(length.unwrap_or(1)), SeekOrigin::Current);
    length
}

/// Reads the picture type from a slice segment header; only the first segment of a
/// picture has it.
fn read_slice_type(
    state: &ScanState,
    buffer: &mut BitBuffer,
    nal_unit_type: u16,
) -> Option<&'static str> {
    let is_first_segment = buffer.read_bool(false);
    if nal_unit_type >= 16 {
        let _ = buffer.read_bool(false); // no_output_of_prior_pics_flag
    }
    let pps_id = usize::try_from(buffer.read_exp(true)).ok()?;
    let pps = state.pic_parameter_sets.get(pps_id)?;
    if !is_first_segment {
        return None;
    }
    buffer.skip_bits(pps.extra_slice_header_bits, false);
    match buffer.read_exp(true) {
        0 => Some("P"),
        1 => Some("B"),
        2 => Some("I"),
        _ => None,
    }
}

/// Stores a parameter set under its identifier. Identifiers beyond the legal range
/// are dropped.
fn register<T: Clone + Default>(sets: &mut Vec<T>, id: u32, set: T) {
    let index = match usize::try_from(id) {
        Ok(index) if index < 64 => index,
        _ => return,
    };
    if sets.len() <= index {
        sets.resize(index + 1, T::default());
    }
    sets[index] = set;
}

fn to_offset(position: usize) -> i64 {
    i64::try_from(position).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
