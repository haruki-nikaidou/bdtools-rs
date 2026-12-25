//! Describes what an input consists of, for people and for scripts.

pub mod json;
#[cfg(test)]
mod tests;
pub mod text;

use std::collections::BTreeMap;
use std::io::Write;

use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::track::TrackKind;
use crate::matroska::{chapters, tags};
use crate::mux::options::InputSpec;
use crate::report::Reporter;
use crate::source::{self, ContainerInfo, OpenPurpose};
use crate::tags::statistics::{STATISTICS_TAGS, is_statistic};

/// The form of the description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
}

/// Whether there is a reader for the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Recognized,
    Unrecognized,
}

/// Opens an input and writes its description to `out`.
///
/// [`source::open`] answers [`Error::Unsupported`] when no reader knows the format; that is the
/// outcome [`Outcome::Unrecognized`]. Every other error means that the input cannot be read or is
/// damaged. It is returned, and in the JSON format `out` still gets a document that lists it.
pub fn identify(
    input: &InputSpec,
    format: Format,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
    out: &mut dyn Write,
) -> Result<Outcome, Error> {
    let path = input.paths.first();
    let name = path.map_or_else(String::new, |path| path.to_string_lossy().into_owned());
    let mut reporter = WarningLog {
        inner: reporter,
        warnings: Vec::new(),
    };
    let opened = source::open(input, OpenPurpose::Identify, ctx, &mut reporter);
    let warnings = reporter.warnings;
    let (description, outcome) = match (opened, format) {
        (Ok(source), Format::Text) => {
            let text = text::render(&name, source.container(), source.tracks(), source.listing());
            (text, Outcome::Recognized)
        }
        (Ok(source), Format::Json) => {
            let json = json::render(&name, source.container(), source.tracks(), &warnings);
            (json::to_text(&json), Outcome::Recognized)
        }
        (Err(Error::Unsupported(_)), Format::Text) => {
            (text::unrecognized(&name), Outcome::Unrecognized)
        }
        (Err(Error::Unsupported(_)), Format::Json) => {
            let json = json::unrecognized(&name, &warnings);
            (json::to_text(&json), Outcome::Unrecognized)
        }
        (Err(err), Format::Text) => return Err(err),
        (Err(err), Format::Json) => {
            let json = json::failed(&name, &err.to_string(), &warnings);
            out.write_all(json::to_text(&json).as_bytes())?;
            return Err(err);
        }
    };
    out.write_all(description.as_bytes())?;
    Ok(outcome)
}

/// Passes everything on and keeps the warnings.
struct WarningLog<'a> {
    inner: &'a mut dyn Reporter,
    warnings: Vec<String>,
}

impl Reporter for WarningLog<'_> {
    fn info(&mut self, msg: &str) {
        self.inner.info(msg);
    }

    fn warn(&mut self, msg: &str) {
        self.warnings.push(msg.to_owned());
        self.inner.warn(msg);
    }

    fn progress(&mut self, done: u64, total: u64) {
        self.inner.progress(done, total);
    }
}

fn kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "video",
        TrackKind::Audio => "audio",
        TrackKind::Subtitle => "subtitles",
        TrackKind::Button => "buttons",
    }
}

/// The chapters of all editions. Like in mkvmerge, nested ones are not counted.
fn chapter_count(container: &ContainerInfo) -> usize {
    let editions = container.chapters.iter().flat_map(chapters::editions);
    editions.flat_map(chapters::atoms).count()
}

/// The SimpleTag elements of the global tags. Like in mkvmerge, nested ones are not counted.
fn global_tag_count(container: &ContainerInfo) -> usize {
    container.global_tags.iter().map(simple_tag_count).sum()
}

/// The same count for every track with tags, by track ID. Statistics are left out: they describe
/// how a file was written, and a muxer writes its own.
fn track_tag_counts(container: &ContainerInfo) -> BTreeMap<u64, usize> {
    let mut counts = BTreeMap::new();
    for (tid, tag) in &container.track_tags {
        let count = match tags::string_of(tag, STATISTICS_TAGS) {
            Some(listed) => tags::simple_tags(tag)
                .filter(|simple| !is_statistic(tags::name(simple), listed))
                .count(),
            None => simple_tag_count(tag),
        };
        if count > 0 {
            *counts.entry(*tid).or_default() += count;
        }
    }
    counts
}

fn simple_tag_count(tag: &Element) -> usize {
    tags::simple_tags(tag).count()
}
