//! Builds small Matroska files byte by byte for the tests of the reader.

use crate::ebml::{Element, encode, write_id, write_size, write_unknown_size};
use crate::matroska::schema::{ElementId, ids};

/// Wraps a payload into an element, see [`known`] and [`unknown`].
pub type Wrap = fn(ElementId, &[u8]) -> Vec<u8>;

pub fn known(id: ElementId, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    write_id(&mut out, id);
    write_size(&mut out, payload.len() as u64, None);
    out.extend_from_slice(payload);
    out
}

pub fn unknown(id: ElementId, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    write_id(&mut out, id);
    write_unknown_size(&mut out, 8);
    out.extend_from_slice(payload);
    out
}

pub fn bytes(element: &Element) -> Vec<u8> {
    let mut out = Vec::new();
    encode(element, &mut out);
    out
}

pub fn ebml_header() -> Vec<u8> {
    bytes(&Element::master(
        ids::EBML,
        vec![Element::text(ids::DOC_TYPE, "matroska")],
    ))
}

/// A file with one Segment that has the given parts as its payload.
pub fn file(segment: Wrap, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = ebml_header();
    out.extend(segment(ids::SEGMENT, &parts.concat()));
    out
}

/// A SeekHead whose length does not depend on the positions.
pub fn seek_head(targets: &[(ElementId, usize)]) -> Vec<u8> {
    let seeks: Vec<Vec<u8>> = targets
        .iter()
        .map(|&(id, pos)| {
            let id = known(ids::SEEK_ID, &id.0.to_be_bytes());
            let pos = known(ids::SEEK_POSITION, &(pos as u64).to_be_bytes());
            known(ids::SEEK, &[id, pos].concat())
        })
        .collect();
    known(ids::SEEK_HEAD, &seeks.concat())
}
