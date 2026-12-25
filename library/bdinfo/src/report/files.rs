//! The `FILES` section.

use super::format::{group, group_signed, kbps, time_h};
use super::table::push_row;
use crate::playlist::chapters::seconds_to_ticks;
use crate::scan::{ClipSummary, PlaylistSummary};
use crate::ts::bytes_to_f64;

const WIDTHS: [usize; 5] = [16; 5];

/// Appends one row per clip, those of additional angles included.
pub(super) fn push_section(out: &mut String, playlist: &PlaylistSummary) {
    out.push_str("\r\nFILES:\r\n\r\n");
    push_row(
        out,
        &WIDTHS,
        ["Name", "Time In", "Length", "Size", "Total Bitrate"],
    );
    push_row(
        out,
        &WIDTHS,
        [
            "---------------",
            "-------------",
            "-------------",
            "-------------",
            "-------------",
        ],
    );
    for clip in &playlist.clips {
        let rate = group_signed(kbps(bytes_to_f64(clip.packet_bit_rate())));
        push_row(
            out,
            &WIDTHS,
            [
                &clip_name(clip),
                &time_h(seconds_to_ticks(clip.relative_time_in)),
                &time_h(seconds_to_ticks(clip.length)),
                &group(clip.packet_size().into()),
                &format!("{rate:>6} kbps"),
            ],
        );
    }
}

/// The name of the file that was read, with the number of an additional angle.
pub(super) fn clip_name(clip: &ClipSummary) -> String {
    if clip.angle_index > 0 {
        format!("{} ({})", clip.display_name, clip.angle_index)
    } else {
        clip.display_name.clone()
    }
}
