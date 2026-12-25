//! Values of the Tags element. Where the schema has a default, a missing element reads as that.

use crate::ebml::Element;
use crate::matroska::schema::{ElementId, ids};

/// The Tag elements.
pub fn entries(tags: &Element) -> impl Iterator<Item = &Element> {
    tags.find_all(ids::TAG)
}

/// The TargetTypeValue of a Tag.
pub fn target_type_value(tag: &Element) -> u64 {
    tag.find(ids::TARGETS)
        .and_then(|targets| targets.uint_of(ids::TARGET_TYPE_VALUE))
        .unwrap_or(50)
}

/// The TrackUIDs a Tag is limited to; empty when it applies to all tracks.
pub fn track_uids(tag: &Element) -> impl Iterator<Item = u64> {
    target_uids(tag, ids::TAG_TRACK_UID)
}

/// The EditionUIDs a Tag is limited to.
pub fn edition_uids(tag: &Element) -> impl Iterator<Item = u64> {
    target_uids(tag, ids::TAG_EDITION_UID)
}

/// The ChapterUIDs a Tag is limited to.
pub fn chapter_uids(tag: &Element) -> impl Iterator<Item = u64> {
    target_uids(tag, ids::TAG_CHAPTER_UID)
}

/// The FileUIDs a Tag is limited to.
pub fn attachment_uids(tag: &Element) -> impl Iterator<Item = u64> {
    target_uids(tag, ids::TAG_ATTACHMENT_UID)
}

/// The UID 0 stands for everything, like no UID at all.
fn target_uids(tag: &Element, id: ElementId) -> impl Iterator<Item = u64> {
    tag.find_all(ids::TARGETS)
        .flat_map(move |targets| targets.find_all(id))
        .filter_map(Element::as_uint)
        .filter(|&uid| uid != 0)
}

/// The SimpleTag elements directly below a Tag or another SimpleTag.
pub fn simple_tags(parent: &Element) -> impl Iterator<Item = &Element> {
    parent.find_all(ids::SIMPLE_TAG)
}

/// The TagName of a SimpleTag, empty when it is missing.
pub fn name(simple_tag: &Element) -> &str {
    simple_tag.text_of(ids::TAG_NAME).unwrap_or_default()
}

/// The TagString of a SimpleTag.
pub fn string(simple_tag: &Element) -> Option<&str> {
    simple_tag.text_of(ids::TAG_STRING)
}

/// The TagString of the first SimpleTag called `wanted` directly below a Tag or SimpleTag.
pub fn string_of<'a>(parent: &'a Element, wanted: &str) -> Option<&'a str> {
    simple_tags(parent)
        .find(|simple_tag| name(simple_tag) == wanted)
        .and_then(string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_target_is_no_target() {
        let targets = Element::master(
            ids::TARGETS,
            vec![
                Element::uint(ids::TAG_TRACK_UID, 0),
                Element::uint(ids::TAG_TRACK_UID, 7),
                Element::uint(ids::TAG_CHAPTER_UID, 0),
            ],
        );
        let tag = Element::master(ids::TAG, vec![targets]);
        assert_eq!(track_uids(&tag).collect::<Vec<_>>(), [7]);
        assert_eq!(chapter_uids(&tag).count(), 0);
        assert_eq!(target_type_value(&tag), 50);
    }
}
