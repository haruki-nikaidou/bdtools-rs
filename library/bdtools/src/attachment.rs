//! Attachments from files.

use std::path::{Path, PathBuf};

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::rng::UidSource;
use crate::text;

const UNKNOWN_MIME: &str = "application/octet-stream";

/// A file to attach.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachmentSpec {
    pub path: PathBuf,
    /// The base name of `path` when missing.
    pub name: Option<String>,
    /// Guessed from the file name when missing.
    pub mime: Option<String>,
    pub description: Option<String>,
    /// Random when missing.
    pub uid: Option<u64>,
    /// When the output is split, attach the file only to the first part.
    pub first_file_only: bool,
}

impl AttachmentSpec {
    /// Reads the file into an AttachedFile element. With `legacy_fonts`, a guessed font type is
    /// replaced by the type used before RFC 8081.
    pub fn load(&self, legacy_fonts: bool, uids: &mut UidSource) -> Result<Element, Error> {
        let data = text::read_file(&self.path)?;
        let name = self.name.clone().unwrap_or_else(|| base_name(&self.path));
        let mime = match &self.mime {
            Some(mime) => mime,
            None => guess_mime(&self.path, legacy_fonts),
        };
        let mut children = Vec::new();
        if let Some(description) = &self.description {
            children.push(Element::text(ids::FILE_DESCRIPTION, description));
        }
        children.push(Element::text(ids::FILE_NAME, name));
        children.push(Element::text(ids::FILE_MEDIA_TYPE, mime));
        children.push(Element::binary(ids::FILE_DATA, data));
        let uid = self.uid.unwrap_or_else(|| uids.next_u64());
        children.push(Element::uint(ids::FILE_UID, uid));
        Ok(Element::master(ids::ATTACHED_FILE, children))
    }
}

/// The name a file is attached under.
pub fn base_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// The MIME type that belongs to the extension of a file name.
pub fn guess_mime(path: &Path, legacy_fonts: bool) -> &'static str {
    let mime = match mime_guess::from_path(path).first_raw() {
        // The table still has the types from before RFC 8081.
        Some("application/font-sfnt") => "font/otf",
        Some("application/font-woff") => "font/woff",
        Some(mime) => mime,
        None => UNKNOWN_MIME,
    };
    if legacy_fonts {
        legacy_font_mime(mime)
    } else {
        mime
    }
}

/// Maps the font types of RFC 8081 to the types older players look for; others stay.
pub fn legacy_font_mime(mime: &str) -> &str {
    match mime {
        "font/sfnt" | "font/ttf" | "font/collection" => "application/x-truetype-font",
        "font/otf" => "application/vnd.ms-opentype",
        _ => mime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::attachments;

    #[test]
    fn mime_types_follow_the_extension() {
        let cases = [
            ("a.ttf", "font/ttf", "application/x-truetype-font"),
            ("a.TTC", "font/collection", "application/x-truetype-font"),
            ("a.otf", "font/otf", "application/vnd.ms-opentype"),
            ("a.woff", "font/woff", "font/woff"),
            ("dir.ttf/cover.jpg", "image/jpeg", "image/jpeg"),
            ("a.unknown-extension", UNKNOWN_MIME, UNKNOWN_MIME),
            ("README", UNKNOWN_MIME, UNKNOWN_MIME),
        ];
        for (name, modern, legacy) in cases {
            assert_eq!(guess_mime(Path::new(name), false), modern, "{name}");
            assert_eq!(guess_mime(Path::new(name), true), legacy, "{name}");
        }
    }

    #[test]
    fn given_values_win_over_derived_ones() {
        let mut uids = UidSource::Seeded(1);
        let name = format!("bdtools-attachment-{:x}.ttf", UidSource::Os.next_u64());
        let path = std::env::temp_dir().join(&name);
        std::fs::write(&path, [1, 2]).unwrap();
        let derived = AttachmentSpec {
            path: path.clone(),
            ..AttachmentSpec::default()
        };
        let given = AttachmentSpec {
            name: Some("n".to_owned()),
            mime: Some("font/ttf".to_owned()),
            description: Some("d".to_owned()),
            uid: Some(5),
            ..derived.clone()
        };
        let derived = derived.load(true, &mut uids);
        let given = given.load(true, &mut uids);
        std::fs::remove_file(&path).unwrap();

        let derived = derived.unwrap();
        assert_eq!(attachments::name(&derived), name);
        assert_eq!(
            attachments::media_type(&derived),
            "application/x-truetype-font"
        );
        assert_eq!(attachments::description(&derived), None);
        assert_ne!(attachments::uid(&derived), Some(0));
        assert_eq!(attachments::data(&derived), [1, 2]);

        let given = given.unwrap();
        assert_eq!(attachments::name(&given), "n");
        assert_eq!(attachments::media_type(&given), "font/ttf");
        assert_eq!(attachments::description(&given), Some("d"));
        assert_eq!(attachments::uid(&given), Some(5));
    }
}
