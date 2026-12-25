//! Segment information files: the UIDs and file names that link segments.

use std::path::Path;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::{ElementId, ids};
use crate::text;
use crate::xml::{self, Document};

/// The XML format; it holds only the elements a user may set.
pub const DOCUMENT: Document = Document {
    root: ids::INFO,
    names: &[
        ("SegmentUID", ids::SEGMENT_UUID),
        ("SegmentFilename", ids::SEGMENT_FILENAME),
        ("PreviousSegmentUID", ids::PREV_UUID),
        ("PreviousSegmentFilename", ids::PREV_FILENAME),
        ("NextSegmentUID", ids::NEXT_UUID),
        ("NextSegmentFilename", ids::NEXT_FILENAME),
        ("SegmentFamily", ids::SEGMENT_FAMILY),
        ("ChapterTranslate", ids::CHAPTER_TRANSLATE),
        (
            "ChapterTranslateEditionUID",
            ids::CHAPTER_TRANSLATE_EDITION_UID,
        ),
        ("ChapterTranslateCodec", ids::CHAPTER_TRANSLATE_CODEC),
        ("ChapterTranslateID", ids::CHAPTER_TRANSLATE_ID),
    ],
    times: &[],
    allowed: Some(&[
        ids::SEGMENT_UUID,
        ids::SEGMENT_FILENAME,
        ids::PREV_UUID,
        ids::PREV_FILENAME,
        ids::NEXT_UUID,
        ids::NEXT_FILENAME,
        ids::SEGMENT_FAMILY,
        ids::CHAPTER_TRANSLATE,
        ids::CHAPTER_TRANSLATE_EDITION_UID,
        ids::CHAPTER_TRANSLATE_CODEC,
        ids::CHAPTER_TRANSLATE_ID,
    ]),
};

const UUIDS: [ElementId; 4] = [
    ids::SEGMENT_UUID,
    ids::PREV_UUID,
    ids::NEXT_UUID,
    ids::SEGMENT_FAMILY,
];

/// Reads a segment information file into an Info element with just the elements of the file.
pub fn load(path: &Path) -> Result<Element, Error> {
    let bytes = text::read_file(path)?;
    let info = xml::read_relative_to(path, &text::decode(&bytes, None)?, &DOCUMENT)?;
    check(&info)?;
    Ok(info)
}

fn check(info: &Element) -> Result<(), Error> {
    for id in UUIDS {
        for uuid in info.find_all(id).filter_map(Element::as_binary) {
            if uuid.len() != 16 {
                let len = uuid.len();
                return Err(Error::Invalid(format!("the {id} has {len} bytes, not 16")));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Element, Error> {
        let info = xml::read_relative_to(Path::new("info.xml"), text, &DOCUMENT)?;
        check(&info)?;
        Ok(info)
    }

    #[test]
    fn documents_round_trip() {
        let translate = Element::master(
            ids::CHAPTER_TRANSLATE,
            vec![
                Element::uint(ids::CHAPTER_TRANSLATE_EDITION_UID, 3),
                Element::uint(ids::CHAPTER_TRANSLATE_CODEC, 1),
                Element::binary(ids::CHAPTER_TRANSLATE_ID, [1, 2]),
            ],
        );
        let info = Element::master(
            ids::INFO,
            vec![
                Element::binary(ids::SEGMENT_UUID, [0xAB; 16]),
                Element::text(ids::SEGMENT_FILENAME, "a.mkv"),
                Element::binary(ids::PREV_UUID, [1; 16]),
                Element::text(ids::PREV_FILENAME, "b.mkv"),
                Element::binary(ids::NEXT_UUID, [2; 16]),
                Element::text(ids::NEXT_FILENAME, "c.mkv"),
                Element::binary(ids::SEGMENT_FAMILY, [3; 16]),
                translate,
            ],
        );
        let text = xml::write(&info, &DOCUMENT, false);
        assert!(text.contains("<PreviousSegmentUID format=\"hex\">0101"));
        assert_eq!(read(&text).unwrap(), info);
    }

    #[test]
    fn other_elements_and_short_uuids_are_rejected() {
        for text in [
            "<Info><Title>x</Title></Info>",
            "<Info><TimestampScale>1</TimestampScale></Info>",
            "<Info><SegmentUID format=\"hex\">0011</SegmentUID></Info>",
            "<Info><SegmentFamily></SegmentFamily></Info>",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
    }
}
