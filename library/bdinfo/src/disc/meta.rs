//! The XML documents below `BDMV/META` that describe a disc for display.

use roxmltree::{Document, Node};

use super::layout::{Dir, read_file};
use crate::error::BdError;
use crate::vfs::DiscFs;

/// The namespace of the elements in `bdmt_*.xml`.
const DISCINFO: &str = "urn:BDA:bdmv;discinfo";

/// Reads the title from the first `bdmt_eng.xml` anywhere below `META`.
pub(super) fn read_disc_title(fs: &dyn DiscFs, meta: &Dir) -> Result<Option<String>, BdError> {
    let files = meta.find_files(fs, "bdmt_eng.xml")?;
    let Some(path) = files.first() else {
        return Ok(None);
    };
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    Ok(disc_title(&read_file(fs, &path)?))
}

/// The title of the disc in a `bdmt_*.xml`. `None` when there is none or when it
/// is only `Blu-ray`, which authoring tools put there; an empty title counts.
pub(super) fn disc_title(xml: &[u8]) -> Option<String> {
    with_document(xml, |document| {
        let name = ["discinfo", "title", "name"].into_iter().try_fold(
            document.root_element(),
            |parent, name| {
                parent
                    .children()
                    .find(|child| child.has_tag_name((DISCINFO, name)))
            },
        )?;
        Some(text_of(name)).filter(|title| !title.eq_ignore_ascii_case("blu-ray"))
    })
    .flatten()
}

/// A picture named by a `bdmt_*.xml`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Thumbnail {
    pub(super) file_name: String,
    /// Width and height in pixels, 0 when not stated.
    pub(super) size: (u32, u32),
}

/// The pictures of the disc in a `bdmt_*.xml`.
pub(super) fn thumbnails(xml: &[u8]) -> Vec<Thumbnail> {
    with_document(xml, |document| {
        document
            .descendants()
            .filter(|node| node.has_tag_name((DISCINFO, "thumbnail")))
            .filter_map(|node| {
                Some(Thumbnail {
                    file_name: node.attribute("href")?.to_owned(),
                    size: node
                        .attribute("size")
                        .and_then(parse_size)
                        .unwrap_or((0, 0)),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Parses `640x360`.
fn parse_size(size: &str) -> Option<(u32, u32)> {
    let (width, height) = size.split_once(['x', 'X'])?;
    Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
}

/// The chapter names in a `tnmt_*.xml`, in the order of the document. The
/// `chapters` element is the root of the document or inside it.
pub(super) fn chapter_names(xml: &[u8]) -> Vec<String> {
    with_document(xml, |document| {
        document
            .descendants()
            .find(|node| node.tag_name().name() == "chapters")
            .into_iter()
            .flat_map(|chapters| chapters.children())
            .filter(|child| child.tag_name().name() == "name")
            .map(text_of)
            .collect()
    })
    .unwrap_or_default()
}

/// Parses a document and hands it to `read`. `None` when it is malformed.
fn with_document<T>(xml: &[u8], read: impl FnOnce(&Document<'_>) -> T) -> Option<T> {
    let text = String::from_utf8_lossy(xml);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    Document::parse(text).ok().map(|document| read(&document))
}

/// All text inside an element.
fn text_of(node: Node<'_, '_>) -> String {
    node.descendants()
        .filter(Node::is_text)
        .filter_map(|text| text.text())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::testing::title_xml;
    use super::*;

    #[test]
    fn the_title_is_read_with_or_without_a_byte_order_mark() {
        let xml = title_xml("BROTHER");
        assert_eq!(disc_title(&xml).as_deref(), Some("BROTHER"));
        let with_mark = ["\u{FEFF}".as_bytes(), &xml].concat();
        assert_eq!(disc_title(&with_mark).as_deref(), Some("BROTHER"));
    }

    #[test]
    fn an_empty_title_counts_but_a_placeholder_does_not() {
        assert_eq!(disc_title(&title_xml("")).as_deref(), Some(""));
        assert_eq!(disc_title(&title_xml("Blu-ray")), None);
        assert_eq!(disc_title(&title_xml("BLU-RAY")), None);
    }

    #[test]
    fn the_title_is_found_by_namespace_not_by_prefix() {
        let other_prefix = b"<disclib xmlns:x=\"urn:BDA:bdmv;discinfo\"><x:discinfo><x:title>\
            <x:name>A &amp; <b>B</b></x:name></x:title></x:discinfo></disclib>";
        assert_eq!(disc_title(other_prefix).as_deref(), Some("A & B"));
        let other_namespace = b"<disclib xmlns:di=\"urn:other\"><di:discinfo><di:title>\
            <di:name>A</di:name></di:title></di:discinfo></disclib>";
        assert_eq!(disc_title(other_namespace), None);
    }

    #[test]
    fn a_document_without_a_title_has_none() {
        for xml in [
            "<not xml",
            "<disclib></disclib>",
            "<disclib xmlns:di=\"urn:BDA:bdmv;discinfo\"><di:discinfo></di:discinfo></disclib>",
            "<disclib xmlns:di=\"urn:BDA:bdmv;discinfo\">\
             <di:discinfo><di:title></di:title></di:discinfo></disclib>",
        ] {
            assert_eq!(disc_title(xml.as_bytes()), None, "{xml}");
        }
        // Broken after the title.
        let broken = [title_xml("A"), b"<".to_vec()].concat();
        assert_eq!(disc_title(&broken), None);
    }

    #[test]
    fn thumbnails_have_a_name_and_perhaps_a_size() {
        let xml = b"<disclib xmlns:di=\"urn:BDA:bdmv;discinfo\"><di:discinfo><di:description>\
            <di:thumbnail href=\"small.jpg\" size=\"416x240\"/>\
            <di:thumbnail href=\"large.jpg\" size=\"big\"/>\
            <di:thumbnail size=\"1x1\"/><thumbnail href=\"other.jpg\"/>\
            </di:description></di:discinfo></disclib>";
        let expected = [("small.jpg", (416, 240)), ("large.jpg", (0, 0))];
        assert_eq!(
            thumbnails(xml),
            expected.map(|(name, size)| Thumbnail {
                file_name: name.to_owned(),
                size
            })
        );
        assert_eq!(thumbnails(b"<not xml"), []);
    }

    #[test]
    fn chapter_names_keep_their_order_and_gaps() {
        let names = "<name>One</name><name/><other>x</other><name>Three</name>";
        let expected = ["One", "", "Three"];
        let bare = format!("<chapters>{names}</chapters>");
        assert_eq!(chapter_names(bare.as_bytes()), expected);
        let inside = format!("<disclib xmlns=\"urn:a\"><chapters>{names}</chapters></disclib>");
        assert_eq!(chapter_names(inside.as_bytes()), expected);
        assert!(chapter_names(b"<names><name>One</name></names>").is_empty());
        assert!(chapter_names(b"<chapters>").is_empty());
    }
}
