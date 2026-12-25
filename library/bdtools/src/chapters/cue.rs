//! Cue sheets: one chapter per audio track, with tags for the album and the tracks.

use super::{Loaded, display};
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::rng::UidSource;
use crate::tags::simple_tag;

/// Performer and title.
pub const DEFAULT_NAME_FORMAT: &str = "%p - %t";

/// The commands a cue sheet may start with.
const FIRST_COMMANDS: [&str; 8] = [
    "CATALOG",
    "CDTEXTFILE",
    "FILE",
    "PERFORMER",
    "REM",
    "SONGWRITER",
    "TITLE",
    "TRACK",
];

/// The time unit of a cue sheet is a CD frame, 1/75 s.
const FRAMES_PER_SECOND: u64 = 75;

/// ChapterPhysicalEquiv of a CD track and of an index.
const PHYSICAL_TRACK: u64 = 20;
const PHYSICAL_INDEX: u64 = 10;

/// What a cue sheet says about the album or a track.
#[derive(Debug, Default)]
struct Description {
    title: Option<String>,
    performer: Option<String>,
    date: Option<String>,
    genre: Option<String>,
    comments: Vec<String>,
}

#[derive(Debug, Default)]
struct Track {
    number: u32,
    is_audio: bool,
    description: Description,
    flags: Option<String>,
    isrc: Option<String>,
    /// Index numbers with their times in nanoseconds.
    indices: Vec<(u32, u64)>,
}

#[derive(Debug, Default)]
struct CueSheet {
    description: Description,
    disc_id: Option<String>,
    catalog: Option<String>,
    files: u32,
    tracks: Vec<Track>,
}

/// Whether a file that starts with this line is a cue sheet.
pub(super) fn is_first_line(line: &str) -> bool {
    let (command, _) = split_word(line);
    FIRST_COMMANDS
        .iter()
        .any(|known| command.eq_ignore_ascii_case(known))
}

/// Reads a cue sheet. The chapters and the tags that point to them get their UIDs here; the
/// languages are missing.
pub(super) fn read(text: &str, name_format: &str, uids: &mut UidSource) -> Result<Loaded, Error> {
    let sheet = parse(text)?;
    let mut atoms = Vec::new();
    let mut tags = Vec::new();
    tags.extend(album_tag(&sheet));
    for track in sheet.tracks.iter().filter(|track| track.is_audio) {
        let uid = uids.next_u64();
        atoms.push(track_atom(
            track,
            uid,
            &sheet.description,
            name_format,
            uids,
        )?);
        tags.push(track_tag(track, uid, &sheet.description));
    }
    let edition = Element::master(ids::EDITION_ENTRY, atoms);
    Ok(Loaded {
        chapters: Element::master(ids::CHAPTERS, vec![edition]),
        tags,
    })
}

fn parse(text: &str) -> Result<CueSheet, Error> {
    let mut sheet = CueSheet::default();
    for (index, line) in text.lines().enumerate() {
        parse_line(line.trim(), &mut sheet).map_err(|err| match err {
            Error::Invalid(msg) => Error::Invalid(format!("line {}: {msg}", index + 1)),
            other => other,
        })?;
    }
    Ok(sheet)
}

fn parse_line(line: &str, sheet: &mut CueSheet) -> Result<(), Error> {
    let (command, arguments) = split_word(line);
    let command = command.to_ascii_uppercase();
    match command.as_str() {
        "FILE" => {
            sheet.files += 1;
            return Ok(());
        }
        "TRACK" => {
            // The times of each file start at 0, and nothing tells how long the files are.
            if sheet.files > 1 {
                return Err(Error::Unsupported(
                    "cue sheets with tracks in more than one file".to_owned(),
                ));
            }
            sheet.tracks.push(parse_track(arguments)?);
            return Ok(());
        }
        "CATALOG" => {
            sheet.catalog = Some(unquote(arguments));
            return Ok(());
        }
        _ => {}
    }
    let track = sheet.tracks.last_mut();
    match (command.as_str(), track) {
        ("REM", None) => parse_remark(arguments, &mut sheet.description, &mut sheet.disc_id),
        ("REM", Some(track)) => {
            parse_remark(arguments, &mut track.description, &mut sheet.disc_id);
        }
        ("TITLE", None) => sheet.description.title = Some(unquote(arguments)),
        ("TITLE", Some(track)) => track.description.title = Some(unquote(arguments)),
        ("PERFORMER", None) => sheet.description.performer = Some(unquote(arguments)),
        ("PERFORMER", Some(track)) => track.description.performer = Some(unquote(arguments)),
        ("FLAGS", Some(track)) => track.flags = Some(unquote(arguments)),
        ("ISRC", Some(track)) => track.isrc = Some(unquote(arguments)),
        ("INDEX", Some(track)) => track.indices.push(parse_index(arguments)?),
        // PREGAP, POSTGAP, SONGWRITER and CDTEXTFILE do not matter for chapters.
        _ => {}
    }
    Ok(())
}

/// The album and a track share the remarks, except that a disc ID always belongs to the album.
fn parse_remark(remark: &str, description: &mut Description, disc_id: &mut Option<String>) {
    let (name, value) = split_word(remark);
    match name.to_ascii_uppercase().as_str() {
        "" => {}
        "DATE" => description.date = Some(unquote(value)),
        "GENRE" => description.genre = Some(unquote(value)),
        "DISCID" => *disc_id = Some(unquote(value)),
        "COMMENT" => description.comments.push(unquote(value)),
        _ => description.comments.push(remark.to_owned()),
    }
}

/// Parses `nn AUDIO`.
fn parse_track(arguments: &str) -> Result<Track, Error> {
    let (number, kind) = split_word(arguments);
    let number = number
        .parse()
        .map_err(|_| Error::Invalid(format!("invalid track number '{number}'")))?;
    Ok(Track {
        number,
        is_audio: kind.eq_ignore_ascii_case("AUDIO"),
        ..Track::default()
    })
}

/// Parses `nn MM:SS:FF`.
fn parse_index(arguments: &str) -> Result<(u32, u64), Error> {
    let (number, time) = split_word(arguments);
    let index = number.parse().ok().zip(parse_time(time));
    index.ok_or_else(|| Error::Invalid(format!("invalid index '{arguments}'")))
}

fn parse_time(time: &str) -> Option<u64> {
    let mut fields = time.split(':').map(|field| field.parse::<u32>().ok());
    let minutes = u64::from(fields.next()??);
    let seconds = u64::from(fields.next()??);
    let frames = u64::from(fields.next()??);
    if fields.next().is_some() || seconds >= 60 || frames >= FRAMES_PER_SECOND {
        return None;
    }
    let frames = (minutes * 60 + seconds) * FRAMES_PER_SECOND + frames;
    Some(frames * 1_000_000_000 / FRAMES_PER_SECOND)
}

/// Splits off the first word and the whitespace behind it.
fn split_word(text: &str) -> (&str, &str) {
    match text.split_once(char::is_whitespace) {
        Some((word, rest)) => (word, rest.trim()),
        None => (text, ""),
    }
}

fn unquote(text: &str) -> String {
    let inner = text
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'));
    inner.unwrap_or(text).to_owned()
}

/// The chapter of a track with one hidden chapter per index.
fn track_atom(
    track: &Track,
    uid: u64,
    album: &Description,
    name_format: &str,
    uids: &mut UidSource,
) -> Result<Element, Error> {
    let index_time = |wanted| {
        let mut indices = track.indices.iter();
        indices.find_map(|&(number, time)| (number == wanted).then_some(time))
    };
    let Some(start) = index_time(1).or_else(|| index_time(0)) else {
        return Err(Error::Invalid(format!(
            "track {} of the cue sheet has no index",
            track.number
        )));
    };
    let mut children = vec![
        Element::uint(ids::CHAPTER_UID, uid),
        Element::uint(ids::CHAPTER_TIME_START, start),
        Element::uint(ids::CHAPTER_PHYSICAL_EQUIV, PHYSICAL_TRACK),
        display(&chapter_name(track, album, name_format)),
    ];
    for &(number, time) in &track.indices {
        children.push(Element::master(
            ids::CHAPTER_ATOM,
            vec![
                Element::uint(ids::CHAPTER_UID, uids.next_u64()),
                Element::uint(ids::CHAPTER_TIME_START, time),
                Element::uint(ids::CHAPTER_FLAG_HIDDEN, 1),
                Element::uint(ids::CHAPTER_PHYSICAL_EQUIV, PHYSICAL_INDEX),
                display(&format!("INDEX {number:02}")),
            ],
        ));
    }
    Ok(Element::master(ids::CHAPTER_ATOM, children))
}

/// Replaces `%p`, `%t`, `%n` and `%N`. A track without its own title or performer uses that of the
/// album.
fn chapter_name(track: &Track, album: &Description, format: &str) -> String {
    let own_or = |own: &Option<String>, album: &Option<String>| {
        own.clone().or_else(|| album.clone()).unwrap_or_default()
    };
    let mut name = String::new();
    let mut rest = format;
    while let Some(position) = rest.find('%') {
        name.push_str(&rest[..position]);
        let code = &rest[position..];
        let value = match code.as_bytes().get(1) {
            Some(b'p') => own_or(&track.description.performer, &album.performer),
            Some(b't') => own_or(&track.description.title, &album.title),
            Some(b'n') => track.number.to_string(),
            Some(b'N') => format!("{:02}", track.number),
            _ => {
                name.push('%');
                rest = &code[1..];
                continue;
            }
        };
        name.push_str(&value);
        rest = &code[2..];
    }
    name + rest
}

/// The tag for the whole album; `None` when the cue sheet says nothing about it.
fn album_tag(sheet: &CueSheet) -> Option<Element> {
    let album = &sheet.description;
    let mut values = vec![
        ("ARTIST", album.performer.clone()),
        ("TITLE", album.title.clone()),
        ("DATE_RELEASED", album.date.clone()),
        ("DISCID", sheet.disc_id.clone()),
        ("CATALOG_NUMBER", sheet.catalog.clone()),
    ];
    for comment in &album.comments {
        values.push(("COMMENT", Some(comment.clone())));
    }
    let targets = vec![
        Element::uint(ids::TARGET_TYPE_VALUE, 50),
        Element::text(ids::TARGET_TYPE, "ALBUM"),
    ];
    let tag = tag(targets, values);
    tag.find(ids::SIMPLE_TAG).is_some().then_some(tag)
}

fn track_tag(track: &Track, chapter_uid: u64, album: &Description) -> Element {
    let own = &track.description;
    let or_album =
        |own: &Option<String>, album: &Option<String>| own.clone().or_else(|| album.clone());
    let mut values = vec![
        ("TITLE", own.title.clone()),
        ("PART_NUMBER", Some(track.number.to_string())),
        ("ARTIST", or_album(&own.performer, &album.performer)),
        ("DATE_RELEASED", or_album(&own.date, &album.date)),
        ("GENRE", or_album(&own.genre, &album.genre)),
        ("ISRC", track.isrc.clone()),
        ("CDAUDIO_TRACK_FLAGS", track.flags.clone()),
    ];
    for comment in &own.comments {
        values.push(("COMMENT", Some(comment.clone())));
    }
    let targets = vec![
        Element::uint(ids::TARGET_TYPE_VALUE, 30),
        Element::text(ids::TARGET_TYPE, "track"),
        Element::uint(ids::TAG_CHAPTER_UID, chapter_uid),
    ];
    tag(targets, values)
}

fn tag(targets: Vec<Element>, values: Vec<(&str, Option<String>)>) -> Element {
    let mut children = vec![Element::master(ids::TARGETS, targets)];
    for (name, value) in values {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            children.push(simple_tag(name, value));
        }
    }
    Element::master(ids::TAG, children)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::{chapters, tags};

    const SHEET: &str = r#"
REM GENRE Rock
REM DATE 1999
REM DISCID 860B640B
REM COMMENT "ripped"
CATALOG 1234567890123
PERFORMER "Album Artist"
TITLE "Album Title"
FILE "x.wav" WAVE
  TRACK 01 AUDIO
    TITLE "First"
    PERFORMER "Track Artist"
    FLAGS DCP PRE
    ISRC ABCDE1234567
    REM DATE 2000
    REM REPLAYGAIN_TRACK_GAIN -3.2 dB
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE "Second"
    INDEX 00 00:02:10
    INDEX 01 00:03:37
    INDEX 02 61:04:00
  TRACK 03 AUDIO
    INDEX 00 62:00:00
  TRACK 04 MODE1/2352
    INDEX 01 63:00:00
"#;

    fn loaded(text: &str, format: &str) -> Result<Loaded, Error> {
        read(text, format, &mut UidSource::Seeded(1))
    }

    fn atoms(loaded: &Loaded) -> Vec<&Element> {
        chapters::editions(&loaded.chapters)
            .flat_map(chapters::atoms)
            .collect()
    }

    fn name(atom: &Element) -> &str {
        chapters::displays(atom)
            .find_map(chapters::display_name)
            .unwrap()
    }

    fn values(tag: &Element) -> Vec<(&str, &str)> {
        tags::simple_tags(tag)
            .map(|simple| (tags::name(simple), tags::string(simple).unwrap()))
            .collect()
    }

    #[test]
    fn tracks_become_chapters_with_hidden_indices() {
        let loaded = loaded(SHEET, DEFAULT_NAME_FORMAT).unwrap();
        let atoms = atoms(&loaded);
        let list: Vec<_> = atoms
            .iter()
            .map(|atom| (chapters::time_start(atom).unwrap(), name(atom)))
            .collect();
        assert_eq!(
            list,
            [
                (0, "Track Artist - First"),
                (3_493_333_333, "Album Artist - Second"),
                (3_720_000_000_000, "Album Artist - Album Title"),
            ]
        );
        let indices: Vec<_> = chapters::atoms(atoms[1])
            .map(|atom| {
                assert!(chapters::is_hidden(atom));
                (chapters::time_start(atom).unwrap(), name(atom))
            })
            .collect();
        assert_eq!(
            indices,
            [
                (2_133_333_333, "INDEX 00"),
                (3_493_333_333, "INDEX 01"),
                (3_664_000_000_000, "INDEX 02"),
            ]
        );
    }

    #[test]
    fn album_and_tracks_are_tagged() {
        let loaded = loaded(SHEET, DEFAULT_NAME_FORMAT).unwrap();
        let [album, first, second, third] = &loaded.tags[..] else {
            panic!("expected 4 tags, got {}", loaded.tags.len());
        };
        assert_eq!(tags::target_type_value(album), 50);
        assert_eq!(
            values(album),
            [
                ("ARTIST", "Album Artist"),
                ("TITLE", "Album Title"),
                ("DATE_RELEASED", "1999"),
                ("DISCID", "860B640B"),
                ("CATALOG_NUMBER", "1234567890123"),
                ("COMMENT", "ripped"),
            ]
        );
        assert_eq!(tags::target_type_value(first), 30);
        assert_eq!(
            tags::chapter_uids(first).next(),
            chapters::uid(atoms(&loaded)[0])
        );
        assert_eq!(
            values(first),
            [
                ("TITLE", "First"),
                ("PART_NUMBER", "1"),
                ("ARTIST", "Track Artist"),
                ("DATE_RELEASED", "2000"),
                ("GENRE", "Rock"),
                ("ISRC", "ABCDE1234567"),
                ("CDAUDIO_TRACK_FLAGS", "DCP PRE"),
                ("COMMENT", "REPLAYGAIN_TRACK_GAIN -3.2 dB"),
            ]
        );
        assert_eq!(tags::string_of(second, "ARTIST"), Some("Album Artist"));
        assert_eq!(tags::string_of(third, "TITLE"), None);
    }

    #[test]
    fn the_name_format_is_configurable() {
        let loaded = loaded(SHEET, "%n/%N %x 100%: %t%").unwrap();
        assert_eq!(name(atoms(&loaded)[0]), "1/01 %x 100%: First%");
    }

    #[test]
    fn an_album_without_information_has_no_tag() {
        let text = "FILE \"x.wav\" WAVE\nTRACK 7 AUDIO\nINDEX 01 00:00:01";
        let loaded = loaded(text, DEFAULT_NAME_FORMAT).unwrap();
        assert_eq!(loaded.tags.len(), 1);
        assert_eq!(values(&loaded.tags[0]), [("PART_NUMBER", "7")]);
    }

    #[test]
    fn invalid_sheets_are_rejected() {
        for text in [
            "TRACK x AUDIO",
            "TRACK 01 AUDIO",
            "TRACK 01 AUDIO\nINDEX 01 00:60:00",
            "TRACK 01 AUDIO\nINDEX 01 00:00:75",
            "TRACK 01 AUDIO\nINDEX 01 00:00",
            "TRACK 01 AUDIO\nINDEX 01 00:00:00:00",
            "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nFILE b WAVE\nTRACK 02 AUDIO",
        ] {
            assert!(loaded(text, DEFAULT_NAME_FORMAT).is_err(), "{text}");
        }
    }
}
