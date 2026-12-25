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
}
