//! The XML format for tags.

use std::path::Path;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::xml::{self, Document};

pub const DOCUMENT: Document = Document {
    root: ids::TAGS,
    names: &[
        ("TrackUID", ids::TAG_TRACK_UID),
        ("EditionUID", ids::TAG_EDITION_UID),
        ("ChapterUID", ids::TAG_CHAPTER_UID),
        ("AttachmentUID", ids::TAG_ATTACHMENT_UID),
        ("Simple", ids::SIMPLE_TAG),
        ("Name", ids::TAG_NAME),
        ("String", ids::TAG_STRING),
        ("Binary", ids::TAG_BINARY),
        ("TagLanguageIETF", ids::TAG_LANGUAGE_BCP47),
        ("DefaultLanguage", ids::TAG_DEFAULT),
    ],
    times: &[],
    allowed: None,
};

/// Reads the text of the document at `path` as it is, without completing the tags.
pub(super) fn read(text: &str, path: &Path) -> Result<Element, Error> {
    xml::read_relative_to(path, text, &DOCUMENT)
}

/// Writes a Tags element.
pub fn write(tags: &Element, bom: bool) -> String {
    xml::write(tags, &DOCUMENT, bom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_round_trip() {
        let uid = Element::uint;
        let targets = Element::master(
            ids::TARGETS,
            vec![
                uid(ids::TARGET_TYPE_VALUE, 30),
                Element::text(ids::TARGET_TYPE, "track"),
                uid(ids::TAG_TRACK_UID, u64::MAX),
                uid(ids::TAG_EDITION_UID, 2),
                uid(ids::TAG_CHAPTER_UID, 3),
                uid(ids::TAG_CHAPTER_UID, 4),
                uid(ids::TAG_ATTACHMENT_UID, 5),
            ],
        );
        let nested = Element::master(
            ids::SIMPLE_TAG,
            vec![
                Element::text(ids::TAG_NAME, "COVER"),
                Element::binary(ids::TAG_BINARY, [0, 255]),
            ],
        );
        let simple = Element::master(
            ids::SIMPLE_TAG,
            vec![
                Element::text(ids::TAG_NAME, "TITLE"),
                Element::text(ids::TAG_STRING, "a\n<b> あ"),
                Element::text(ids::TAG_LANGUAGE, "jpn"),
                Element::text(ids::TAG_LANGUAGE_BCP47, "ja"),
                uid(ids::TAG_DEFAULT, 1),
                nested,
            ],
        );
        let tag = Element::master(ids::TAG, vec![targets, simple]);
        let tags = Element::master(ids::TAGS, vec![tag]);
        let text = write(&tags, false);
        assert!(text.contains("<TrackUID>18446744073709551615</TrackUID>"));
        assert!(text.contains("<TagLanguageIETF>ja</TagLanguageIETF>"));
        assert_eq!(read(&text, Path::new("tags.xml")).unwrap(), tags);
    }

    #[test]
    fn binary_values_are_loaded_relative_to_the_document() {
        let directory = std::env::temp_dir().join(format!("bdtools-tags-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("cover.bin"), [1, 2, 3]).unwrap();
        let text =
            "<Tags><Tag><Simple><Name>A</Name><Binary>@cover.bin</Binary></Simple></Tag></Tags>";
        let tags = read(text, &directory.join("tags.xml"));
        let missing = read(&text.replace("cover", "other"), &directory.join("tags.xml"));
        std::fs::remove_dir_all(&directory).unwrap();
        let tags = tags.unwrap();
        let simple = &tags.children()[0].children()[0];
        assert_eq!(simple.binary_of(ids::TAG_BINARY), Some(&[1, 2, 3][..]));
        assert!(missing.unwrap_err().to_string().contains("other.bin"));
    }
}
