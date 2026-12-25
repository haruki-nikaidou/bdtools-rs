//! Element trees: decoding, access and encoding.

use std::collections::HashMap;
use std::ops::Range;

use super::vint::{id_len, read_header, size_len, write_id, write_size};
use crate::error::Error;
use crate::matroska::schema::{self, ElementId, Kind, ids};

/// How deep masters may nest. Matroska itself needs far less; the limit keeps hostile files from
/// exhausting the stack.
const MAX_DEPTH: usize = 64;

/// Where an element was found in its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// The absolute offset of the ID.
    pub pos: u64,
    /// Bytes of the ID and the size field together.
    pub header_len: u8,
    /// The size of the payload, `None` when it was stored as unknown.
    pub size: Option<u64>,
}

impl Span {
    /// The absolute offset of the payload.
    pub fn data_pos(&self) -> u64 {
        self.pos + u64::from(self.header_len)
    }
}

/// The payload of an element.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Master(Vec<Element>),
    Uint(u64),
    Int(i64),
    Float(f64),
    Text(String),
    /// Nanoseconds since 2001-01-01T00:00:00Z.
    Date(i64),
    Binary(Vec<u8>),
}

/// One element with everything below it.
#[derive(Debug, Clone)]
pub struct Element {
    pub id: ElementId,
    pub value: Value,
    /// `None` for elements that were not read from a file.
    pub span: Option<Span>,
}

/// Compares ID and value; the place in the file does not matter.
impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.value == other.value
    }
}

impl Element {
    fn new(id: ElementId, value: Value) -> Self {
        Self {
            id,
            value,
            span: None,
        }
    }

    pub fn master(id: ElementId, children: Vec<Element>) -> Self {
        Self::new(id, Value::Master(children))
    }

    pub fn uint(id: ElementId, value: u64) -> Self {
        Self::new(id, Value::Uint(value))
    }

    pub fn int(id: ElementId, value: i64) -> Self {
        Self::new(id, Value::Int(value))
    }

    pub fn float(id: ElementId, value: f64) -> Self {
        Self::new(id, Value::Float(value))
    }

    pub fn text(id: ElementId, value: impl Into<String>) -> Self {
        Self::new(id, Value::Text(value.into()))
    }

    /// A date in nanoseconds since 2001-01-01T00:00:00Z.
    pub fn date(id: ElementId, value: i64) -> Self {
        Self::new(id, Value::Date(value))
    }

    pub fn binary(id: ElementId, value: impl Into<Vec<u8>>) -> Self {
        Self::new(id, Value::Binary(value.into()))
    }

    /// The children; empty when the element is not a master.
    pub fn children(&self) -> &[Element] {
        match &self.value {
            Value::Master(children) => children,
            _ => &[],
        }
    }

    /// The children for editing.
    ///
    /// # Panics
    ///
    /// Panics when the element is not a master.
    pub fn children_mut(&mut self) -> &mut Vec<Element> {
        match &mut self.value {
            Value::Master(children) => children,
            _ => panic!("{} is not a master element", self.id),
        }
    }

    /// The first child with the given ID.
    pub fn find(&self, id: ElementId) -> Option<&Element> {
        self.children().iter().find(|child| child.id == id)
    }

    /// All children with the given ID.
    pub fn find_all(&self, id: ElementId) -> impl Iterator<Item = &Element> {
        self.children().iter().filter(move |child| child.id == id)
    }

    pub fn as_uint(&self) -> Option<u64> {
        match self.value {
            Value::Uint(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self.value {
            Value::Int(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self.value {
            Value::Float(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match &self.value {
            Value::Text(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_date(&self) -> Option<i64> {
        match self.value {
            Value::Date(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_binary(&self) -> Option<&[u8]> {
        match &self.value {
            Value::Binary(value) => Some(value),
            _ => None,
        }
    }

    /// The value of the first child with the given ID; schema defaults are not applied.
    pub fn uint_of(&self, id: ElementId) -> Option<u64> {
        self.find(id)?.as_uint()
    }

    /// See [`Element::uint_of`].
    pub fn int_of(&self, id: ElementId) -> Option<i64> {
        self.find(id)?.as_int()
    }

    /// See [`Element::uint_of`].
    pub fn float_of(&self, id: ElementId) -> Option<f64> {
        self.find(id)?.as_float()
    }

    /// See [`Element::uint_of`].
    pub fn text_of(&self, id: ElementId) -> Option<&str> {
        self.find(id)?.as_text()
    }

    /// See [`Element::uint_of`].
    pub fn date_of(&self, id: ElementId) -> Option<i64> {
        self.find(id)?.as_date()
    }

    /// See [`Element::uint_of`].
    pub fn binary_of(&self, id: ElementId) -> Option<&[u8]> {
        self.find(id)?.as_binary()
    }

    /// Replaces the first child that has the ID of `child`, or appends `child`.
    ///
    /// # Panics
    ///
    /// Panics when the element is not a master.
    pub fn set(&mut self, child: Element) {
        let children = self.children_mut();
        match children.iter_mut().find(|old| old.id == child.id) {
            Some(old) => *old = child,
            None => children.push(child),
        }
    }

    /// Removes all children with the given ID.
    ///
    /// # Panics
    ///
    /// Panics when the element is not a master.
    pub fn remove_all(&mut self, id: ElementId) {
        self.children_mut().retain(|child| child.id != id);
    }

    /// The master at the end of a path below this one. Masters that do not exist are created.
    ///
    /// # Panics
    ///
    /// Panics when an element on the path is not a master.
    pub fn master_mut(&mut self, path: &[ElementId]) -> &mut Element {
        let mut current = self;
        for &id in path {
            let children = current.children_mut();
            let index = children
                .iter()
                .position(|child| child.id == id)
                .unwrap_or_else(|| {
                    children.push(Element::master(id, Vec::new()));
                    children.len() - 1
                });
            current = &mut children[index];
        }
        current
    }

    /// Replaces the values of the unsigned integers with one of the `ids`, anywhere in the tree.
    pub fn remap(&mut self, ids: &[ElementId], map: &HashMap<u64, u64>) {
        if map.is_empty() {
            return;
        }
        match &mut self.value {
            Value::Master(children) => {
                for child in children {
                    child.remap(ids, map);
                }
            }
            Value::Uint(value) if ids.contains(&self.id) => {
                if let Some(new) = map.get(value) {
                    *value = *new;
                }
            }
            _ => {}
        }
    }
}

/// Decodes the element at the start of `data`, which was read from offset `base_pos`. Bytes after
/// the element are ignored.
pub fn decode_element(data: &[u8], base_pos: u64) -> Result<Element, Error> {
    let header = read_header(&mut &*data).map_err(|err| err.offset_by(base_pos))?;
    let mut decoder = Decoder {
        data,
        base_pos,
        path: header.map_or_else(Vec::new, |header| schema::ancestors(header.id)),
        depth: 0,
    };
    let (element, _) = decoder.element(0..data.len())?;
    Ok(element)
}

/// Decodes the payload of a `parent` element, which was read from offset `base_pos`.
pub fn decode_children(
    data: &[u8],
    base_pos: u64,
    parent: ElementId,
) -> Result<Vec<Element>, Error> {
    let mut decoder = Decoder {
        data,
        base_pos,
        path: schema::ancestors(parent),
        depth: 0,
    };
    let (children, _) = decoder.children(parent, 0..data.len(), SizeKind::Known)?;
    Ok(children)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SizeKind {
    Known,
    Unknown,
}

struct Decoder<'a> {
    data: &'a [u8],
    base_pos: u64,
    /// The open elements, outermost first.
    path: Vec<ElementId>,
    /// How many masters inside `data` are open.
    depth: usize,
}

impl Decoder<'_> {
    /// Decodes the element at the start of `range` and returns it with the position after it.
    fn element(&mut self, range: Range<usize>) -> Result<(Element, usize), Error> {
        let start = range.start;
        let header = read_header(&mut &self.data[range.clone()])
            .map_err(|err| err.offset_by(self.base_pos + start as u64))?
            .ok_or_else(|| self.error(start, "the data ends before the element".to_owned()))?;
        let id = header.id;
        let kind = schema::def(id).map_or(Kind::Binary, |def| def.kind);
        let payload = start + usize::from(header.len);
        let end = match header.size {
            Some(size) => usize::try_from(size)
                .ok()
                .and_then(|size| payload.checked_add(size))
                .filter(|&end| end <= range.end)
                .ok_or_else(|| {
                    self.error(start, format!("{id} is larger than the space around it"))
                })?,
            None if kind == Kind::Master => range.end,
            None => return Err(self.error(start, format!("{id} has an unknown size"))),
        };
        let (value, end) = if kind == Kind::Master {
            let size = match header.size {
                Some(_) => SizeKind::Known,
                None => SizeKind::Unknown,
            };
            let (children, end) = self.children(id, payload..end, size)?;
            (Value::Master(children), end)
        } else {
            let value = decode_value(kind, &self.data[payload..end])
                .map_err(|msg| self.error(start, format!("{id} {msg}")))?;
            (value, end)
        };
        let span = Some(Span {
            pos: self.base_pos + start as u64,
            header_len: header.len,
            size: header.size,
        });
        Ok((Element { id, value, span }, end))
    }

    /// Decodes the children of a `parent` with the payload `range` and returns them with the
    /// position after the last one.
    fn children(
        &mut self,
        parent: ElementId,
        range: Range<usize>,
        size: SizeKind,
    ) -> Result<(Vec<Element>, usize), Error> {
        if self.depth == MAX_DEPTH {
            return Err(self.error(range.start, "the elements nest too deeply".to_owned()));
        }
        self.depth += 1;
        self.path.push(parent);
        let mut children = Vec::new();
        let mut pos = range.start;
        while pos < range.end {
            if size == SizeKind::Unknown {
                let header = read_header(&mut &self.data[pos..range.end])
                    .map_err(|err| err.offset_by(self.base_pos + pos as u64))?;
                if header.is_some_and(|header| schema::ends_unknown_size(header.id, &self.path)) {
                    break;
                }
            }
            let (child, next) = self.element(pos..range.end)?;
            children.push(child);
            pos = next;
        }
        self.path.pop();
        self.depth -= 1;
        Ok((children, pos))
    }

    fn error(&self, pos: usize, msg: String) -> Error {
        Error::Ebml {
            pos: self.base_pos + pos as u64,
            msg,
        }
    }
}

/// Decodes a payload that is not a master; the error completes the sentence "<element> …".
fn decode_value(kind: Kind, data: &[u8]) -> Result<Value, String> {
    let bad_length = || format!("has an invalid length of {} bytes", data.len());
    match kind {
        Kind::Uint if data.len() <= 8 => Ok(Value::Uint(decode_uint(data))),
        Kind::Int if data.len() <= 8 => Ok(Value::Int(decode_int(data))),
        Kind::Date if matches!(data.len(), 0 | 8) => Ok(Value::Date(decode_int(data))),
        Kind::Float => match data.len() {
            0 => Ok(Value::Float(0.0)),
            4 => Ok(Value::Float(
                f32::from_bits(decode_uint(data) as u32).into(),
            )),
            8 => Ok(Value::Float(f64::from_bits(decode_uint(data)))),
            _ => Err(bad_length()),
        },
        Kind::Ascii | Kind::Utf8 => {
            let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
            Ok(Value::Text(
                String::from_utf8_lossy(&data[..end]).into_owned(),
            ))
        }
        Kind::Binary => Ok(Value::Binary(data.to_vec())),
        Kind::Uint | Kind::Int | Kind::Date | Kind::Master => Err(bad_length()),
    }
}

fn decode_uint(data: &[u8]) -> u64 {
    data.iter()
        .fold(0, |value, &byte| value << 8 | u64::from(byte))
}

fn decode_int(data: &[u8]) -> i64 {
    if data.is_empty() {
        return 0;
    }
    let unused = 64 - 8 * data.len();
    (decode_uint(data) << unused).cast_signed() >> unused
}

/// Appends the element with minimal size fields. CRC-32 elements are left out, because nothing
/// keeps them up to date; the payload of a Void is zeroed.
pub fn encode(el: &Element, out: &mut Vec<u8>) {
    encode_sized(el, None, out);
}

/// Like [`encode`], with a size field of `width` bytes for the element itself.
///
/// # Panics
///
/// Panics when the size does not fit into `width` bytes.
pub fn encode_with_size_width(el: &Element, width: u8, out: &mut Vec<u8>) {
    encode_sized(el, Some(width), out);
}

/// The number of bytes [`encode`] appends.
pub fn encoded_len(el: &Element) -> u64 {
    if el.id == ids::CRC_32 {
        return 0;
    }
    let payload = payload_len(el);
    u64::from(id_len(el.id)) + u64::from(size_len(payload)) + payload
}

fn encode_sized(el: &Element, width: Option<u8>, out: &mut Vec<u8>) {
    if el.id == ids::CRC_32 {
        return;
    }
    write_id(out, el.id);
    write_size(out, payload_len(el), width);
    match &el.value {
        Value::Master(children) => {
            for child in children {
                encode_sized(child, None, out);
            }
        }
        Value::Uint(value) => {
            out.extend_from_slice(&value.to_be_bytes()[8 - uint_len(*value)..]);
        }
        Value::Int(value) => out.extend_from_slice(&value.to_be_bytes()[8 - int_len(*value)..]),
        Value::Float(value) => out.extend_from_slice(&value.to_be_bytes()),
        Value::Date(value) => out.extend_from_slice(&value.to_be_bytes()),
        Value::Text(text) => out.extend_from_slice(text.as_bytes()),
        Value::Binary(data) if el.id == ids::VOID => out.resize(out.len() + data.len(), 0),
        Value::Binary(data) => out.extend_from_slice(data),
    }
}

fn payload_len(el: &Element) -> u64 {
    match &el.value {
        Value::Master(children) => children.iter().map(encoded_len).sum(),
        Value::Uint(value) => uint_len(*value) as u64,
        Value::Int(value) => int_len(*value) as u64,
        Value::Float(_) | Value::Date(_) => 8,
        Value::Text(text) => text.len() as u64,
        Value::Binary(data) => data.len() as u64,
    }
}

fn uint_len(value: u64) -> usize {
    let bits = 64 - value.leading_zeros() as usize;
    bits.div_ceil(8).max(1)
}

fn int_len(value: i64) -> usize {
    // One more bit than the magnitude needs, for the sign.
    let bits = 65 - (value ^ (value >> 63)).leading_zeros() as usize;
    bits.div_ceil(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(el: &Element) -> Vec<u8> {
        let mut out = Vec::new();
        encode(el, &mut out);
        assert_eq!(out.len() as u64, encoded_len(el));
        out
    }

    #[test]
    fn a_tree_with_every_kind_of_value_round_trips() {
        let block_group = Element::master(
            ids::BLOCK_GROUP,
            vec![
                Element::binary(ids::BLOCK, [0x81, 0, 0, 0, 1, 2, 3]),
                Element::int(ids::REFERENCE_BLOCK, -40),
                Element::int(ids::DISCARD_PADDING, i64::MIN),
            ],
        );
        let tree = Element::master(
            ids::SEGMENT,
            vec![
                Element::master(
                    ids::INFO,
                    vec![
                        Element::uint(ids::TIMESTAMP_SCALE, 1_000_000),
                        Element::float(ids::DURATION, 1234.5),
                        Element::date(ids::DATE_UTC, -1),
                        Element::text(ids::TITLE, "空の境界"),
                        Element::binary(ids::VOID, vec![0; 200]),
                        Element::binary(ElementId(0x4DBC), [1, 2]),
                    ],
                ),
                Element::master(ids::TRACKS, vec![]),
                Element::master(ids::CLUSTER, vec![block_group]),
            ],
        );
        let bytes = encoded(&tree);
        let decoded = decode_element(&bytes, 100).unwrap();
        assert_eq!(decoded, tree);
        assert_eq!(
            decoded.children()[0].span,
            Some(Span {
                pos: 100 + 4 + 2,
                header_len: 4 + 2,
                size: Some(encoded_len(&tree.children()[0]) - 6),
            })
        );
    }

    #[test]
    fn integers_use_the_shortest_encoding() {
        for (value, len) in [
            (0, 1),
            (127, 1),
            (128, 2),
            (-128, 1),
            (-129, 2),
            (i64::MAX, 8),
        ] {
            let bytes = encoded(&Element::int(ids::REFERENCE_BLOCK, value));
            assert_eq!(bytes.len(), 2 + len, "{value}");
            assert_eq!(decode_element(&bytes, 0).unwrap().as_int(), Some(value));
        }
        for (value, len) in [(0, 1), (255, 1), (256, 2), (u64::MAX, 8)] {
            let bytes = encoded(&Element::uint(ids::CUE_TIME, value));
            assert_eq!(bytes.len(), 2 + len, "{value}");
            assert_eq!(decode_element(&bytes, 0).unwrap().as_uint(), Some(value));
        }
    }

    #[test]
    fn empty_short_and_padded_payloads_are_decoded() {
        let value = |kind, data: &[u8]| decode_value(kind, data).unwrap();
        assert_eq!(value(Kind::Uint, &[]), Value::Uint(0));
        assert_eq!(value(Kind::Int, &[]), Value::Int(0));
        assert_eq!(value(Kind::Float, &[]), Value::Float(0.0));
        assert_eq!(value(Kind::Float, &[0x3F, 0x80, 0, 0]), Value::Float(1.0));
        assert_eq!(
            value(Kind::Ascii, b"und\0\0junk"),
            Value::Text("und".to_owned())
        );
        assert_eq!(
            value(Kind::Utf8, b"a\xFF"),
            Value::Text("a\u{FFFD}".to_owned())
        );
        for (kind, len) in [(Kind::Uint, 9), (Kind::Float, 3), (Kind::Date, 4)] {
            assert!(decode_value(kind, &vec![0; len]).is_err());
        }
    }

    #[test]
    fn crc_is_kept_on_decode_and_never_written() {
        let bytes = [0x16, 0x54, 0xAE, 0x6B, 0x86, 0xBF, 0x84, 1, 2, 3, 4];
        let tracks = decode_element(&bytes, 0).unwrap();
        assert_eq!(tracks.binary_of(ids::CRC_32), Some(&[1, 2, 3, 4][..]));
        assert_eq!(encoded(&tracks), [0x16, 0x54, 0xAE, 0x6B, 0x80]);
    }

    #[test]
    fn only_the_outer_size_field_is_widened() {
        let info = Element::master(ids::INFO, vec![Element::uint(ids::TIMESTAMP_SCALE, 1)]);
        let mut out = Vec::new();
        encode_with_size_width(&info, 3, &mut out);
        assert_eq!(
            out,
            [
                0x15, 0x49, 0xA9, 0x66, 0x20, 0, 5, 0x2A, 0xD7, 0xB1, 0x81, 1
            ]
        );
    }

    #[test]
    fn an_unknown_size_ends_at_an_element_of_an_ancestor() {
        // EditionEntry { ChapterAtom(unknown) { ChapterUID, unknown element, ChapterAtom(unknown)
        // { ChapterUID } }, EditionFlagHidden, Void }
        let bytes = [
            0x45, 0xB9, 0x96, 0xB6, 0xFF, 0x73, 0xC4, 0x81, 1, 0x4D, 0xBC, 0x81, 9, 0xB6, 0xFF,
            0x73, 0xC4, 0x81, 2, 0x45, 0xBD, 0x81, 1, 0xEC, 0x80,
        ];
        let edition = decode_element(&bytes, 0).unwrap();
        assert_eq!(edition.children().len(), 3);
        let atom = &edition.children()[0];
        assert_eq!(atom.span.unwrap().size, None);
        assert_eq!(atom.uint_of(ids::CHAPTER_UID), Some(1));
        let inner = atom.find(ids::CHAPTER_ATOM).unwrap();
        assert_eq!(inner.uint_of(ids::CHAPTER_UID), Some(2));
        assert_eq!(edition.uint_of(ids::EDITION_FLAG_HIDDEN), Some(1));
    }

    #[test]
    fn an_unknown_size_element_decoded_alone_ends_at_its_next_sibling() {
        // Cluster(unknown) { Timestamp }, Cues {}
        let bytes = [
            0x1F, 0x43, 0xB6, 0x75, 0xFF, 0xE7, 0x81, 5, 0x1C, 0x53, 0xBB, 0x6B, 0x80,
        ];
        let cluster = decode_element(&bytes, 0).unwrap();
        assert_eq!(
            cluster,
            Element::master(ids::CLUSTER, vec![Element::uint(ids::TIMESTAMP, 5)])
        );
    }

    #[test]
    fn damaged_data_is_an_error_with_its_position() {
        // The second child claims more bytes than its parent has.
        let bytes = [
            0x15, 0x49, 0xA9, 0x66, 0x87, 0x4D, 0x80, 0x81, b'x', 0x57, 0x41, 0x82,
        ];
        let err = decode_element(&bytes, 1000).unwrap_err();
        assert!(matches!(err, Error::Ebml { pos: 1009, .. }), "{err}");
        // An unknown size on something that is not a master.
        assert!(decode_element(&[0xE7, 0xFF, 1], 0).is_err());
        assert!(decode_element(&[], 0).is_err());
    }

    #[test]
    fn endless_nesting_is_an_error() {
        let bytes = [0xB6, 0xFF].repeat(100_000);
        assert!(decode_element(&bytes, 0).is_err());
    }

    #[test]
    fn set_replaces_the_first_match_or_appends() {
        let mut tag = Element::master(ids::CHAPTER_DISPLAY, vec![]);
        tag.set(Element::text(ids::CHAP_LANGUAGE, "eng"));
        tag.children_mut()
            .push(Element::text(ids::CHAP_LANGUAGE, "ger"));
        tag.set(Element::text(ids::CHAP_LANGUAGE, "jpn"));
        let languages: Vec<_> = tag
            .find_all(ids::CHAP_LANGUAGE)
            .filter_map(Element::as_text)
            .collect();
        assert_eq!(languages, ["jpn", "ger"]);
        tag.remove_all(ids::CHAP_LANGUAGE);
        assert!(tag.children().is_empty());
    }
}
