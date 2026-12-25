//! The `STREAM DIAGNOSTICS` section.

use std::collections::BTreeSet;

use super::files::clip_name;
use super::format::{fixed, group, group_signed, kbps};
use super::table::push_row;
use crate::scan::{ClipStreamTally, ClipSummary, PlaylistSummary, StreamSummary};
use crate::ts::bytes_to_f64;

const WIDTHS: [usize; 9] = [16, 16, 16, 16, 24, 24, 24, 16, 16];

/// Appends what was counted in each stream file, for the streams that the
/// playlist has. A file that several clips play appears once.
pub(super) fn push_section(out: &mut String, playlist: &PlaylistSummary) {
    out.push_str("\r\nSTREAM DIAGNOSTICS:\r\n\r\n");
    push_row(
        out,
        &WIDTHS,
        [
            "File",
            "PID",
            "Type",
            "Codec",
            "Language",
            "Seconds",
            "    Bitrate",
            "     Bytes",
            "  Packets",
        ],
    );
    push_row(
        out,
        &WIDTHS,
        [
            "----------",
            "-------------",
            "-----",
            "----------",
            "-------------",
            "--------------",
            "---------------",
            "--------------",
            "-----------",
        ],
    );
    let mut files = BTreeSet::new();
    for clip in &playlist.clips {
        if clip.streams.is_empty() || !files.insert(&clip.name) {
            continue;
        }
        for tally in &clip.streams {
            let stream = playlist
                .streams
                .iter()
                .find(|stream| stream.pid == tally.pid && stream.angle_index == 0);
            if let Some(stream) = stream {
                push_tally(out, clip, tally, stream);
            }
        }
    }
}

/// Type and codec are those of the file; only the language is the playlist's.
fn push_tally(
    out: &mut String,
    clip: &ClipSummary,
    tally: &ClipStreamTally,
    stream: &StreamSummary,
) {
    let (seconds, rate) = if clip.file_seconds > 0.0 {
        let bits_per_second = bytes_to_f64(tally.payload_bytes) * 8.0 / clip.file_seconds;
        (fixed(clip.file_seconds, 3), kbps(bits_per_second))
    } else {
        ("0".to_owned(), 0)
    };
    let language = if stream.language_code.is_empty() {
        String::new()
    } else {
        format!("{} ({})", stream.language_code, stream.language_name)
    };
    push_row(
        out,
        &WIDTHS,
        [
            &clip_name(clip),
            &format!("{} (0x{:X})", tally.pid, tally.pid.get()),
            &format!("0x{:02X}", tally.stream_type.value()),
            &tally.codec_short_name,
            &language,
            &seconds,
            &format!("{:>7} kbps", group_signed(rate)),
            &format!("{:>14}", group(tally.payload_bytes.into())),
            &format!("{:>11}", group(tally.packet_count.into())),
        ],
    );
}
