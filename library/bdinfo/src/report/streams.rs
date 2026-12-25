//! The tables of streams and the lines about them in the quick summary.

use super::format::{fixed, group_signed, kbps};
use super::table::{push_field, push_row};
use crate::scan::StreamSummary;

/// Appends a table for each kind of stream that there is.
pub(super) fn push_tables(out: &mut String, streams: &[StreamSummary]) {
    push_video_table(out, &select(streams, is_video));
    push_language_table(out, "AUDIO", &select(streams, is_audio), whole_kbps);
    push_language_table(out, "SUBTITLES", &select(streams, is_graphics), exact_kbps);
    push_language_table(out, "TEXT", &select(streams, is_text), exact_kbps);
}

/// Appends the lines of the quick summary. Text subtitles have none.
pub(super) fn push_summary_lines(out: &mut String, streams: &[StreamSummary]) {
    for stream in select(streams, is_video) {
        push_field(
            out,
            &format!("{}Video:", hidden_mark(stream)),
            format_args!(
                "{} / {} / {}",
                video_name(stream),
                video_rate(stream),
                stream.full_description
            ),
        );
    }
    for stream in select(streams, is_audio) {
        push_field(
            out,
            &format!("{}Audio:", hidden_mark(stream)),
            format_args!(
                "{} / {} / {}",
                stream.language_name, stream.codec_name, stream.full_description
            ),
        );
    }
    for stream in select(streams, is_graphics) {
        push_field(
            out,
            &format!("{}Subtitle:", hidden_mark(stream)),
            format_args!("{} / {}", stream.language_name, exact_kbps(stream).trim()),
        );
    }
}

fn is_video(stream: &StreamSummary) -> bool {
    stream.stream_type.is_video()
}

fn is_audio(stream: &StreamSummary) -> bool {
    stream.stream_type.is_audio()
}

fn is_graphics(stream: &StreamSummary) -> bool {
    stream.stream_type.is_graphics()
}

fn is_text(stream: &StreamSummary) -> bool {
    stream.stream_type.is_text()
}

fn select(streams: &[StreamSummary], kind: fn(&StreamSummary) -> bool) -> Vec<&StreamSummary> {
    streams.iter().filter(|stream| kind(stream)).collect()
}

fn push_video_table(out: &mut String, streams: &[&StreamSummary]) {
    const WIDTHS: [usize; 3] = [24, 20, 16];
    if streams.is_empty() {
        return;
    }
    out.push_str("\r\nVIDEO:\r\n\r\n");
    push_row(out, &WIDTHS, ["Codec", "Bitrate", "Description"]);
    push_row(
        out,
        &WIDTHS,
        ["---------------", "-------------", "-----------"],
    );
    for stream in streams {
        let name = format!("{}{}", hidden_mark(stream), video_name(stream));
        let cells = [&name, &video_rate(stream), &stream.full_description];
        push_row(out, &WIDTHS, cells.map(String::as_str));
    }
}

fn push_language_table(
    out: &mut String,
    title: &str,
    streams: &[&StreamSummary],
    rate: fn(&StreamSummary) -> String,
) {
    const WIDTHS: [usize; 4] = [32, 16, 16, 16];
    if streams.is_empty() {
        return;
    }
    out.push_str(&format!("\r\n{title}:\r\n\r\n"));
    push_row(
        out,
        &WIDTHS,
        ["Codec", "Language", "Bitrate", "Description"],
    );
    push_row(
        out,
        &WIDTHS,
        [
            "---------------",
            "-------------",
            "-------------",
            "-----------",
        ],
    );
    for stream in streams {
        let name = format!("{}{}", hidden_mark(stream), stream.codec_name);
        let cells = [
            &name,
            &stream.language_name,
            &rate(stream),
            &stream.full_description,
        ];
        push_row(out, &WIDTHS, cells.map(String::as_str));
    }
}

/// Marks a stream that the playlist does not list.
const fn hidden_mark(stream: &StreamSummary) -> &'static str {
    if stream.is_hidden { "* " } else { "" }
}

/// The codec name, with the number of an additional angle.
fn video_name(stream: &StreamSummary) -> String {
    match stream.angle_index {
        0 => stream.codec_name.clone(),
        angle => format!("{} ({angle})", stream.codec_name),
    }
}

/// The rate over the playing time. An additional angle also shows the rate over
/// the time in which it had data, without commas.
fn video_rate(stream: &StreamSummary) -> String {
    let rate = group_signed(kbps(stream.bitrate as f64));
    if stream.angle_index > 0 {
        format!("{rate} ({}) kbps", kbps(stream.active_bitrate as f64))
    } else {
        format!("{rate} kbps")
    }
}

fn whole_kbps(stream: &StreamSummary) -> String {
    format!("{:>5} kbps", kbps(stream.bitrate as f64))
}

/// Subtitles need so little that whole kbps would often read 0.
fn exact_kbps(stream: &StreamSummary) -> String {
    format!("{:>5} kbps", fixed(stream.bitrate as f64 / 1000.0, 2))
}
