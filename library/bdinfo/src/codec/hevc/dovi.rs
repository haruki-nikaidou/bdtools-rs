//! Name of the HDR format, Dolby Vision included.

use super::sei::HdrMetadata;
use super::sps::{Colour, SeqParameterSet};
use crate::stream::Pid;

/// Lowest PID of an enhancement layer. On Blu-ray only Dolby Vision has one, so
/// the PID identifies it and no Dolby Vision metadata is read.
const FIRST_ENHANCEMENT_LAYER: Pid = Pid::new(4117);

/// The HDR format of a 10-bit BT.2020 PQ stream that has a mastering display or
/// HDR10+ metadata; `None` for all others.
pub(super) fn hdr_format(
    sps: &SeqParameterSet,
    hdr: &HdrMetadata,
    pid: Pid,
) -> Option<&'static str> {
    let is_bt2020_pq = matches!(
        sps.colour(),
        Some(Colour {
            primaries: 9,
            transfer: 16,
            matrix: 9 | 10,
        })
    );
    let is_hdr = is_bt2020_pq
        && sps.bit_depth_luma_minus8 == 2
        && sps.chroma_format_idc == 1
        && (hdr.mastering_display.is_some() || hdr.is_hdr10_plus);
    if !is_hdr {
        None
    } else if pid >= FIRST_ENHANCEMENT_LAYER {
        Some("Dolby Vision")
    } else if hdr.is_hdr10_plus {
        Some("HDR10+")
    } else {
        Some("HDR10")
    }
}
