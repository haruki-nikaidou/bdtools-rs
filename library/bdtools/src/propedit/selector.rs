//! Selectors name what an action applies to: headers, tags or attachments.
//!
//! The keywords of a selector are case-insensitive; file names, attachment names and MIME types
//! are not.

use std::path::PathBuf;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::attachments;
use crate::matroska::schema::ids;
use crate::matroska::track::{self, TrackKind};

/// The headers that the following property changes apply to (`--edit`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditSelector {
    /// `info`, `segment_info` or `segmentinfo`
    Info,
    /// `track:…`
    Track(TrackSelector),
}

/// One track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSelector {
    /// `N`: the Nth track, from 1.
    Position(u64),
    /// `vN`, `aN`, `sN` or `bN`: the Nth track of a kind, from 1.
    KindPosition(TrackKind, u64),
    /// `=UID`
    Uid(u64),
    /// `@NUMBER`: the TrackNumber.
    Number(u64),
}

/// The tags to replace (`--tags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagSelector {
    All,
    /// Tags that apply to no particular track.
    Global,
    Track(TrackSelector),
}

/// One or more attachments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentSelector {
    /// `N`: the Nth attachment, from 1.
    Id(u64),
    /// `=UID`
    Uid(u64),
    /// `name:…`
    Name(String),
    /// `mime-type:…`
    MimeType(String),
}

impl EditSelector {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let lower = text.to_ascii_lowercase();
        if matches!(lower.as_str(), "info" | "segment_info" | "segmentinfo") {
            return Ok(Self::Info);
        }
        lower
            .strip_prefix("track:")
            .and_then(TrackSelector::parse)
            .map(Self::Track)
            .ok_or_else(|| Error::Invalid(format!("invalid edit selector '{text}'")))
    }
}

impl TrackSelector {
    /// Parses what follows `track:`, in lower case.
    fn parse(text: &str) -> Option<Self> {
        if let Some(uid) = text.strip_prefix('=') {
            return parse_number(uid).map(Self::Uid);
        }
        if let Some(number) = text.strip_prefix('@') {
            return parse_number(number).map(Self::Number);
        }
        let kind = match text.chars().next()? {
            'v' => TrackKind::Video,
            'a' => TrackKind::Audio,
            's' => TrackKind::Subtitle,
            'b' => TrackKind::Button,
            _ => return parse_position(text).map(Self::Position),
        };
        parse_position(&text[1..]).map(|n| Self::KindPosition(kind, n))
    }

    /// The index of the selected TrackEntry among the children of a Tracks element.
    pub fn resolve(&self, tracks: &Element) -> Result<usize, Error> {
        let entries = || {
            tracks
                .children()
                .iter()
                .enumerate()
                .filter(|(_, child)| child.id == ids::TRACK_ENTRY)
        };
        let nth = |kind: Option<TrackKind>, n: u64| {
            entries()
                .filter(|(_, entry)| kind.is_none() || track::kind(entry) == kind)
                .nth(usize::try_from(n - 1).ok()?)
        };
        let found = match *self {
            Self::Position(n) => nth(None, n),
            Self::KindPosition(kind, n) => nth(Some(kind), n),
            Self::Uid(uid) => entries().find(|(_, entry)| track::uid(entry) == Some(uid)),
            Self::Number(number) => {
                entries().find(|(_, entry)| track::number(entry) == Some(number))
            }
        };
        found
            .map(|(index, _)| index)
            .ok_or_else(|| Error::Invalid(format!("no track matches the selector '{self}'")))
    }
}

/// The selector as it is typed, `track:` included.
impl std::fmt::Display for TrackSelector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Position(n) => write!(f, "track:{n}"),
            Self::KindPosition(kind, n) => {
                let letter = match kind {
                    TrackKind::Video => 'v',
                    TrackKind::Audio => 'a',
                    TrackKind::Subtitle => 's',
                    TrackKind::Button => 'b',
                };
                write!(f, "track:{letter}{n}")
            }
            Self::Uid(uid) => write!(f, "track:={uid}"),
            Self::Number(number) => write!(f, "track:@{number}"),
        }
    }
}

impl TagSelector {
    /// Parses `all:<file>`, `global:<file>` or `track:<track>:<file>`. Without a file name the
    /// tags are to be removed.
    pub fn parse(text: &str) -> Result<(Self, Option<PathBuf>), Error> {
        let parsed = text.split_once(':').and_then(|(keyword, rest)| {
            match keyword.to_ascii_lowercase().as_str() {
                "all" => Some((Self::All, rest)),
                "global" => Some((Self::Global, rest)),
                "track" => {
                    let (track, file) = rest.split_once(':')?;
                    let track = TrackSelector::parse(&track.to_ascii_lowercase())?;
                    Some((Self::Track(track), file))
                }
                _ => None,
            }
        });
        let (selector, file) =
            parsed.ok_or_else(|| Error::Invalid(format!("invalid tag selector '{text}'")))?;
        Ok((selector, (!file.is_empty()).then(|| file.into())))
    }
}

impl AttachmentSelector {
    /// Parses the selector of an attachment to update or delete.
    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::parse_parts(text).ok_or_else(|| invalid_attachment(text))
    }

    /// Parses `<selector>:<file>`, the attachment to replace and the file to replace it with. A
    /// colon in a name or a MIME type is written as `\c`.
    pub fn parse_with_file(text: &str) -> Result<(Self, PathBuf), Error> {
        // The first colon of `name:` and `mime-type:` belongs to the selector.
        let start = strip_keyword(text, "name:")
            .or_else(|| strip_keyword(text, "mime-type:"))
            .map_or(0, |rest| text.len() - rest.len());
        let parsed = text[start..].find(':').and_then(|colon| {
            let selector = Self::parse_parts(&text[..start + colon])?;
            let file = &text[start + colon + 1..];
            (!file.is_empty()).then(|| (selector, file.into()))
        });
        parsed.ok_or_else(|| invalid_attachment(text))
    }

    fn parse_parts(text: &str) -> Option<Self> {
        let unescape = |value: &str| value.replace("\\c", ":");
        if let Some(name) = strip_keyword(text, "name:") {
            Some(Self::Name(unescape(name)))
        } else if let Some(mime_type) = strip_keyword(text, "mime-type:") {
            Some(Self::MimeType(unescape(mime_type)))
        } else if let Some(uid) = text.strip_prefix('=') {
            parse_number(uid).map(Self::Uid)
        } else {
            parse_position(text).map(Self::Id)
        }
    }

    /// The indices of the selected AttachedFile elements among the children of an Attachments
    /// element; at least one.
    pub fn resolve(&self, attachments: &Element) -> Result<Vec<usize>, Error> {
        let files = attachments
            .children()
            .iter()
            .enumerate()
            .filter(|(_, child)| child.id == ids::ATTACHED_FILE);
        let found: Vec<usize> = files
            .zip(1..)
            .filter(|&((_, file), id)| match self {
                Self::Id(wanted) => id == *wanted,
                Self::Uid(uid) => attachments::uid(file) == Some(*uid),
                Self::Name(name) => attachments::name(file) == name,
                Self::MimeType(mime_type) => attachments::media_type(file) == mime_type,
            })
            .map(|((index, _), _)| index)
            .collect();
        if found.is_empty() {
            return Err(Error::Invalid(format!(
                "no attachment matches the selector '{self}'"
            )));
        }
        Ok(found)
    }
}

impl std::fmt::Display for AttachmentSelector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Id(id) => write!(f, "{id}"),
            Self::Uid(uid) => write!(f, "={uid}"),
            Self::Name(name) => write!(f, "name:{name}"),
            Self::MimeType(mime_type) => write!(f, "mime-type:{mime_type}"),
        }
    }
}

fn invalid_attachment(text: &str) -> Error {
    Error::Invalid(format!("invalid attachment selector '{text}'"))
}

/// Removes a prefix, whatever its case.
fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let (start, rest) = text.split_at_checked(keyword.len())?;
    start.eq_ignore_ascii_case(keyword).then_some(rest)
}

/// A number that counts from 1.
fn parse_position(text: &str) -> Option<u64> {
    parse_number(text).filter(|&n| n > 0)
}

/// Digits only: `u64::from_str` alone would also accept a leading `+`.
fn parse_number(text: &str) -> Option<u64> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TrackSelector::{KindPosition, Number, Position, Uid};

    #[test]
    fn edit_selectors_are_parsed() {
        for text in ["info", "segment_info", "SegmentInfo"] {
            assert_eq!(EditSelector::parse(text).unwrap(), EditSelector::Info);
        }
        for (text, expected) in [
            ("track:2", Position(2)),
            ("Track:V1", KindPosition(TrackKind::Video, 1)),
            ("track:a3", KindPosition(TrackKind::Audio, 3)),
            ("track:s10", KindPosition(TrackKind::Subtitle, 10)),
            ("track:b1", KindPosition(TrackKind::Button, 1)),
            ("track:=18446744073709551615", Uid(u64::MAX)),
            ("track:@7", Number(7)),
        ] {
            let parsed = EditSelector::parse(text).unwrap();
            assert_eq!(parsed, EditSelector::Track(expected));
            assert_eq!(expected.to_string(), text.to_ascii_lowercase());
        }
        for text in [
            "", "tracks", "track", "track:", "track:0", "track:a", "track:a0", "track:x1",
            "track:=", "track:@", "track:+1", "track:-1", "track:1a", "track:é", "info:",
        ] {
            assert!(EditSelector::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn tracks_are_resolved_to_their_place() {
        let entry = |number, uid, track_type| {
            Element::master(
                ids::TRACK_ENTRY,
                vec![
                    Element::uint(ids::TRACK_NUMBER, number),
                    Element::uint(ids::TRACK_UID, uid),
                    Element::uint(ids::TRACK_TYPE, track_type),
                ],
            )
        };
        let tracks = Element::master(
            ids::TRACKS,
            vec![
                Element::binary(ids::VOID, [0]),
                entry(1, 100, 1),
                entry(5, 200, 2),
                entry(3, 300, 17),
                entry(2, 400, 2),
            ],
        );
        for (selector, index) in [
            (Position(1), 1),
            (Position(4), 4),
            (KindPosition(TrackKind::Audio, 2), 4),
            (KindPosition(TrackKind::Subtitle, 1), 3),
            (Uid(200), 2),
            (Number(2), 4),
        ] {
            assert_eq!(selector.resolve(&tracks).unwrap(), index, "{selector}");
        }
        for selector in [
            Position(5),
            KindPosition(TrackKind::Video, 2),
            KindPosition(TrackKind::Button, 1),
            Uid(1),
            Number(4),
        ] {
            let message = selector.resolve(&tracks).unwrap_err().to_string();
            assert!(message.contains(&format!("'{selector}'")), "{message}");
        }
    }

    #[test]
    fn tag_selectors_are_parsed_with_their_file() {
        let audio = TagSelector::Track(KindPosition(TrackKind::Audio, 1));
        for (text, selector, file) in [
            ("all:tags.xml", TagSelector::All, Some("tags.xml")),
            ("ALL:", TagSelector::All, None),
            (
                "global:C:\\Tags.xml",
                TagSelector::Global,
                Some("C:\\Tags.xml"),
            ),
            ("track:A1:New.xml", audio, Some("New.xml")),
            ("track:=5:", TagSelector::Track(Uid(5)), None),
            ("track:@5:a:b", TagSelector::Track(Number(5)), Some("a:b")),
        ] {
            let expected = (selector, file.map(PathBuf::from));
            assert_eq!(TagSelector::parse(text).unwrap(), expected, "{text}");
        }
        for text in [
            "",
            "all",
            "tags.xml",
            "track:1",
            "track:x:a.xml",
            "info:a.xml",
        ] {
            assert!(TagSelector::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn attachment_selectors_are_parsed() {
        let name = |name: &str| AttachmentSelector::Name(name.to_owned());
        let mime_type = |mime_type: &str| AttachmentSelector::MimeType(mime_type.to_owned());
        for (text, expected) in [
            ("3", AttachmentSelector::Id(3)),
            ("=77", AttachmentSelector::Uid(77)),
            ("Name:Font.TTF", name("Font.TTF")),
            ("name:a\\cb", name("a:b")),
            ("MIME-type:font/ttf", mime_type("font/ttf")),
        ] {
            assert_eq!(AttachmentSelector::parse(text).unwrap(), expected, "{text}");
        }
        for text in ["", "0", "=", "x", "names:a", "é"] {
            assert!(AttachmentSelector::parse(text).is_err(), "{text}");
        }
        for (text, expected, file) in [
            ("3:new.ttf", AttachmentSelector::Id(3), "new.ttf"),
            ("=77:a:b", AttachmentSelector::Uid(77), "a:b"),
            ("name:a\\cb:C:\\cover.jpg", name("a:b"), "C:\\cover.jpg"),
            ("mime-type:font/ttf:new", mime_type("font/ttf"), "new"),
        ] {
            let expected = (expected, PathBuf::from(file));
            let parsed = AttachmentSelector::parse_with_file(text).unwrap();
            assert_eq!(parsed, expected, "{text}");
        }
        for text in ["3", "3:", "name:a", "name:a:", ":a", "x:a"] {
            assert!(AttachmentSelector::parse_with_file(text).is_err(), "{text}");
        }
    }

    #[test]
    fn attachments_are_resolved_to_their_places() {
        let file = |uid, name, mime_type| {
            Element::master(
                ids::ATTACHED_FILE,
                vec![
                    Element::uint(ids::FILE_UID, uid),
                    Element::text(ids::FILE_NAME, name),
                    Element::text(ids::FILE_MEDIA_TYPE, mime_type),
                ],
            )
        };
        let attachments = Element::master(
            ids::ATTACHMENTS,
            vec![
                file(10, "a.ttf", "font/ttf"),
                Element::binary(ids::VOID, [0]),
                file(20, "b.jpg", "image/jpeg"),
                file(30, "a.ttf", "font/ttf"),
            ],
        );
        let resolve = |text| {
            let selector = AttachmentSelector::parse(text).unwrap();
            selector.resolve(&attachments)
        };
        assert_eq!(resolve("2").unwrap(), [2]);
        assert_eq!(resolve("=30").unwrap(), [3]);
        assert_eq!(resolve("name:a.ttf").unwrap(), [0, 3]);
        assert_eq!(resolve("mime-type:image/jpeg").unwrap(), [2]);
        for text in ["4", "=1", "name:A.TTF", "mime-type:font/otf"] {
            let message = resolve(text).unwrap_err().to_string();
            assert!(message.contains(&format!("'{text}'")), "{message}");
        }
    }
}
