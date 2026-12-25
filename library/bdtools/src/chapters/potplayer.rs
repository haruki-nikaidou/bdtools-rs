//! PotPlayer bookmark files: lines `N=<ms>*<title>*<thumbnail>` below `[Bookmark]`.

use super::FlatChapter;
use crate::error::Error;

const SECTION: &str = "[Bookmark]";

/// Whether a file that starts with this line is a bookmark file.
pub(super) fn is_first_line(line: &str) -> bool {
    line.eq_ignore_ascii_case(SECTION)
}

/// Reads the bookmarks.
pub fn read(text: &str) -> Result<Vec<FlatChapter>, Error> {
    let mut chapters = Vec::new();
    let mut in_section = false;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = is_first_line(line);
            continue;
        }
        let Some((_, bookmark)) = line.split_once('=').filter(|_| in_section) else {
            continue;
        };
        // PotPlayer ends the list with an entry that has no value.
        if bookmark.is_empty() {
            continue;
        }
        let chapter = parse_bookmark(bookmark)
            .ok_or_else(|| Error::Invalid(format!("line {}: invalid bookmark", index + 1)))?;
        chapters.push(chapter);
    }
    Ok(chapters)
}

fn parse_bookmark(bookmark: &str) -> Option<FlatChapter> {
    let (milliseconds, title) = bookmark.split_once('*')?;
    let start = milliseconds.parse::<u64>().ok()?.checked_mul(1_000_000)?;
    let name = match title.rsplit_once('*') {
        Some((name, thumbnail)) if thumbnail.bytes().all(|byte| byte.is_ascii_hexdigit()) => name,
        _ => title,
    };
    Some(FlatChapter {
        start,
        end: None,
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_are_read_without_thumbnails() {
        let text = "[Bookmark]\r\n0=0*Opening*28000000AF\r\n1=61500*a*b\r\n2=90000*c = d\r\n3=\r\n\
                    [Other]\r\n0=x\r\n";
        let list: Vec<_> = read(text)
            .unwrap()
            .into_iter()
            .map(|chapter| (chapter.start, chapter.name))
            .collect();
        let expected = [
            (0, "Opening"),
            // "b" could be a thumbnail as well; the format cannot tell.
            (61_500_000_000, "a"),
            (90_000_000_000, "c = d"),
        ];
        assert_eq!(list, expected.map(|(start, name)| (start, name.to_owned())));
    }

    #[test]
    fn malformed_bookmarks_are_rejected() {
        for line in ["0=5", "0=x*y", "0=-1*y", "0=99999999999999999*y"] {
            assert!(read(&format!("[Bookmark]\n{line}")).is_err(), "{line}");
        }
    }
}
