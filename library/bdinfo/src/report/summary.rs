//! The totals of a playlist: forum table, playlist report and quick summary.

use std::fmt::Write as _;

use super::format::{group, kbps, mbps, time_hh, time_hh_short};
use super::table::{push_field, push_row};
use super::{disc_info, streams};
use crate::playlist::chapters::seconds_to_ticks;
use crate::scan::{AngleTotals, Disc, PlaylistSummary, StreamSummary};
use crate::stream::TsStreamType;
use crate::ts::{bytes_to_f64, round_long};

/// Appends the table with one row that forum posts start with. It shows the first
/// video stream and up to two audio streams.
pub(super) fn push_forum_table(out: &mut String, disc: &Disc, playlist: &PlaylistSummary) {
    const WIDTHS: [usize; 9] = [64, 8, 10, 18, 18, 13, 13, 42, 25];
    push_row(out, &WIDTHS, ["", "", "", "", "", "Total", "Video", "", ""]);
    push_row(
        out,
        &WIDTHS,
        [
            "Title",
            "Codec",
            "Length",
            "Movie Size",
            "Disc Size",
            "Bitrate",
            "Bitrate",
            "Main Audio Track",
            "Secondary Audio Track",
        ],
    );
    push_row(
        out,
        &WIDTHS,
        [
            "-----",
            "------",
            "-------",
            "--------------",
            "----------------",
            "-----------",
            "-----------",
            "------------------",
            "---------------------",
        ],
    );

    let video = playlist
        .streams
        .iter()
        .find(|stream| stream.stream_type.is_video());
    // Without video the unit stays.
    let video_rate = video.map_or_else(String::new, |stream| mbps(stream.bitrate as f64));
    let audio: Vec<&StreamSummary> = playlist
        .streams
        .iter()
        .filter(|stream| stream.stream_type.is_audio())
        .collect();
    let audio_cell = |stream: Option<&StreamSummary>| stream.map(forum_audio).unwrap_or_default();
    push_row(
        out,
        &WIDTHS,
        [
            &playlist.name,
            video.map_or("", |stream| stream.codec_alt_name),
            &time_hh_short(seconds_to_ticks(playlist.total_length)),
            &group(playlist.total_packet_size().into()),
            &group(disc.full_size().into()),
            &total_bit_rate(playlist),
            &format!("{video_rate} Mbps"),
            &audio_cell(audio.first().copied()),
            &audio_cell(secondary_audio(&audio)),
        ],
    );
}

fn forum_audio(stream: &StreamSummary) -> String {
    let mut text = format!("{} {}", stream.codec_alt_name, stream.channel_description);
    if stream.bitrate > 0 {
        let _ = write!(text, " {} kbps", kbps(stream.bitrate as f64));
    }
    if stream.sample_rate > 0 && stream.bit_depth > 0 {
        let khz = round_long(f64::from(stream.sample_rate) / 1000.0);
        let _ = write!(text, " ({khz}kHz/{}-bit)", stream.bit_depth);
    }
    text
}

/// The next stream in the language of the first one. Streams meant to be mixed
/// into another one do not count, nor does stereo AC-3, which is mostly a
/// commentary.
fn secondary_audio<'a>(audio: &[&'a StreamSummary]) -> Option<&'a StreamSummary> {
    let (first, others) = audio.split_first()?;
    others
        .iter()
        .copied()
        .filter(|stream| stream.language_code == first.language_code)
        .find(|stream| match stream.stream_type {
            TsStreamType::Ac3PlusSecondaryAudio | TsStreamType::DtsHdSecondaryAudio => false,
            TsStreamType::Ac3Audio => stream.channel_count != 2,
            _ => true,
        })
}

/// Appends the `PLAYLIST REPORT` section.
pub(super) fn push_playlist_report(out: &mut String, playlist: &PlaylistSummary) {
    let length = time_hh(seconds_to_ticks(playlist.total_length));
    out.push_str("\r\nPLAYLIST REPORT:\r\n\r\n");
    push_field(out, "Name:", &playlist.name);
    push_field(out, "Length:", format_args!("{length} (h:m:s.ms)"));
    push_field(out, "Size:", total_size(playlist));
    push_field(out, "Total Bitrate:", total_bit_rate(playlist));
    if playlist.angle_count == 0 {
        return;
    }

    for (index, angle) in playlist.angle_totals().iter().enumerate() {
        push_angle(out, index + 1, angle, playlist.total_length);
    }
    push_angle_field(
        out,
        "All Angles Length:",
        &format!(
            "{} (h:m:s.ms)",
            time_hh(seconds_to_ticks(playlist.total_angle_length()))
        ),
    );
    push_angle_field(
        out,
        "All Angles Size:",
        &format!("{} bytes", group(playlist.total_angle_packet_size().into())),
    );
    push_angle_field(
        out,
        "All Angles Bitrate:",
        &format!(
            "{} Mbps",
            mbps(bytes_to_f64(playlist.total_angle_bit_rate()))
        ),
    );
}

/// Appends the angle's own values, each followed by that of the whole playlist
/// when played with this angle.
fn push_angle(out: &mut String, number: usize, angle: &AngleTotals, total_length: f64) {
    push_angle_field(
        out,
        &format!("Angle {number} Length:"),
        &format!(
            "{} (h:mm:ss.ms) / {} (h:mm:ss.ms)",
            time_hh(seconds_to_ticks(angle.length)),
            time_hh(seconds_to_ticks(total_length))
        ),
    );
    push_angle_field(
        out,
        &format!("Angle {number} Size:"),
        &format!(
            "{} bytes / {} bytes",
            group(angle.packet_size.into()),
            group(angle.timeline_packet_size.into())
        ),
    );
    push_angle_field(
        out,
        &format!("Angle {number} Total Bitrate:"),
        &format!(
            "{} Mbps / {} Mbps",
            mbps(bits_per_second(angle.packet_size, angle.length)),
            mbps(bits_per_second(angle.timeline_packet_size, total_length))
        ),
    );
}

fn push_angle_field(out: &mut String, label: &str, value: &str) {
    let _ = write!(out, "{label:<24}{value}\r\n");
}

/// Not rounded, unlike the rates of the summaries; 0 without a duration.
fn bits_per_second(bytes: u64, seconds: f64) -> f64 {
    if seconds > 0.0 {
        bytes_to_f64(bytes) * 8.0 / seconds
    } else {
        0.0
    }
}

/// Appends the `QUICK SUMMARY` section.
pub(super) fn push_quick_summary(out: &mut String, disc: &Disc, playlist: &PlaylistSummary) {
    out.push_str("QUICK SUMMARY:\r\n\r\n");
    disc_info::push_identity(out, disc);
    push_field(out, "Playlist:", &playlist.name);
    push_field(out, "Size:", total_size(playlist));
    let length = time_hh(seconds_to_ticks(playlist.total_length));
    push_field(out, "Length:", length);
    push_field(out, "Total Bitrate:", total_bit_rate(playlist));
    streams::push_summary_lines(out, &playlist.streams);
    out.push_str("\r\n");
}

fn total_size(playlist: &PlaylistSummary) -> String {
    format!("{} bytes", group(playlist.total_packet_size().into()))
}

fn total_bit_rate(playlist: &PlaylistSummary) -> String {
    format!("{} Mbps", mbps(bytes_to_f64(playlist.total_bit_rate())))
}

#[cfg(test)]
mod tests;
