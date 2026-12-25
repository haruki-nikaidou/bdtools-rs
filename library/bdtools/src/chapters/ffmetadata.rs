//! Chapters in FFmpeg metadata files.

use super::FlatChapter;
use crate::error::Error;

const HEADER: &str = ";FFMETADATA1";

/// Whether a file that starts with this line is an FFmpeg metadata file.
pub(super) fn is_first_line(line: &str) -> bool {
    line == HEADER
}

/// The keys of a `[CHAPTER]` block.
struct Block {
    /// Seconds per time unit as a fraction. FFmpeg uses nanoseconds when the key is missing.
    time_base: (u64, u64),
    start: Option<i64>,
    end: Option<i64>,
    title: String,
}

/// Reads the `[CHAPTER]` blocks and ignores all other metadata.
pub fn read(text: &str) -> Result<Vec<FlatChapter>, Error> {
    let mut chapters = Vec::new();
    let mut open: Option<Block> = None;
    for line in logical_lines(text) {
        if line.starts_with([';', '#']) {
            continue;
        }
        if line.starts_with('[') {
            if let Some(block) = open.take() {
                chapters.push(chapter(block)?);
            }
            if line.trim_end() == "[CHAPTER]" {
                open = Some(Block {
                    time_base: (1, 1_000_000_000),
                    start: None,
                    end: None,
                    title: String::new(),
                });
            }
            continue;
        }
        let Some((block, (key, value))) = open.as_mut().zip(split_pair(line)) else {
            continue;
        };
        let invalid = || Error::Invalid(format!("invalid chapter {key} '{value}'"));
        match key.as_str() {
            "TIMEBASE" => block.time_base = parse_time_base(&value).ok_or_else(invalid)?,
            "START" => block.start = Some(value.trim().parse().map_err(|_| invalid())?),
            "END" => block.end = Some(value.trim().parse().map_err(|_| invalid())?),
            "title" => block.title = value,
            _ => {}
        }
    }
    if let Some(block) = open {
        chapters.push(chapter(block)?);
    }
    Ok(chapters)
}

fn chapter(block: Block) -> Result<FlatChapter, Error> {
    let (num, den) = block.time_base;
    // Chapters cannot start before the file does.
    let ns = |time: i64| {
        let time = u128::from(u64::try_from(time).unwrap_or(0));
        let scaled = time * u128::from(num) * 1_000_000_000;
        let ns = (scaled + u128::from(den) / 2) / u128::from(den);
        u64::try_from(ns).map_err(|_| Error::Invalid("a chapter time is too large".to_owned()))
    };
    let start = block
        .start
        .ok_or_else(|| Error::Invalid("a chapter has no START".to_owned()))?;
    Ok(FlatChapter {
        start: ns(start)?,
        end: block.end.map(ns).transpose()?,
        name: block.title,
    })
}

fn parse_time_base(value: &str) -> Option<(u64, u64)> {
    let (num, den) = value.trim().split_once('/')?;
    let num = num.parse::<u32>().ok()?;
    let den = den.parse::<u32>().ok().filter(|&den| den > 0)?;
    Some((num.into(), den.into()))
}

/// Splits the text at line feeds that have no backslash in front.
fn logical_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'\n' => {
                lines.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    lines.push(&text[start..]);
    for line in &mut lines {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

/// Splits a line at the first equals sign that has no backslash in front, and removes the
/// backslashes.
fn split_pair(line: &str) -> Option<(String, String)> {
    let mut key = None;
    let mut current = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => current.extend(chars.next()),
            '=' if key.is_none() => key = Some(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    Some((key?, current))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_blocks_are_read() {
        let text = ";FFMETADATA1\r\ntitle=film\n# comment\n\
                    [CHAPTER]\r\nTIMEBASE=1/1000\nSTART=1500\r\nEND=2500\ntitle=a\\=b\\\nc=d\\;\\\\\n\
                    [STREAM]\nSTART=x\ntitle=stream\n\
                    [CHAPTER]\nTIMEBASE=1/3\nSTART=2\n\
                    [CHAPTER]\nSTART=-5\nEND=7\ntitle=last";
        let chapter = |start, end, name: &str| FlatChapter {
            start,
            end,
            name: name.to_owned(),
        };
        assert_eq!(
            read(text).unwrap(),
            [
                chapter(1_500_000_000, Some(2_500_000_000), "a=b\nc=d;\\"),
                chapter(666_666_667, None, ""),
                chapter(0, Some(7), "last"),
            ]
        );
    }

    #[test]
    fn invalid_blocks_are_rejected() {
        for block in [
            "END=1",
            "START=x",
            "START=1\nEND=",
            "START=1\nTIMEBASE=1",
            "START=1\nTIMEBASE=1/0",
            "START=9223372036854775807\nTIMEBASE=1/1",
        ] {
            let text = format!("{HEADER}\n[CHAPTER]\n{block}\n");
            assert!(read(&text).is_err(), "{block}");
        }
    }
}
