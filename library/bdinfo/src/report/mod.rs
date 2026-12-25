//! The text report of a scanned disc and the words around it.
//!
//! The library only composes strings; printing and saving them is up to the
//! front-end.
//!
//! People paste these reports into forums and feed them to other tools, so every
//! byte is a contract, trailing spaces included. Lines end in CRLF. Times are
//! truncated; all other numbers are rounded to nearest, ties to even, after
//! floating-point operations whose order matters.

mod chapters;
mod diagnostics;
mod disc_info;
mod files;
pub mod format;
mod streams;
mod summary;
mod table;

use std::fmt::Write as _;

use crate::error::ScanError;
use crate::playlist::order::PlaylistFilter;
use crate::scan::{Disc, PlaylistSummary};

/// Characters that Windows does not allow in file names, path separators
/// included.
const ILLEGAL_IN_FILE_NAMES: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// A number with its noun, such as `1 error` or `2 errors`. `noun` is the
/// singular, and its plural must end in a plain `s`.
#[must_use]
pub fn counted(n: usize, noun: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{plural}")
}

/// The file name under which the report of the disc `label` is saved.
///
/// The label comes from the disc, so characters that could lead out of the
/// chosen directory or that a file system may reject become `_`, on every
/// platform alike.
#[must_use]
pub fn file_name(label: &str) -> String {
    let label = label.replace(
        |c: char| c.is_control() || ILLEGAL_IN_FILE_NAMES.contains(&c),
        "_",
    );
    format!("BDINFO.{label}.txt")
}

/// Which optional sections the report has. By default it has all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
    /// The `STREAM DIAGNOSTICS` section.
    pub stream_diagnostics: bool,
    /// The `QUICK SUMMARY` section.
    pub quick_summary: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            stream_diagnostics: true,
            quick_summary: true,
        }
    }
}

/// The report of all playlists that are neither short nor looping.
#[must_use]
pub fn render(disc: &Disc, errors: &[ScanError]) -> String {
    let order = disc.presentation_order(&PlaylistFilter::default());
    render_with(disc, &order, errors, RenderOptions::default())
}

/// The report of the playlists at the indices `order`. Indices out of range are
/// ignored. `errors` are listed ahead of the playlists.
#[must_use]
pub fn render_with(
    disc: &Disc,
    order: &[usize],
    errors: &[ScanError],
    options: RenderOptions,
) -> String {
    let mut out = String::new();
    disc_info::push_header(&mut out, disc);
    push_warnings(&mut out, errors);
    for playlist in order.iter().filter_map(|&index| disc.playlists.get(index)) {
        push_playlist(&mut out, disc, playlist, options);
    }
    out
}

fn push_warnings(out: &mut String, errors: &[ScanError]) {
    if errors.is_empty() {
        return;
    }
    out.push_str("WARNING: File errors were encountered during scan:\r\n");
    for error in errors {
        let _ = write!(out, "\r\n{}\t{}\r\n", error.file, error.reason);
    }
}

fn push_playlist(
    out: &mut String,
    disc: &Disc,
    playlist: &PlaylistSummary,
    options: RenderOptions,
) {
    let _ = write!(
        out,
        "\r\n\
         ********************\r\n\
         PLAYLIST: {}\r\n\
         ********************\r\n\
         \r\n\
         <--- BEGIN FORUMS PASTE --->\r\n\
         [code]\r\n",
        playlist.name
    );
    summary::push_forum_table(out, disc, playlist);
    out.push_str("[/code]\r\n\r\n[code]\r\n");
    disc_info::push_forum_disc_info(out, disc);
    summary::push_playlist_report(out, playlist);
    if playlist.has_hidden_streams() {
        out.push_str("\r\n(*) Indicates included stream hidden by this playlist.\r\n");
    }
    streams::push_tables(out, &playlist.streams);
    files::push_section(out, playlist);
    chapters::push_section(out, playlist);
    if options.stream_diagnostics {
        diagnostics::push_section(out, playlist);
    }
    out.push_str("\r\n[/code]\r\n<---- END FORUMS PASTE ---->\r\n\r\n");
    if options.quick_summary {
        summary::push_quick_summary(out, disc, playlist);
    }
}

#[cfg(test)]
mod tests;
