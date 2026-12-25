//! Generated chapters and the templates for their names.

use std::path::Path;

use super::FlatChapter;
use crate::error::Error;
use crate::time::parse_timestamp;

pub const DEFAULT_NAME_TEMPLATE: &str = "Chapter <NUM:2>";
const DEFAULT_START_FORMAT: &str = "%H:%M:%S";

/// When a chapter is generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerateMode {
    /// At the start and wherever a file is appended.
    WhenAppending,
    /// At the start and after every interval of this many nanoseconds.
    Interval(u64),
}

impl GenerateMode {
    /// Parses `when-appending` or `interval:<time>`.
    pub fn parse(text: &str) -> Result<Self, Error> {
        if text == "when-appending" {
            return Ok(Self::WhenAppending);
        }
        let invalid = || Error::Invalid(format!("invalid chapter generation mode '{text}'"));
        let interval = text.strip_prefix("interval:").ok_or_else(invalid)?;
        let interval = u64::try_from(parse_timestamp(interval)?).map_err(|_| invalid())?;
        if interval == 0 {
            return Err(invalid());
        }
        Ok(Self::Interval(interval))
    }
}

/// Where a chapter is generated, with the values for its name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChapterPoint<'a> {
    /// The start in nanoseconds.
    pub start: u64,
    /// The appended file, if that is why the chapter exists.
    pub file: Option<&'a Path>,
    /// The title of the appended file.
    pub title: Option<&'a str>,
}

/// The start times for [`GenerateMode::Interval`] in a file of the given duration.
pub fn interval_starts(interval: u64, duration: u64) -> Vec<u64> {
    let Ok(step) = usize::try_from(interval.max(1)) else {
        return vec![0];
    };
    (0..duration.max(1)).step_by(step).collect()
}

/// Makes chapters with names from the template, numbered from `first_number`.
pub fn generate(
    points: &[ChapterPoint<'_>],
    template: &str,
    first_number: usize,
) -> Vec<FlatChapter> {
    let mut chapters = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        chapters.push(FlatChapter {
            start: point.start,
            end: None,
            name: name(template, first_number + index, point),
        });
    }
    chapters
}

/// Replaces the variables in the template. Everything that is not a variable stays.
fn name(template: &str, number: usize, point: &ChapterPoint<'_>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(position) = rest.find('<') {
        out.push_str(&rest[..position]);
        rest = &rest[position..];
        let variable = rest[1..].split_once('>');
        match variable.and_then(|(variable, _)| resolve(variable, number, point)) {
            Some(value) => {
                out.push_str(&value);
                rest = variable.map_or("", |(_, rest)| rest);
            }
            None => {
                out.push('<');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// The value of a variable, given without its angle brackets.
fn resolve(variable: &str, number: usize, point: &ChapterPoint<'_>) -> Option<String> {
    let file_part = |part: fn(&Path) -> Option<&std::ffi::OsStr>| {
        let part = point.file.and_then(part);
        part.map_or_else(String::new, |part| part.to_string_lossy().into_owned())
    };
    let (name, argument) = match variable.split_once(':') {
        Some((name, argument)) => (name, Some(argument)),
        None => (variable, None),
    };
    match (name, argument) {
        ("NUM", None) => Some(number.to_string()),
        ("NUM", Some(places)) => {
            let places = usize::from(places.parse::<u8>().ok()?);
            Some(format!("{number:0places$}"))
        }
        ("START", format) => Some(format_start(
            point.start,
            format.unwrap_or(DEFAULT_START_FORMAT),
        )),
        ("FILE_NAME", None) => Some(file_part(Path::file_stem)),
        ("FILE_NAME_WITH_EXT", None) => Some(file_part(Path::file_name)),
        ("TITLE", None) => Some(point.title.unwrap_or_default().to_owned()),
        _ => None,
    }
}

/// Replaces `%h %H %m %M %s %S %n %<1-9>n`; other codes stay.
fn format_start(start: u64, format: &str) -> String {
    let seconds = start / 1_000_000_000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let nanoseconds = format!("{:09}", start % 1_000_000_000);
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut code = chars.clone();
        let value = match code.next() {
            Some('h') => hours.to_string(),
            Some('H') => format!("{hours:02}"),
            Some('m') => minutes.to_string(),
            Some('M') => format!("{minutes:02}"),
            Some('s') => seconds.to_string(),
            Some('S') => format!("{seconds:02}"),
            Some('n') => nanoseconds.clone(),
            Some(digit @ '1'..='9') if code.next() == Some('n') => {
                nanoseconds[..usize::from(digit as u8 - b'0')].to_owned()
            }
            _ => {
                out.push('%');
                continue;
            }
        };
        out.push_str(&value);
        chars = code;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_are_parsed() {
        let parse = |text| GenerateMode::parse(text).ok();
        assert_eq!(parse("when-appending"), Some(GenerateMode::WhenAppending));
        assert_eq!(
            parse("interval:45s"),
            Some(GenerateMode::Interval(45_000_000_000))
        );
        assert_eq!(
            parse("interval:00:05:00.5"),
            Some(GenerateMode::Interval(300_500_000_000))
        );
        for text in ["", "interval", "interval:", "interval:0s", "interval:5"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn intervals_cover_the_duration() {
        assert_eq!(interval_starts(10, 25), [0, 10, 20]);
        assert_eq!(interval_starts(10, 20), [0, 10]);
        assert_eq!(interval_starts(10, 0), [0]);
    }

    #[test]
    fn templates_are_filled() {
        let point = ChapterPoint {
            start: 3_723_045_678_901,
            file: Some(Path::new("/films/part <1>.v2.mkv")),
            title: Some("Title"),
        };
        let cases = [
            (DEFAULT_NAME_TEMPLATE, "Chapter 07"),
            ("<NUM>|<NUM:1>|<NUM:3>", "7|7|007"),
            ("<START>", "01:02:03"),
            ("<START:%h-%H %m-%M %s-%S>", "1-01 2-02 3-03"),
            (
                "<START:%n %3n %9n %0n %x %>",
                "045678901 045 045678901 %0n %x %",
            ),
            (
                "<FILE_NAME>|<FILE_NAME_WITH_EXT>",
                "part <1>.v2|part <1>.v2.mkv",
            ),
            (
                "<TITLE>: a < b <OTHER> <NUM:x> <",
                "Title: a < b <OTHER> <NUM:x> <",
            ),
        ];
        for (template, expected) in cases {
            assert_eq!(name(template, 7, &point), expected);
        }
    }

    #[test]
    fn file_variables_are_empty_without_a_file() {
        let points = [
            ChapterPoint::default(),
            ChapterPoint {
                start: 5,
                ..ChapterPoint::default()
            },
        ];
        let chapters = generate(&points, "<NUM><FILE_NAME><FILE_NAME_WITH_EXT><TITLE>", 1);
        let list: Vec<_> = chapters
            .iter()
            .map(|chapter| (chapter.start, chapter.name.as_str()))
            .collect();
        assert_eq!(list, [(0, "1"), (5, "2")]);
    }
}
