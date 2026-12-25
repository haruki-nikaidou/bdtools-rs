//! Values of the Attachments element.

use crate::ebml::Element;
use crate::matroska::schema::ids;

/// The AttachedFile elements; the place in this order, counted from 1, is the attachment ID.
pub fn files(attachments: &Element) -> impl Iterator<Item = &Element> {
    attachments.find_all(ids::ATTACHED_FILE)
}

/// The FileName, empty when it is missing.
pub fn name(file: &Element) -> &str {
    file.text_of(ids::FILE_NAME).unwrap_or_default()
}

/// The FileMediaType, empty when it is missing.
pub fn media_type(file: &Element) -> &str {
    file.text_of(ids::FILE_MEDIA_TYPE).unwrap_or_default()
}

pub fn description(file: &Element) -> Option<&str> {
    file.text_of(ids::FILE_DESCRIPTION)
}

pub fn uid(file: &Element) -> Option<u64> {
    file.uint_of(ids::FILE_UID)
}

/// The FileData, empty when it is missing.
pub fn data(file: &Element) -> &[u8] {
    file.binary_of(ids::FILE_DATA).unwrap_or_default()
}
