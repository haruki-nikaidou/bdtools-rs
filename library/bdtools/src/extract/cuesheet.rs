//! Makes a cue sheet from the chapters and tags.

use std::fmt::Write as _;
use std::path::Path;

use super::{Destination, ParseMode, Source};
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::chapters::{atoms, display_name, displays, editions, time_start, uid};
use crate::matroska::schema::ids;
use crate::matroska::tags::{
    attachment_uids, chapter_uids, edition_uids, entries, string_of, track_uids,
};

const FRAMES_PER_SECOND: u64 = 75;
const NS_PER_SECOND: u64 = 1_000_000_000;

/// Writes a cue sheet for the source file; nothing when it lacks chapters or tags.
pub fn cuesheet(src: &Path, destination: Destination<'_>, mode: ParseMode) -> Result<(), Error> {
    let mut source = Source::open(src, mode)?;
    destination.check(&source)?;
    match text_for(&mut source, src)? {
        Some(text) => destination.write(&text),
        None => Ok(()),
    }
}

/// The cue sheet that describes the audio in the file `audio`.
pub(super) fn text_for(source: &mut Source, audio: &Path) -> Result<Option<String>, Error> {
    let chapters = source.load(ids::CHAPTERS)?;
    let tags = source.load(ids::TAGS)?;
    let name = audio.file_name().unwrap_or_default().to_string_lossy();
    Ok(chapters
        .filter(|chapters| editions(chapters).flat_map(atoms).next().is_some())
        .zip(tags.filter(|tags| entries(tags).next().is_some()))
        .map(|(chapters, tags)| format(&chapters, &tags, &name)))
}

fn format(chapters: &Element, tags: &Element, file_name: &str) -> String {
    let mut out = String::from("\u{FEFF}");
    let global = |name| {
        let mut tags = entries(tags).filter(|tag| is_global(tag));
        tags.find_map(|tag| string_of(tag, name))
    };
    push(&mut out, "CATALOG ", global("CATALOG_NUMBER"));
    push_quoted(&mut out, "PERFORMER ", global("ARTIST"));
    push_quoted(&mut out, "TITLE ", global("TITLE"));
    push_quoted(&mut out, "REM DATE ", global("DATE_RELEASED"));
    push(&mut out, "REM DISCID ", global("DISCID"));
    let file_name = clean(file_name, true);
    writeln!(out, "FILE \"{file_name}\" WAVE").expect("a string takes everything");

    for (index, atom) in editions(chapters).flat_map(atoms).enumerate() {
        writeln!(out, "  TRACK {:02} AUDIO", index + 1).expect("a string takes everything");
        let own = |name| {
            let mut tags = entries(tags)
                .filter(|tag| uid(atom).is_some_and(|uid| chapter_uids(tag).any(|own| own == uid)));
            tags.find_map(|tag| string_of(tag, name))
        };
        push_quoted(&mut out, "    TITLE ", own("TITLE"));
        push_quoted(&mut out, "    PERFORMER ", own("ARTIST"));
        push(&mut out, "    ISRC ", own("ISRC"));
        push(&mut out, "    FLAGS ", own("CDAUDIO_TRACK_FLAGS"));
        for (number, start) in indices(atom) {
            push(
                &mut out,
                &format!("    INDEX {number:02} "),
                Some(&position(start)),
            );
        }
    }
    out
}

/// Whether a Tag applies to the whole file.
fn is_global(tag: &Element) -> bool {
    track_uids(tag).next().is_none()
        && edition_uids(tag).next().is_none()
        && chapter_uids(tag).next().is_none()
        && attachment_uids(tag).next().is_none()
}

/// The numbers and start times from the nested chapters called `INDEX nn`. Without them, the
/// start of the chapter is index 1.
fn indices(atom: &Element) -> Vec<(u32, u64)> {
    let mut indices = Vec::new();
    for nested in atoms(atom) {
        let number = displays(nested)
            .filter_map(display_name)
            .find_map(|name| name.strip_prefix("INDEX ")?.trim().parse().ok());
        if let Some(number) = number {
            indices.push((number, time_start(nested).unwrap_or(0)));
        }
    }
    if indices.is_empty() {
        indices.push((1, time_start(atom).unwrap_or(0)));
    }
    indices
}

/// `MM:SS:FF`, rounded to the nearest CD frame.
fn position(ns: u64) -> String {
    let frames = u128::from(ns) * u128::from(FRAMES_PER_SECOND);
    let frames = (frames + u128::from(NS_PER_SECOND / 2)) / u128::from(NS_PER_SECOND);
    let per_second = u128::from(FRAMES_PER_SECOND);
    let seconds = frames / per_second;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 60,
        seconds % 60,
        frames % per_second
    )
}

fn push(out: &mut String, command: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        out.push_str(command);
        out.push_str(&clean(value, false));
        out.push('\n');
    }
}

fn push_quoted(out: &mut String, command: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        out.push_str(command);
        writeln!(out, "\"{}\"", clean(value, true)).expect("a string takes everything");
    }
}

/// Cue sheets have no way to escape line breaks and quotes.
fn clean(value: &str, quoted: bool) -> String {
    let value = value.replace(['\r', '\n'], " ");
    if quoted {
        value.replace('"', "'")
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chapters::cue;
    use crate::rng::UidSource;

    const SHEET: &str = "\u{FEFF}CATALOG 1234567890123
PERFORMER \"Album Artist\"
TITLE \"Album Title\"
REM DATE \"1999\"
REM DISCID 860B640B
FILE \"x.wav\" WAVE
  TRACK 01 AUDIO
    TITLE \"First\"
    PERFORMER \"Track Artist\"
    ISRC ABCDE1234567
    FLAGS DCP PRE
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE \"Second\"
    PERFORMER \"Album Artist\"
    INDEX 00 00:02:10
    INDEX 01 61:03:37
    INDEX 02 100:00:74
";

    #[test]
    fn a_cue_sheet_survives_the_round_trip() {
        let text = SHEET.trim_start_matches('\u{FEFF}');
        let loaded = cue::read(text, "%t", &mut UidSource::Seeded(1)).unwrap();
        let tags = Element::master(ids::TAGS, loaded.tags);
        assert_eq!(format(&loaded.chapters, &tags, "x.wav"), SHEET);
    }

    #[test]
    fn plain_chapters_start_at_index_1() {
        let start = Element::uint(ids::CHAPTER_TIME_START, 1_500_000_000);
        let atom = Element::master(ids::CHAPTER_ATOM, vec![start]);
        let edition = Element::master(ids::EDITION_ENTRY, vec![atom]);
        let chapters = Element::master(ids::CHAPTERS, vec![edition]);
        let tag = crate::tags::simple_tag("TITLE", "a \"b\"\nc");
        let tag = Element::master(ids::TAG, vec![tag]);
        let tags = Element::master(ids::TAGS, vec![tag]);
        assert_eq!(
            format(&chapters, &tags, "a.mkv"),
            "\u{FEFF}TITLE \"a 'b' c\"\nFILE \"a.mkv\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:01:38\n"
        );
    }
}
