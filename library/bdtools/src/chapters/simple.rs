//! The simple chapter format of the OGM tools: pairs of `CHAPTERnn=` and `CHAPTERnnNAME=` lines.

use std::fmt::Write as _;

use super::FlatChapter;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::Language;
use crate::matroska::chapters::{atoms, display_name, displays, editions, is_enabled, is_hidden};
use crate::matroska::schema::ids;
use crate::time::{format_timestamp, parse_timestamp};

/// Written for chapters without a name.
const EMPTY_NAME: &str = "–";

/// Whether a file that starts with this line has the simple format.
pub(super) fn is_first_line(line: &str) -> bool {
    split_start(line).is_some()
}

/// Splits `CHAPTERnn=HH:MM:SS.mmm` and returns the time.
fn split_start(line: &str) -> Option<&str> {
    let (key, value) = split_number(line)?;
    key.is_empty().then_some(value)
}

/// Splits `CHAPTERnnNAME=text` and returns the text.
fn split_name(line: &str) -> Option<&str> {
    let (key, value) = split_number(line)?;
    key.eq_ignore_ascii_case("NAME").then_some(value)
}

/// Returns what stands between the number and the equals sign, and what stands behind that.
fn split_number(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let prefix = key.get(..7)?;
    let number = &key[7..];
    let suffix = number.trim_start_matches(|c: char| c.is_ascii_digit());
    let matches = prefix.eq_ignore_ascii_case("CHAPTER") && suffix.len() < number.len();
    matches.then_some((suffix, value))
}

/// Reads the pairs of lines.
pub fn read(text: &str) -> Result<Vec<FlatChapter>, Error> {
    let mut chapters = Vec::new();
    let mut start = None;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let invalid = |msg: &str| Error::Invalid(format!("line {}: {msg}", index + 1));
        start = match start {
            None => {
                let time =
                    split_start(line).ok_or_else(|| invalid("expected CHAPTERnn=HH:MM:SS.mmm"))?;
                Some(parse_time(time).ok_or_else(|| invalid("invalid chapter time"))?)
            }
            Some(start) => {
                let name = split_name(line).ok_or_else(|| invalid("expected CHAPTERnnNAME="))?;
                chapters.push(FlatChapter {
                    start,
                    end: None,
                    name: name.to_owned(),
                });
                None
            }
        };
    }
    if start.is_some() {
        return Err(Error::Invalid("the last chapter has no name".to_owned()));
    }
    Ok(chapters)
}

/// Parses `HH:MM:SS.mmm` with 1 to 9 decimals after a point or a comma.
fn parse_time(time: &str) -> Option<u64> {
    let time = time.trim().replace(',', ".");
    let (clock, _) = time.split_once('.')?;
    if clock.matches(':').count() != 2 {
        return None;
    }
    u64::try_from(parse_timestamp(&time).ok()?).ok()
}

/// Writes the enabled, visible chapters on the top level of all editions by start time. With a
/// language, only names in that language are used.
pub fn write(chapters: &Element, language: Option<&Language>) -> String {
    let mut list: Vec<(u64, &str)> = Vec::new();
    for atom in editions(chapters).flat_map(atoms) {
        if is_enabled(atom) && !is_hidden(atom) {
            let start = atom.uint_of(ids::CHAPTER_TIME_START).unwrap_or(0);
            list.push((start, name_in(atom, language)));
        }
    }
    list.sort_unstable();
    let mut out = String::new();
    for (index, (start, name)) in list.into_iter().enumerate() {
        let number = index + 1;
        let time = format_timestamp(i64::try_from(start).unwrap_or(i64::MAX));
        // Nine decimals are cut down to three.
        let time = &time[..time.len() - 6];
        let name = if name.is_empty() { EMPTY_NAME } else { name };
        // A line break would end the entry.
        let name = name.replace(['\r', '\n'], " ");
        writeln!(out, "CHAPTER{number:02}={time}").expect("a string takes everything");
        writeln!(out, "CHAPTER{number:02}NAME={name}").expect("a string takes everything");
    }
    out
}

/// The first name, or the first one in the given language; empty when there is none.
fn name_in<'a>(atom: &'a Element, language: Option<&Language>) -> &'a str {
    let matches = |display: &&Element| {
        language.is_none_or(|language| {
            display
                .find_all(ids::CHAP_LANGUAGE)
                .any(|code| code.as_text() == Some(&language.iso639_2))
        })
    };
    displays(atom)
        .find(matches)
        .and_then(display_name)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(start: u64, name: &str) -> FlatChapter {
        FlatChapter {
            start,
            end: None,
            name: name.to_owned(),
        }
    }

    #[test]
    fn pairs_of_lines_are_read() {
        let text = "\r\nCHAPTER01=00:00:00.000\r\nCHAPTER01NAME=Intro\r\n\r\n\
                    CHAPTER02=00:02:30,5\nCHAPTER02NAME=\n\
                    chapter3=100:59:59.123456789\nchapter3name=a=b";
        assert_eq!(
            read(text).unwrap(),
            [
                chapter(0, "Intro"),
                chapter(150_500_000_000, ""),
                chapter(363_599_123_456_789, "a=b"),
            ]
        );
    }

    #[test]
    fn malformed_files_are_rejected() {
        for text in [
            "CHAPTER01=00:00:00.000",
            "CHAPTER01=00:00:00.000\nCHAPTER02=00:00:01.000",
            "CHAPTER01NAME=x\nCHAPTER01=00:00:00.000",
            "CHAPTER01=00:60:00.000\nCHAPTER01NAME=x",
            "CHAPTER01=00:00:60.000\nCHAPTER01NAME=x",
            "CHAPTER01=00:00:00\nCHAPTER01NAME=x",
            "CHAPTER01=00:00.000\nCHAPTER01NAME=x",
            "CHAPTER01=00:00:00.\nCHAPTER01NAME=x",
            "CHAPTER01=00:00:00.1234567890\nCHAPTER01NAME=x",
            "CHAPTER=00:00:00.000\nCHAPTERNAME=x",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
        let err = read("CHAPTER01=00:00:00.000\n\nx").unwrap_err();
        assert!(err.to_string().starts_with("line 3: "));
    }

    #[test]
    fn visible_top_level_chapters_are_written_in_order() {
        let atom = |start: u64, names: &[(&str, &str)], more: Vec<Element>| {
            let mut children = vec![Element::uint(ids::CHAPTER_TIME_START, start)];
            for &(name, language) in names {
                children.push(Element::master(
                    ids::CHAPTER_DISPLAY,
                    vec![
                        Element::text(ids::CHAP_STRING, name),
                        Element::text(ids::CHAP_LANGUAGE, language),
                    ],
                ));
            }
            children.extend(more);
            Element::master(ids::CHAPTER_ATOM, children)
        };
        let edition = |atoms| Element::master(ids::EDITION_ENTRY, atoms);
        let nested = atom(1, &[("nested", "eng")], vec![]);
        let chapters = Element::master(
            ids::CHAPTERS,
            vec![
                edition(vec![
                    atom(
                        3_000_000_000,
                        &[("three", "eng"), ("drei", "ger")],
                        vec![nested],
                    ),
                    atom(1, &[("", "eng")], vec![]),
                    atom(
                        2,
                        &[("hidden", "eng")],
                        vec![Element::uint(ids::CHAPTER_FLAG_HIDDEN, 1)],
                    ),
                    atom(
                        2,
                        &[("disabled", "eng")],
                        vec![Element::uint(ids::CHAPTER_FLAG_ENABLED, 0)],
                    ),
                ]),
                edition(vec![
                    atom(2_999_999_999, &[("b", "eng")], vec![]),
                    atom(2_999_999_999, &[("a", "eng")], vec![]),
                ]),
            ],
        );
        assert_eq!(
            write(&chapters, None),
            "CHAPTER01=00:00:00.000\nCHAPTER01NAME=–\n\
             CHAPTER02=00:00:02.999\nCHAPTER02NAME=a\n\
             CHAPTER03=00:00:02.999\nCHAPTER03NAME=b\n\
             CHAPTER04=00:00:03.000\nCHAPTER04NAME=three\n"
        );
        let german = Language {
            ietf: "de".to_owned(),
            iso639_2: "ger".to_owned(),
        };
        let text = write(&chapters, Some(&german));
        assert!(text.ends_with("CHAPTER03NAME=–\nCHAPTER04=00:00:03.000\nCHAPTER04NAME=drei\n"));
    }
}
