//! The parts of a file outside the Clusters, as bytes and element trees. Nothing here does IO.

use crate::ebml::{
    Element, Value, encode, encode_with_size_width, encoded_len, size_len, write_id, write_size,
};
use crate::error::Error;
use crate::matroska::schema::{self, ElementId, ids};

/// The width of the size field of the Segment, which is filled in at the end.
pub(super) const SEGMENT_SIZE_WIDTH: u8 = 8;
/// The bytes at the start of the Segment that hold the first SeekHead.
pub(super) const SEEK_HEAD_REGION: u64 = 256;
/// The size of the Void behind the Tracks, which leaves room for later edits.
pub(super) const TRACKS_PADDING: u64 = 1024;

/// The DocTypeVersion that every file has at least; the writer itself uses elements of version 4.
const MIN_DOC_TYPE_VERSION: u8 = 4;
const DOC_TYPE_READ_VERSION: u64 = 2;

/// The smallest element: a Void without payload.
const MIN_ELEMENT_LEN: u64 = 2;

/// A place in front of the Clusters that `finish` may write to again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Slot {
    pub pos: u64,
    pub len: u64,
    /// It holds an element, not just a Void.
    pub used: bool,
}

pub(super) fn ebml_header(webm: bool, doc_type_version: u8) -> Element {
    let doc_type = if webm { "webm" } else { "matroska" };
    Element::master(
        ids::EBML,
        vec![
            Element::uint(ids::EBML_VERSION, 1),
            Element::uint(ids::EBML_READ_VERSION, 1),
            Element::uint(ids::EBML_MAX_ID_LENGTH, 4),
            Element::uint(ids::EBML_MAX_SIZE_LENGTH, 8),
            Element::text(ids::DOC_TYPE, doc_type),
            Element::uint(ids::DOC_TYPE_VERSION, doc_type_version.into()),
            Element::uint(ids::DOC_TYPE_READ_VERSION, DOC_TYPE_READ_VERSION),
        ],
    )
}

/// The DocTypeVersion for a file with the given elements.
pub(super) fn doc_type_version<'a>(elements: impl IntoIterator<Item = &'a Element>) -> u8 {
    elements
        .into_iter()
        .map(min_version)
        .fold(MIN_DOC_TYPE_VERSION, u8::max)
}

/// The highest version that `element` or anything below it needs.
fn min_version(element: &Element) -> u8 {
    let own = schema::def(element.id).map_or(0, |def| def.min_version);
    element
        .children()
        .iter()
        .map(min_version)
        .fold(own, u8::max)
}

/// Prepares an element below the Segment for writing: `None` when nothing of it remains, because
/// it has no children or because it is not part of WebM.
pub(super) fn level1(element: Option<Element>, webm: bool) -> Option<Element> {
    let mut element = element?;
    if webm {
        if !is_webm(&element) {
            return None;
        }
        retain_webm(&mut element);
    }
    (!element.children().is_empty()).then_some(element)
}

/// Removes everything below `element` that is not part of WebM.
pub(super) fn retain_webm(element: &mut Element) {
    if let Value::Master(children) = &mut element.value {
        children.retain(is_webm);
        children.iter_mut().for_each(retain_webm);
    }
}

fn is_webm(element: &Element) -> bool {
    schema::def(element.id).is_some_and(|def| def.webm)
}

/// The ContentEncodings of a track whose frames are compressed with zlib.
pub(super) fn zlib_encodings() -> Element {
    let compression = Element::master(
        ids::CONTENT_COMPRESSION,
        vec![Element::uint(ids::CONTENT_COMP_ALGO, 0)],
    );
    let encoding = Element::master(
        ids::CONTENT_ENCODING,
        vec![
            Element::uint(ids::CONTENT_ENCODING_ORDER, 0),
            Element::uint(ids::CONTENT_ENCODING_SCOPE, 1),
            Element::uint(ids::CONTENT_ENCODING_TYPE, 0),
            compression,
        ],
    );
    Element::master(ids::CONTENT_ENCODINGS, vec![encoding])
}

/// A SeekHead for elements at the given offsets from the start of the Segment payload.
pub(super) fn seek_head(targets: impl IntoIterator<Item = (ElementId, u64)>) -> Element {
    let seeks = targets
        .into_iter()
        .map(|(id, position)| {
            let mut id_bytes = Vec::with_capacity(4);
            write_id(&mut id_bytes, id);
            Element::master(
                ids::SEEK,
                vec![
                    Element::binary(ids::SEEK_ID, id_bytes),
                    Element::uint(ids::SEEK_POSITION, position),
                ],
            )
        })
        .collect();
    Element::master(ids::SEEK_HEAD, seeks)
}

/// Appends a Void that takes `len` bytes in total, at least 2.
pub(super) fn write_void(out: &mut Vec<u8>, len: u64) {
    // The size field may have to be longer than the payload needs: no Void with a minimal size
    // field takes, for example, 129 bytes.
    let (width, payload) = (1..=8)
        .filter_map(|width| Some((width, len.checked_sub(1 + u64::from(width))?)))
        .find(|&(width, payload)| size_len(payload) <= width)
        .expect("a Void has at least 2 bytes");
    write_id(out, ids::VOID);
    write_size(out, payload, Some(width));
    out.resize(out.len() + payload as usize, 0);
}

/// Appends `element`, or a Void of `reserve` bytes when there is none yet. An element that is
/// shorter than the reserve gets the whole reserve.
pub(super) fn write_slot(
    out: &mut Vec<u8>,
    element: Option<&Element>,
    reserve: Option<u64>,
) -> Result<Option<Slot>, Error> {
    let pos = out.len() as u64;
    match (element, reserve) {
        (None, None) => return Ok(None),
        (None, Some(len)) if len < MIN_ELEMENT_LEN => {
            return Err(Error::Invalid(format!("cannot reserve {len} bytes")));
        }
        (None, Some(len)) => write_void(out, len),
        (Some(element), reserve) => match reserve.and_then(|len| fill(element, len)) {
            Some(bytes) => out.extend_from_slice(&bytes),
            None => encode(element, out),
        },
    }
    Ok(Some(Slot {
        pos,
        len: out.len() as u64 - pos,
        used: element.is_some(),
    }))
}

/// Encodes a master so that it takes `len` bytes together with a Void behind it; `None` when it
/// is too long. No Void takes a single byte, so the size field grows by one instead.
pub(super) fn fill(element: &Element, len: u64) -> Option<Vec<u8>> {
    let spare = len.checked_sub(encoded_len(element))?;
    let mut out = Vec::with_capacity(len as usize);
    if spare == 1 {
        let width = size_len(payload_len(element)) + 1;
        encode_with_size_width(element, width, &mut out);
    } else {
        encode(element, &mut out);
        if spare > 0 {
            write_void(&mut out, spare);
        }
    }
    Some(out)
}

/// Encodes a master so that it takes as many bytes as one whose payload was `old_payload_len`
/// bytes long; `None` when its own payload is longer. The difference becomes a Void inside the
/// element, or a longer size field when it is a single byte.
pub(super) fn encode_in_place_of(element: &Element, old_payload_len: u64) -> Option<Vec<u8>> {
    let payload_len = payload_len(element);
    let spare = old_payload_len.checked_sub(payload_len)?;
    let width = size_len(old_payload_len);
    let mut out = Vec::with_capacity(old_payload_len as usize + 12);
    write_id(&mut out, element.id);
    if spare == 1 {
        write_size(&mut out, payload_len, Some(width + 1));
    } else {
        write_size(&mut out, old_payload_len, Some(width));
    }
    for child in element.children() {
        encode(child, &mut out);
    }
    if spare >= MIN_ELEMENT_LEN {
        write_void(&mut out, spare);
    }
    Some(out)
}

/// The length of the encoded children of a master.
pub(super) fn payload_len(element: &Element) -> u64 {
    element.children().iter().map(encoded_len).sum()
}
