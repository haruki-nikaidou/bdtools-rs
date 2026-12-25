//! Element IDs and sizes, the two kinds of variable-length integers.
//!
//! Error positions of the readers count from the first byte they read.

use std::io::{ErrorKind, Read};

use crate::error::Error;
use crate::matroska::schema::ElementId;

/// The largest size an element can have; 2^56 - 1 is the reserved pattern "unknown".
const MAX_SIZE: u64 = (1 << 56) - 2;

/// An element header as it is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub id: ElementId,
    /// Bytes of the ID and the size field together.
    pub len: u8,
    /// `None` for an unknown size.
    pub size: Option<u64>,
}

/// Reads the ID and the size of an element; `None` at the end of the input.
pub(crate) fn read_header(r: &mut impl Read) -> Result<Option<Header>, Error> {
    let Some((id, id_len)) = read_id(r)? else {
        return Ok(None);
    };
    let (size, size_len) = read_size(r).map_err(|err| err.offset_by(id_len.into()))?;
    Ok(Some(Header {
        id,
        len: id_len + size_len,
        size,
    }))
}

/// Reads an element ID and returns it with its length (1 to 4 bytes); `None` when the input ends
/// before the first byte.
pub fn read_id(r: &mut impl Read) -> Result<Option<(ElementId, u8)>, Error> {
    let mut first = [0];
    match r.read_exact(&mut first) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let len = vint_len(first[0]);
    if len > 4 {
        return Err(invalid(format!(
            "0x{:02X} does not start an element ID",
            first[0]
        )));
    }
    let raw = read_rest(r, first[0], len)?;
    if value_bits(raw, len) == max_value(len) {
        return Err(invalid(format!("0x{raw:X} is a reserved element ID")));
    }
    let id = u32::try_from(raw).expect("an ID of at most 4 bytes");
    Ok(Some((ElementId(id), len)))
}

/// Reads an element size and returns it with the length of the field (1 to 8 bytes); the size is
/// `None` when it is unknown.
pub fn read_size(r: &mut impl Read) -> Result<(Option<u64>, u8), Error> {
    let mut first = [0];
    r.read_exact(&mut first).map_err(truncated)?;
    let len = vint_len(first[0]);
    if len > 8 {
        return Err(invalid("0x00 does not start an element size".to_owned()));
    }
    let value = value_bits(read_rest(r, first[0], len)?, len);
    Ok(((value != max_value(len)).then_some(value), len))
}

/// Appends an element ID.
pub fn write_id(out: &mut Vec<u8>, id: ElementId) {
    let bytes = id.0.to_be_bytes();
    out.extend_from_slice(&bytes[4 - usize::from(id_len(id))..]);
}

/// The number of bytes of an ID.
pub(super) fn id_len(id: ElementId) -> u8 {
    match id.0 {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    }
}

/// The length of the shortest size field that can hold `value`.
///
/// # Panics
///
/// Panics when `value` is above 2^56 - 2, the largest element size.
pub fn size_len(value: u64) -> u8 {
    assert!(
        value <= MAX_SIZE,
        "{value} is too large for an element size"
    );
    // The pattern of all ones is reserved, so 2^(7n) - 1 needs n + 1 bytes.
    let bits = 64 - (value + 1).leading_zeros();
    bits.div_ceil(7).max(1) as u8
}

/// Appends an element size in a field of `width` bytes, or in the shortest one.
///
/// # Panics
///
/// Panics when `value` does not fit into the field.
pub fn write_size(out: &mut Vec<u8>, value: u64, width: Option<u8>) {
    let shortest = size_len(value);
    let width = width.unwrap_or(shortest);
    assert!(
        (shortest..=8).contains(&width),
        "{value} does not fit into a size field of {width} bytes"
    );
    write_vint(out, value, width);
}

/// Appends a size field of `width` bytes (1 to 8) that says "unknown".
pub fn write_unknown_size(out: &mut Vec<u8>, width: u8) {
    assert!((1..=8).contains(&width), "invalid size field width {width}");
    write_vint(out, max_value(width), width);
}

fn write_vint(out: &mut Vec<u8>, value: u64, width: u8) {
    let bytes = (value | 1 << (7 * width)).to_be_bytes();
    out.extend_from_slice(&bytes[8 - usize::from(width)..]);
}

/// The length a vint announces with its first byte; 9 when that byte is 0.
fn vint_len(first: u8) -> u8 {
    first.leading_zeros() as u8 + 1
}

/// The value with all value bits set.
fn max_value(len: u8) -> u64 {
    (1 << (7 * len)) - 1
}

fn value_bits(raw: u64, len: u8) -> u64 {
    raw & max_value(len)
}

/// Reads the bytes after `first` and returns the whole vint, marker bit included.
fn read_rest(r: &mut impl Read, first: u8, len: u8) -> Result<u64, Error> {
    let mut bytes = [0; 8];
    let start = 8 - usize::from(len);
    bytes[start] = first;
    r.read_exact(&mut bytes[start + 1..]).map_err(truncated)?;
    Ok(u64::from_be_bytes(bytes))
}

fn truncated(err: std::io::Error) -> Error {
    match err.kind() {
        ErrorKind::UnexpectedEof => invalid("the data ends inside an element header".to_owned()),
        _ => err.into(),
    }
}

fn invalid(msg: String) -> Error {
    Error::Ebml { pos: 0, msg }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size_bytes(value: u64, width: Option<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        write_size(&mut out, value, width);
        out
    }

    #[test]
    fn sizes_round_trip_at_every_width() {
        for width in 1..=8u8 {
            // The largest value of the width, then the reserved pattern, which moves on to the
            // next width.
            let largest = (1u64 << (7 * width)) - 2;
            assert_eq!(size_len(largest), width);
            if width < 8 {
                assert_eq!(size_len(largest + 1), width + 1);
            }
            for value in [0, 1, largest / 2, largest] {
                let bytes = size_bytes(value, Some(width));
                assert_eq!(bytes.len(), usize::from(width));
                assert_eq!(
                    read_size(&mut bytes.as_slice()).unwrap(),
                    (Some(value), width)
                );
            }
        }
    }

    #[test]
    fn known_size_encodings_match_the_specification() {
        assert_eq!(size_bytes(2, None), [0x82]);
        assert_eq!(size_bytes(2, Some(2)), [0x40, 0x02]);
        assert_eq!(size_bytes(126, None), [0xFE]);
        assert_eq!(size_bytes(127, None), [0x40, 0x7F]);
        assert_eq!(size_bytes(1, Some(8)), [0x01, 0, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn unknown_sizes_round_trip_at_every_width() {
        for width in 1..=8 {
            let mut bytes = Vec::new();
            write_unknown_size(&mut bytes, width);
            assert_eq!(bytes.len(), usize::from(width));
            assert_eq!(read_size(&mut bytes.as_slice()).unwrap(), (None, width));
        }
    }

    #[test]
    fn ids_round_trip_at_every_width() {
        for (id, len) in [(0x80, 1), (0x4DBB, 2), (0x2A_D7B1, 3), (0x1853_8067, 4)] {
            let mut bytes = Vec::new();
            write_id(&mut bytes, ElementId(id));
            assert_eq!(
                read_id(&mut bytes.as_slice()).unwrap(),
                Some((ElementId(id), len))
            );
        }
    }

    #[test]
    fn invalid_headers_are_rejected() {
        assert!(read_id(&mut [].as_slice()).unwrap().is_none());
        // Five-byte ID, reserved IDs, truncated ID.
        for bytes in [
            &[0x08, 1, 2, 3, 4][..],
            &[0xFF],
            &[0x7F, 0xFF],
            &[0x1A, 0x45],
        ] {
            assert!(read_id(&mut &*bytes).is_err(), "{bytes:02X?}");
        }
        for bytes in [&[][..], &[0x00, 1], &[0x40]] {
            assert!(read_size(&mut &*bytes).is_err(), "{bytes:02X?}");
        }
    }

    #[test]
    fn header_errors_point_at_the_size_field() {
        let err = read_header(&mut [0x4D, 0xBB, 0x00].as_slice()).unwrap_err();
        assert!(matches!(err, Error::Ebml { pos: 2, .. }), "{err}");
    }
}
