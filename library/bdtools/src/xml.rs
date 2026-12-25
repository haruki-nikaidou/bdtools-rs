//! Conversion between element trees and the XML documents for chapters, tags and segment
//! information.

use std::path::Path;

use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use crate::ebml::{Element, ElementId, Value};
use crate::error::Error;
use crate::matroska::schema::{self, ElementDef, Kind};
use crate::text;
use crate::time::{format_timestamp, parse_timestamp};

/// How deep elements may nest, as in the EBML decoder.
const MAX_DEPTH: usize = 64;

/// One of the XML document types.
#[derive(Debug)]
pub struct Document {
    /// The root element.
    pub root: ElementId,
    /// The XML names that differ from the names in the Matroska specification.
    pub names: &'static [(&'static str, ElementId)],
    /// Unsigned integers written as `HH:MM:SS.nnnnnnnnn`.
    pub times: &'static [ElementId],
    /// The elements the document may contain; `None` allows everything below the root.
    pub allowed: Option<&'static [ElementId]>,
}

impl Document {
    /// The XML name of an element; `None` when the document cannot hold it.
    fn name_of(&self, id: ElementId) -> Option<&'static str> {
        let def = schema::def(id).filter(|def| self.allows(def))?;
        let renamed = self.names.iter().find(|&&(_, renamed)| renamed == id);
        Some(renamed.map_or(def.name, |&(name, _)| name))
    }

    /// The element an XML name stands for below `parent`.
    fn element_called(&self, name: &str, parent: ElementId) -> Option<&'static ElementDef> {
        let renamed = self.names.iter().find(|&&(xml_name, _)| xml_name == name);
        let def = match renamed {
            Some(&(_, id)) => schema::def(id),
            None => schema::by_name(name),
        };
        def.filter(|def| self.allows(def) && def.is_child_of(parent))
    }

    fn allows(&self, def: &ElementDef) -> bool {
        let listed = self
            .allowed
            .is_none_or(|allowed| def.id == self.root || allowed.contains(&def.id));
        listed && !def.is_global()
    }
}

/// Writes the tree as a document. Elements that the document type cannot hold are left out, and
/// so are characters that XML cannot hold.
pub fn write(root: &Element, document: &Document, bom: bool) -> String {
    let mut out = String::new();
    if bom {
        out.push('\u{FEFF}');
    }
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    write_element(root, document, 0, &mut out);
    out
}

fn write_element(element: &Element, document: &Document, depth: usize, out: &mut String) {
    let Some(name) = document.name_of(element.id) else {
        return;
    };
    let indent = "  ".repeat(depth);
    let content = match &element.value {
        Value::Master(children) => {
            out.push_str(&format!("{indent}<{name}>\n"));
            for child in children {
                write_element(child, document, depth + 1, out);
            }
            out.push_str(&format!("{indent}</{name}>\n"));
            return;
        }
        Value::Binary(data) => {
            let hex = hex_digits(data);
            out.push_str(&format!("{indent}<{name} format=\"hex\">{hex}</{name}>\n"));
            return;
        }
        Value::Uint(value) if document.times.contains(&element.id) => {
            format_timestamp(i64::try_from(*value).unwrap_or(i64::MAX))
        }
        Value::Uint(value) => value.to_string(),
        Value::Int(value) | Value::Date(value) => value.to_string(),
        Value::Float(value) => value.to_string(),
        Value::Text(value) => escape(value),
    };
    out.push_str(&format!("{indent}<{name}>{content}</{name}>\n"));
}

fn hex_digits(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            // Unescaped, it would be read back as a line feed.
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(c),
            '\0'..' ' | '\u{FFFE}' | '\u{FFFF}' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Reads a document from its text. `load_file` returns the content of the files that binary
/// elements refer to with `@name`.
pub fn read(
    text: &str,
    document: &Document,
    load_file: &mut dyn FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<Element, Error> {
    let mut reader = Reader::from_str(text);
    let mut builder = Builder {
        document,
        load_file,
        open: Vec::new(),
        root: None,
    };
    loop {
        let event = reader.read_event().map_err(|err| {
            Error::Invalid(at_line(text, reader.error_position(), &err.to_string()))
        })?;
        let handled = match event {
            Event::Start(tag) => builder.start(&tag),
            Event::Empty(tag) => builder.start(&tag).and_then(|()| builder.end()),
            Event::End(_) => builder.end(),
            Event::Text(content) => builder.text(&content.xml10_content()),
            Event::CData(content) => builder.text(&content.xml10_content()),
            Event::GeneralRef(reference) => {
                resolve(&reference).and_then(|content| builder.text(&content))
            }
            Event::Eof => break,
            Event::Decl(_) | Event::DocType(_) | Event::Comment(_) | Event::PI(_) => Ok(()),
        };
        handled.map_err(|err| match err {
            Error::Invalid(msg) => Error::Invalid(at_line(text, reader.buffer_position(), &msg)),
            other => other,
        })?;
    }
    if let Some(open) = builder.open.last() {
        return Err(Error::Invalid(format!("<{}> is not closed", open.name)));
    }
    builder
        .root
        .ok_or_else(|| Error::Invalid("the XML document is empty".to_owned()))
}

/// Like [`read`], with the files that the document at `path` refers to relative to it.
pub fn read_relative_to(path: &Path, text: &str, document: &Document) -> Result<Element, Error> {
    let directory = path.parent().unwrap_or(Path::new(""));
    read(text, document, &mut |name| {
        text::read_file(&directory.join(name))
    })
}

fn at_line(text: &str, position: u64, msg: &str) -> String {
    let position = usize::try_from(position).unwrap_or(text.len());
    let before = &text.as_bytes()[..position.min(text.len())];
    let line = 1 + before.iter().filter(|&&byte| byte == b'\n').count();
    format!("line {line}: {msg}")
}

/// Resolves `&name;` and `&#number;`.
fn resolve(reference: &BytesRef<'_>) -> Result<String, Error> {
    let invalid = || Error::Invalid(format!("unknown entity '&{};'", &**reference));
    if let Some(c) = reference.resolve_char_ref().map_err(|_| invalid())? {
        return Ok(c.into());
    }
    let resolved = match &**reference {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        _ => return Err(invalid()),
    };
    Ok(resolved.to_owned())
}

/// How the text of a binary element encodes its bytes.
#[derive(Clone, Copy)]
enum BinaryFormat {
    Hex,
    Base64,
    Ascii,
}

/// An element whose end tag was not seen yet.
struct Open {
    def: &'static ElementDef,
    /// The name used in the document, for messages.
    name: String,
    format: BinaryFormat,
    children: Vec<Element>,
    text: String,
}

impl Open {
    fn new(def: &'static ElementDef, name: &str) -> Self {
        Self {
            def,
            name: name.to_owned(),
            format: BinaryFormat::Base64,
            children: Vec::new(),
            text: String::new(),
        }
    }

    fn add(&mut self, child: Element, name: &str) -> Result<(), Error> {
        let once = schema::def(child.id).is_some_and(|def| !def.multiple);
        if once && self.children.iter().any(|other| other.id == child.id) {
            return Err(Error::Invalid(format!(
                "<{name}> may occur only once in <{}>",
                self.name
            )));
        }
        self.children.push(child);
        Ok(())
    }
}

struct Builder<'a> {
    document: &'a Document,
    load_file: &'a mut dyn FnMut(&str) -> Result<Vec<u8>, Error>,
    /// The open elements, outermost first.
    open: Vec<Open>,
    root: Option<Element>,
}

impl Builder<'_> {
    fn start(&mut self, tag: &BytesStart<'_>) -> Result<(), Error> {
        let tag_name = tag.name();
        let name: &str = tag_name.as_ref();
        if self.open.len() == MAX_DEPTH {
            return Err(Error::Invalid("the elements nest too deeply".to_owned()));
        }
        let mut open = Open::new(self.definition(name)?, name);
        for attribute in tag.attributes() {
            let attribute = attribute.map_err(|err| Error::Invalid(err.to_string()))?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|err| Error::Invalid(err.to_string()))?;
            self.attribute(&mut open, attribute.key.as_ref(), &value)?;
        }
        self.open.push(open);
        Ok(())
    }

    fn definition(&self, name: &str) -> Result<&'static ElementDef, Error> {
        if let Some(parent) = self.open.last() {
            return self
                .document
                .element_called(name, parent.def.id)
                .ok_or_else(|| {
                    Error::Invalid(format!("<{name}> is not allowed in <{}>", parent.name))
                });
        }
        if self.root.is_some() {
            return Err(Error::Invalid("there is a second root element".to_owned()));
        }
        schema::def(self.document.root)
            .filter(|def| def.name == name)
            .ok_or_else(|| {
                let expected = self.document.root;
                Error::Invalid(format!("the root element is <{name}>, not <{expected}>"))
            })
    }

    /// On a master, an attribute is another way to write a child element.
    fn attribute(&mut self, open: &mut Open, name: &str, value: &str) -> Result<(), Error> {
        let not_allowed = || {
            Error::Invalid(format!(
                "the attribute '{name}' is not allowed in <{}>",
                open.name
            ))
        };
        if open.def.kind == Kind::Master {
            let def = self
                .document
                .element_called(name, open.def.id)
                .filter(|def| def.kind != Kind::Master)
                .ok_or_else(not_allowed)?;
            let mut child = Open::new(def, name);
            child.text.push_str(value);
            let child = self.close(child)?;
            return open.add(child, name);
        }
        if open.def.kind != Kind::Binary || name != "format" {
            return Err(not_allowed());
        }
        open.format = match value {
            "hex" => BinaryFormat::Hex,
            "base64" => BinaryFormat::Base64,
            "ascii" => BinaryFormat::Ascii,
            _ => return Err(Error::Invalid(format!("unknown binary format '{value}'"))),
        };
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), Error> {
        match self.open.last_mut() {
            Some(open) if open.def.kind != Kind::Master => open.text.push_str(text),
            _ if text.trim().is_empty() => {}
            Some(open) => {
                let name = &open.name;
                return Err(Error::Invalid(format!("<{name}> cannot contain text")));
            }
            None => {
                return Err(Error::Invalid("there is text outside the root".to_owned()));
            }
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), Error> {
        // The XML reader reports end tags that have no start tag.
        let Some(open) = self.open.pop() else {
            return Ok(());
        };
        let name = open.name.clone();
        let element = self.close(open)?;
        match self.open.last_mut() {
            Some(parent) => parent.add(element, &name)?,
            None => self.root = Some(element),
        }
        Ok(())
    }

    fn close(&mut self, open: Open) -> Result<Element, Error> {
        let id = open.def.id;
        let text = open.text.trim();
        let invalid = || Error::Invalid(format!("invalid value '{text}' of <{}>", open.name));
        let value = match open.def.kind {
            Kind::Master => Value::Master(open.children),
            Kind::Uint if self.document.times.contains(&id) => {
                let time = parse_timestamp(text)?;
                Value::Uint(u64::try_from(time).map_err(|_| invalid())?)
            }
            Kind::Uint => Value::Uint(text.parse().map_err(|_| invalid())?),
            Kind::Int => Value::Int(text.parse().map_err(|_| invalid())?),
            Kind::Date => Value::Date(text.parse().map_err(|_| invalid())?),
            Kind::Float => Value::Float(text.parse().map_err(|_| invalid())?),
            Kind::Ascii | Kind::Utf8 => Value::Text(text.to_owned()),
            Kind::Binary => {
                let data = match (text.strip_prefix('@'), open.format) {
                    (Some(file), _) => Some((self.load_file)(file)?),
                    (None, BinaryFormat::Ascii) => Some(text.as_bytes().to_vec()),
                    (None, BinaryFormat::Hex) => decode_hex(text),
                    (None, BinaryFormat::Base64) => decode_base64(text),
                };
                Value::Binary(data.ok_or_else(invalid)?)
            }
        };
        Ok(Element {
            id,
            value,
            span: None,
        })
    }
}

/// Decodes hexadecimal digits; whitespace and `0x` prefixes are skipped.
pub fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let digits: String = text.split_whitespace().collect();
    let digits = digits.replace("0x", "");
    let nibble = |byte: u8| char::from(byte).to_digit(16);
    let mut data = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_bytes().chunks(2) {
        let &[high, low] = pair else {
            return None;
        };
        data.push((nibble(high)? << 4 | nibble(low)?) as u8);
    }
    Some(data)
}

/// Decodes standard base64 with or without padding; whitespace is skipped.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let end = digits
        .iter()
        .position(|&byte| byte == b'=')
        .unwrap_or(digits.len());
    let (digits, padding) = digits.split_at(end);
    let padding_is_valid = match padding {
        [] => true,
        [b'='] | [b'=', b'='] => (digits.len() + padding.len()).is_multiple_of(4),
        _ => false,
    };
    if !padding_is_valid || digits.len() % 4 == 1 {
        return None;
    }
    let mut data = Vec::with_capacity(digits.len() * 3 / 4);
    for group in digits.chunks(4) {
        let mut bits = 0u32;
        for &digit in group {
            let value = match digit {
                b'A'..=b'Z' => digit - b'A',
                b'a'..=b'z' => digit - b'a' + 26,
                b'0'..=b'9' => digit - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(value);
        }
        bits <<= 6 * (4 - group.len());
        data.extend_from_slice(&bits.to_be_bytes()[1..group.len()]);
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::schema::ids;

    const DOCUMENT: Document = Document {
        root: ids::CHAPTERS,
        names: &[
            ("ChapterString", ids::CHAP_STRING),
            ("ChapterSegmentUID", ids::CHAPTER_SEGMENT_UUID),
        ],
        times: &[ids::CHAPTER_TIME_START],
        allowed: None,
    };

    fn read_text(text: &str) -> Result<Element, Error> {
        read(text, &DOCUMENT, &mut |name| {
            Ok(format!("content of {name}").into_bytes())
        })
    }

    fn atom(children: Vec<Element>) -> Element {
        let atom = Element::master(ids::CHAPTER_ATOM, children);
        Element::master(
            ids::CHAPTERS,
            vec![Element::master(ids::EDITION_ENTRY, vec![atom])],
        )
    }

    fn in_atom(content: &str) -> String {
        format!(
            "<Chapters><EditionEntry><ChapterAtom>{content}</ChapterAtom></EditionEntry></Chapters>"
        )
    }

    #[test]
    fn trees_are_written_with_renamed_elements() {
        let tree = atom(vec![
            Element::uint(ids::CHAPTER_UID, 7),
            Element::uint(ids::CHAPTER_TIME_START, 1_500_000_000),
            Element::binary(ids::CHAPTER_SEGMENT_UUID, [0x0A, 0xFF]),
            Element::binary(ids::VOID, [0]),
            Element::master(
                ids::CHAPTER_DISPLAY,
                vec![Element::text(ids::CHAP_STRING, "a & <b>\r\u{1}")],
            ),
        ]);
        let expected = "\u{FEFF}<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<Chapters>
  <EditionEntry>
    <ChapterAtom>
      <ChapterUID>7</ChapterUID>
      <ChapterTimeStart>00:00:01.500000000</ChapterTimeStart>
      <ChapterSegmentUID format=\"hex\">0aff</ChapterSegmentUID>
      <ChapterDisplay>
        <ChapterString>a &amp; &lt;b&gt;&#13;</ChapterString>
      </ChapterDisplay>
    </ChapterAtom>
  </EditionEntry>
</Chapters>
";
        assert_eq!(write(&tree, &DOCUMENT, true), expected);
        assert_eq!(
            write(&tree, &DOCUMENT, false),
            expected.trim_start_matches('\u{FEFF}')
        );
    }

    #[test]
    fn markup_variants_are_understood() {
        let text = "<?xml version=\"1.0\"?>
<!DOCTYPE Chapters SYSTEM \"matroskachapters.dtd\">
<Chapters><!-- comment -->
  <EditionEntry>
    <ChapterAtom ChapterUID=\"7\" ChapterTimeStart=\"00:00:02\">
      <ChapterDisplay ChapString='x&quot;y'/>
      <ChapterDisplay><ChapterString> a<![CDATA[<&>]]>&#x3042;&amp; </ChapterString></ChapterDisplay>
    </ChapterAtom>
  </EditionEntry>
</Chapters>";
        let display = |name| {
            Element::master(
                ids::CHAPTER_DISPLAY,
                vec![Element::text(ids::CHAP_STRING, name)],
            )
        };
        let expected = atom(vec![
            Element::uint(ids::CHAPTER_UID, 7),
            Element::uint(ids::CHAPTER_TIME_START, 2_000_000_000),
            display("x\"y"),
            display("a<&>あ&"),
        ]);
        assert_eq!(read_text(text).unwrap(), expected);
    }

    #[test]
    fn binaries_are_read_in_every_format() {
        let cases: [(&str, &str, &[u8]); 8] = [
            (" format=\"hex\"", "0x0a 0xFF\n 01", &[0x0A, 0xFF, 1]),
            (" format=\"base64\"", "AQ ID", &[1, 2, 3]),
            ("", "AQI=", &[1, 2]),
            ("", "+/8", &[0xFB, 0xFF]),
            ("", "AQ==", &[1]),
            ("", "", &[]),
            (" format=\"ascii\"", "a&amp;b", b"a&b"),
            (" format=\"hex\"", "@x.bin", b"content of x.bin"),
        ];
        for (attribute, content, expected) in cases {
            let text = in_atom(&format!(
                "<ChapterSegmentUID{attribute}>{content}</ChapterSegmentUID>"
            ));
            let expected = atom(vec![Element::binary(ids::CHAPTER_SEGMENT_UUID, expected)]);
            assert_eq!(read_text(&text).unwrap(), expected, "{content}");
        }
    }

    #[test]
    fn invalid_documents_are_rejected_with_the_line() {
        let cases = [
            "",
            "<Tags/>",
            "<Chapters/><Chapters/>",
            "<Chapters>text</Chapters>",
            "<Chapters><EditionEntry></Chapters>",
            "<Chapters><EditionEntry>",
            "<Chapters><ChapterAtom/></Chapters>",
            "<Chapters><Void/></Chapters>",
            &in_atom("<ChapterUID>x</ChapterUID>"),
            &in_atom("<ChapterUID>1</ChapterUID><ChapterUID>2</ChapterUID>"),
            &in_atom("<ChapterUID format=\"hex\">1</ChapterUID>"),
            &in_atom("<ChapterTimeStart>12</ChapterTimeStart>"),
            &in_atom("<ChapterStringUID>&unknown;</ChapterStringUID>"),
            &in_atom("<ChapterSegmentUID format=\"hex\">123</ChapterSegmentUID>"),
            &in_atom("<ChapterSegmentUID format=\"octal\">123</ChapterSegmentUID>"),
            &in_atom("<ChapterSegmentUID>A</ChapterSegmentUID>"),
            &in_atom("<ChapterSegmentUID>A=</ChapterSegmentUID>"),
            &in_atom("<ChapterSegmentUID>AA=A</ChapterSegmentUID>"),
        ];
        for text in cases {
            assert!(read_text(text).is_err(), "{text}");
        }
        let err = read_text("<Chapters>\n<EditionEntry>\n<Nonsense/>").unwrap_err();
        assert_eq!(
            err.to_string(),
            "line 3: <Nonsense> is not allowed in <EditionEntry>"
        );
    }

    #[test]
    fn deep_nesting_is_an_error() {
        let text = format!(
            "<Chapters><EditionEntry>{}",
            "<ChapterAtom>".repeat(100_000)
        );
        assert!(read_text(&text).is_err());
    }
}
