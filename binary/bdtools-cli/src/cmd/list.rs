//! `bdtools list`: prints the values that options accept and the kinds of input.

use std::process::ExitCode;

use bdtools::av::ffi::demuxer_names;
use bdtools::lang::Tables;
use bdtools::lang::iso639::Entry;
use bdtools::mux::options::parse::{AUDIO_EMPHASIS, NamedValue, STEREO_MODES};

use crate::cli::list::{ListArgs, Topic};
use crate::write_stdout;

/// The kinds of input that are read without FFmpeg.
const NATIVE_TYPES: [&str; 2] = ["Matroska", "Blu-ray playlist or disc"];

pub fn run(args: &ListArgs) -> ExitCode {
    let text = match args.topic {
        Topic::Languages => languages(Tables::builtin().iso639.entries()),
        Topic::StereoModes => named_values(&STEREO_MODES),
        Topic::AudioEmphasis => named_values(&AUDIO_EMPHASIS),
        Topic::Types => types(&demuxer_names()),
    };
    write_stdout(text.as_bytes())
}

fn languages(entries: &[Entry]) -> String {
    let rows = entries
        .iter()
        .map(|entry| [entry.name, entry.alpha3_b, entry.alpha2.unwrap_or_default()]);
    table(["English name", "639-2", "639-1"], rows)
}

fn named_values(values: &[NamedValue]) -> String {
    let numbers: Vec<String> = values.iter().map(|value| value.value.to_string()).collect();
    let rows = values
        .iter()
        .zip(&numbers)
        .map(|(value, number)| [number, value.name, value.description]);
    table(["Value", "Name", "Description"], rows)
}

/// One kind of input per line, `demuxers` after the ones that need no demuxer.
fn types(demuxers: &[String]) -> String {
    let names = NATIVE_TYPES
        .into_iter()
        .chain(demuxers.iter().map(String::as_str));
    names.flat_map(|name| [name, "\n"]).collect()
}

/// Rows below a header, in aligned columns.
fn table<'a>(header: [&'a str; 3], rows: impl Iterator<Item = [&'a str; 3]> + Clone) -> String {
    let rows = std::iter::once(header).chain(rows);
    let mut widths = [0; 2];
    for row in rows.clone() {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.chars().count().max(*width);
        }
    }
    let [first, second] = widths;
    let mut out = String::new();
    for [a, b, c] in rows {
        let line = format!("{a:<first$} | {b:<second$} | {c}");
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_aligned_by_characters() {
        let entry = |name, alpha3_b, alpha2| Entry {
            alpha3_b,
            alpha3_t: None,
            alpha2,
            name,
        };
        let entries = [
            entry("Volap\u{FC}k; no other", "vol", Some("vo")),
            entry("Reserved", "qaa-qtz", None),
        ];
        assert_eq!(
            languages(&entries),
            "\
English name      | 639-2   | 639-1
Volap\u{FC}k; no other | vol     | vo
Reserved          | qaa-qtz |
"
        );
    }

    #[test]
    fn demuxers_follow_the_native_types() {
        assert_eq!(
            types(&["avi".to_owned(), "mov,mp4".to_owned()]),
            "Matroska\nBlu-ray playlist or disc\navi\nmov,mp4\n"
        );
    }
}
