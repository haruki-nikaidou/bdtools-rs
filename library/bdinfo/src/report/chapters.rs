//! The `CHAPTERS` section.

use super::format::{group_signed, kbps, time_h, time_hh};
use super::table::push_row;
use crate::playlist::chapters::seconds_to_ticks;
use crate::scan::{ChapterSummary, PlaylistSummary};
use crate::ts::round_long;

const WIDTHS: [usize; 13] = [16; 13];

/// Appends one row per chapter.
pub(super) fn push_section(out: &mut String, playlist: &PlaylistSummary) {
    out.push_str("\r\nCHAPTERS:\r\n\r\n");
    push_row(
        out,
        &WIDTHS,
        [
            "Number",
            "Time In",
            "Length",
            "Avg Video Rate",
            "Max 1-Sec Rate",
            "Max 1-Sec Time",
            "Max 5-Sec Rate",
            "Max 5-Sec Time",
            "Max 10Sec Rate",
            "Max 10Sec Time",
            "Avg Frame Size",
            "Max Frame Size",
            "Max Frame Time",
        ],
    );
    let mut rule = ["--------------"; 13];
    rule[0] = "------";
    rule[1] = "-------------";
    rule[2] = "-------------";
    push_row(out, &WIDTHS, rule);
    for (index, chapter) in playlist.chapters.iter().enumerate() {
        push_chapter(out, index + 1, chapter);
    }
}

fn push_chapter(out: &mut String, number: usize, chapter: &ChapterSummary) {
    push_row(
        out,
        &WIDTHS,
        [
            &number.to_string(),
            &time_h(seconds_to_ticks(chapter.time_in)),
            &time_h(seconds_to_ticks(chapter.length)),
            &rate_cell(chapter.avg_rate),
            &rate_cell(chapter.max_1sec_rate),
            &time_hh(seconds_to_ticks(chapter.max_1sec_time)),
            &rate_cell(chapter.max_5sec_rate),
            &time_hh(seconds_to_ticks(chapter.max_5sec_time)),
            &rate_cell(chapter.max_10sec_rate),
            &time_hh(seconds_to_ticks(chapter.max_10sec_time)),
            &bytes_cell(chapter.avg_frame_size),
            &bytes_cell(chapter.max_frame_size),
            &time_hh(seconds_to_ticks(chapter.max_frame_time)),
        ],
    );
}

fn rate_cell(bits_per_second: f64) -> String {
    format!("{:>6} kbps", group_signed(kbps(bits_per_second)))
}

fn bytes_cell(bytes: f64) -> String {
    format!("{:>7} bytes", group_signed(round_long(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_sizes_round_ties_to_even() {
        assert_eq!(bytes_cell(93_296.5), " 93,296 bytes");
        assert_eq!(bytes_cell(93_297.5), " 93,298 bytes");
        assert_eq!(bytes_cell(31_000.4), " 31,000 bytes");
        assert_eq!(bytes_cell(95_000.6), " 95,001 bytes");
    }
}
