//! The XML format for chapters.

use std::path::Path;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::xml::{self, Document};

pub const DOCUMENT: Document = Document {
    root: ids::CHAPTERS,
    names: &[
        ("ChapterSegmentUID", ids::CHAPTER_SEGMENT_UUID),
        ("ChapterTrackNumber", ids::CHAPTER_TRACK_UID),
        ("ChapterString", ids::CHAP_STRING),
        ("ChapterLanguage", ids::CHAP_LANGUAGE),
        ("ChapLanguageIETF", ids::CHAP_LANGUAGE_BCP47),
        ("ChapterCountry", ids::CHAP_COUNTRY),
        ("ChapterProcess", ids::CHAP_PROCESS),
        ("ChapterProcessCodecID", ids::CHAP_PROCESS_CODEC_ID),
        ("ChapterProcessPrivate", ids::CHAP_PROCESS_PRIVATE),
        ("ChapterProcessCommand", ids::CHAP_PROCESS_COMMAND),
        ("ChapterProcessTime", ids::CHAP_PROCESS_TIME),
        ("ChapterProcessData", ids::CHAP_PROCESS_DATA),
        ("EditionLanguageIETF", ids::EDITION_LANGUAGE_BCP47),
    ],
    times: &[ids::CHAPTER_TIME_START, ids::CHAPTER_TIME_END],
    allowed: None,
};

/// Whether a file that starts with this line is an XML document.
pub(super) fn is_first_line(line: &str) -> bool {
    line.get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case("<?xml"))
}

/// Reads the text of the document at `path` as it is, without completing the chapters.
pub(super) fn read(text: &str, path: &Path) -> Result<Element, Error> {
    xml::read_relative_to(path, text, &DOCUMENT)
}

/// Writes a Chapters element.
pub fn write(chapters: &Element, bom: bool) -> String {
    xml::write(chapters, &DOCUMENT, bom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_round_trip() {
        let uint = Element::uint;
        let command = Element::master(
            ids::CHAP_PROCESS_COMMAND,
            vec![
                uint(ids::CHAP_PROCESS_TIME, 1),
                Element::binary(ids::CHAP_PROCESS_DATA, [1, 2, 3]),
            ],
        );
        let process = Element::master(
            ids::CHAP_PROCESS,
            vec![
                uint(ids::CHAP_PROCESS_CODEC_ID, 1),
                Element::binary(ids::CHAP_PROCESS_PRIVATE, []),
                command,
            ],
        );
        let display = Element::master(
            ids::CHAPTER_DISPLAY,
            vec![
                Element::text(ids::CHAP_STRING, "序章 & <1>"),
                Element::text(ids::CHAP_LANGUAGE, "jpn"),
                Element::text(ids::CHAP_LANGUAGE_BCP47, "ja"),
                Element::text(ids::CHAP_COUNTRY, "jp"),
            ],
        );
        let nested = Element::master(
            ids::CHAPTER_ATOM,
            vec![uint(ids::CHAPTER_TIME_START, 1_000_000_001)],
        );
        let track = Element::master(
            ids::CHAPTER_TRACK,
            vec![
                uint(ids::CHAPTER_TRACK_UID, 1),
                uint(ids::CHAPTER_TRACK_UID, 2),
            ],
        );
        let atom = Element::master(
            ids::CHAPTER_ATOM,
            vec![
                uint(ids::CHAPTER_UID, u64::MAX),
                Element::text(ids::CHAPTER_STRING_UID, "cue"),
                uint(ids::CHAPTER_TIME_START, 0),
                uint(ids::CHAPTER_TIME_END, 360_000_000_000_001),
                uint(ids::CHAPTER_FLAG_HIDDEN, 0),
                uint(ids::CHAPTER_FLAG_ENABLED, 1),
                Element::binary(ids::CHAPTER_SEGMENT_UUID, [7; 16]),
                uint(ids::CHAPTER_SEGMENT_EDITION_UID, 5),
                uint(ids::CHAPTER_PHYSICAL_EQUIV, 60),
                track,
                display,
                process,
                nested,
            ],
        );
        let edition_display = Element::master(
            ids::EDITION_DISPLAY,
            vec![
                Element::text(ids::EDITION_STRING, "Director's cut"),
                Element::text(ids::EDITION_LANGUAGE_BCP47, "en"),
            ],
        );
        let edition = Element::master(
            ids::EDITION_ENTRY,
            vec![
                uint(ids::EDITION_UID, 1),
                uint(ids::EDITION_FLAG_DEFAULT, 1),
                uint(ids::EDITION_FLAG_ORDERED, 1),
                edition_display,
                atom,
            ],
        );
        let chapters = Element::master(ids::CHAPTERS, vec![edition]);
        let text = write(&chapters, false);
        for line in [
            "<ChapterTimeEnd>100:00:00.000000001</ChapterTimeEnd>",
            "<ChapterTrackNumber>2</ChapterTrackNumber>",
            "<ChapLanguageIETF>ja</ChapLanguageIETF>",
            "<ChapterProcessData format=\"hex\">010203</ChapterProcessData>",
        ] {
            assert!(text.contains(line), "{line}");
        }
        assert_eq!(read(&text, Path::new("chapters.xml")).unwrap(), chapters);
    }
}
