//! Bounds-checked reads of fixed-layout fields.
//!
//! The `read_*` functions return `None` when any byte of the field lies outside
//! the buffer. The short-named functions below them report the same condition as
//! [`BdError::UnexpectedEof`], for parsers that abort on truncated files.
//! BDMV structures are big-endian; the little-endian readers serve UDF.

use crate::error::BdError;

fn array_at<const N: usize>(buf: &[u8], offset: usize) -> Option<[u8; N]> {
    buf.get(offset..)?.first_chunk().copied()
}

/// Reads one byte.
#[must_use]
pub fn read_u8(buf: &[u8], offset: usize) -> Option<u8> {
    buf.get(offset).copied()
}

/// Reads a big-endian `u16`.
#[must_use]
pub fn read_u16_be(buf: &[u8], offset: usize) -> Option<u16> {
    array_at(buf, offset).map(u16::from_be_bytes)
}

/// Reads a big-endian 24-bit value.
#[must_use]
pub fn read_u24_be(buf: &[u8], offset: usize) -> Option<u32> {
    let [high, middle, low] = array_at(buf, offset)?;
    Some(u32::from_be_bytes([0, high, middle, low]))
}

/// Reads a big-endian `u32`.
#[must_use]
pub fn read_u32_be(buf: &[u8], offset: usize) -> Option<u32> {
    array_at(buf, offset).map(u32::from_be_bytes)
}

/// Reads a big-endian `u64`.
#[must_use]
pub fn read_u64_be(buf: &[u8], offset: usize) -> Option<u64> {
    array_at(buf, offset).map(u64::from_be_bytes)
}

/// Reads a big-endian unsigned integer of `width` bytes; a width outside
/// `1..=8` gives `None`.
#[must_use]
pub fn read_uint_be(buf: &[u8], offset: usize, width: usize) -> Option<u64> {
    if !(1..=8).contains(&width) {
        return None;
    }
    let field = buf.get(offset..offset.checked_add(width)?)?;
    Some(
        field
            .iter()
            .fold(0, |value, &byte| value << 8 | u64::from(byte)),
    )
}

/// Reads a little-endian `u16`.
#[must_use]
pub fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    array_at(buf, offset).map(u16::from_le_bytes)
}

/// Reads a little-endian `u32`.
#[must_use]
pub fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    array_at(buf, offset).map(u32::from_le_bytes)
}

/// Reads a little-endian `u64`.
#[must_use]
pub fn read_u64_le(buf: &[u8], offset: usize) -> Option<u64> {
    array_at(buf, offset).map(u64::from_le_bytes)
}

/// Reads `count` ASCII bytes. NUL and control characters are kept; every byte
/// from `0x80` up becomes `?`.
#[must_use]
pub fn read_ascii(buf: &[u8], offset: usize, count: usize) -> Option<String> {
    let field = buf.get(offset..offset.checked_add(count)?)?;
    let decode = |&byte: &u8| {
        if byte.is_ascii() {
            char::from(byte)
        } else {
            '?'
        }
    };
    Some(field.iter().map(decode).collect())
}

/// [`read_u8`], failing with [`BdError::UnexpectedEof`].
pub fn byte(buf: &[u8], offset: usize) -> Result<u8, BdError> {
    read_u8(buf, offset).ok_or(BdError::UnexpectedEof)
}

/// [`read_u16_be`], failing with [`BdError::UnexpectedEof`].
pub fn u16_be(buf: &[u8], offset: usize) -> Result<u16, BdError> {
    read_u16_be(buf, offset).ok_or(BdError::UnexpectedEof)
}

/// [`read_u32_be`], failing with [`BdError::UnexpectedEof`].
pub fn u32_be(buf: &[u8], offset: usize) -> Result<u32, BdError> {
    read_u32_be(buf, offset).ok_or(BdError::UnexpectedEof)
}

/// Reads a big-endian `u32` that is itself an offset or a length. A value that
/// does not fit `usize` saturates, so that using it fails as out of bounds.
pub fn u32_off(buf: &[u8], offset: usize) -> Result<usize, BdError> {
    u32_be(buf, offset).map(|value| usize::try_from(value).unwrap_or(usize::MAX))
}

/// [`read_ascii`], failing with [`BdError::UnexpectedEof`].
pub fn ascii(buf: &[u8], offset: usize, count: usize) -> Result<String, BdError> {
    read_ascii(buf, offset, count).ok_or(BdError::UnexpectedEof)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_u8_reads_single_byte() {
        let buf = [0x12, 0x34];
        assert_eq!(read_u8(&buf, 0), Some(0x12));
        assert_eq!(read_u8(&buf, 1), Some(0x34));
        assert_eq!(read_u8(&buf, 2), None);
        assert_eq!(read_u8(&buf, usize::MAX), None);
    }

    #[test]
    fn read_u16_be_reads_big_endian() {
        let buf = [0x12, 0x34, 0x56];
        assert_eq!(read_u16_be(&buf, 0), Some(0x1234));
        assert_eq!(read_u16_be(&buf, 1), Some(0x3456));
    }

    #[test]
    fn read_u16_be_out_of_bounds_is_none() {
        let buf = [0x12];
        assert_eq!(read_u16_be(&buf, 0), None);
        assert_eq!(read_u16_be(&buf, 5), None);
        assert_eq!(read_u16_be(&buf, usize::MAX), None);
    }

    #[test]
    fn read_u24_be_reads_big_endian() {
        let buf = [0x12, 0x34, 0x56, 0x78];
        assert_eq!(read_u24_be(&buf, 0), Some(0x0012_3456));
        assert_eq!(read_u24_be(&buf, 1), Some(0x0034_5678));
    }

    #[test]
    fn read_u24_be_out_of_bounds_is_none() {
        let buf = [0x12, 0x34];
        assert_eq!(read_u24_be(&buf, 0), None);
        assert_eq!(read_u24_be(&buf, usize::MAX), None);
    }

    #[test]
    fn read_u32_be_reads_big_endian() {
        let buf = [0xDE, 0xAD, 0xBE, 0xEF, 0x00];
        assert_eq!(read_u32_be(&buf, 0), Some(0xDEAD_BEEF));
        assert_eq!(read_u32_be(&buf, 1), Some(0xADBE_EF00));
    }

    #[test]
    fn read_u32_be_out_of_bounds_is_none() {
        let buf = [0x00, 0x11, 0x22];
        assert_eq!(read_u32_be(&buf, 0), None);
        assert_eq!(read_u32_be(&buf, usize::MAX), None);
    }

    #[test]
    fn read_u64_be_reads_big_endian() {
        let buf = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x00];
        assert_eq!(read_u64_be(&buf, 0), Some(0x0123_4567_89AB_CDEF));
        assert_eq!(read_u64_be(&buf, 1), Some(0x2345_6789_ABCD_EF00));
    }

    #[test]
    fn read_u64_be_out_of_bounds_is_none() {
        let buf = [0x00; 7];
        assert_eq!(read_u64_be(&buf, 0), None);
        assert_eq!(read_u64_be(&buf, usize::MAX), None);
    }

    #[test]
    fn read_uint_be_reads_each_width() {
        let buf = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
        assert_eq!(read_uint_be(&buf, 0, 1), Some(0x11));
        assert_eq!(read_uint_be(&buf, 0, 2), Some(0x1122));
        assert_eq!(read_uint_be(&buf, 0, 3), Some(0x0011_2233));
        assert_eq!(read_uint_be(&buf, 0, 4), Some(0x1122_3344));
        assert_eq!(read_uint_be(&buf, 0, 8), Some(0x1122_3344_5566_7788));
    }

    #[test]
    fn read_uint_be_rejects_zero_and_overwide_widths() {
        let buf = [0x11; 16];
        assert_eq!(read_uint_be(&buf, 0, 0), None);
        assert_eq!(read_uint_be(&buf, 0, 9), None);
    }

    #[test]
    fn read_uint_be_out_of_bounds_is_none() {
        let buf = [0x11, 0x22];
        assert_eq!(read_uint_be(&buf, 0, 3), None);
        assert_eq!(read_uint_be(&buf, usize::MAX, 1), None);
    }

    #[test]
    fn little_endian_readers_reverse_the_bytes() {
        let buf = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];
        assert_eq!(read_u16_le(&buf, 1), Some(0x4523));
        assert_eq!(read_u32_le(&buf, 1), Some(0x8967_4523));
        assert_eq!(read_u64_le(&buf, 0), Some(0xEFCD_AB89_6745_2301));
        assert_eq!(read_u16_le(&buf, 7), None);
        assert_eq!(read_u32_le(&buf, 5), None);
        assert_eq!(read_u64_le(&buf, 1), None);
    }

    #[test]
    fn read_ascii_reads_magic_at_any_offset() {
        assert_eq!(
            read_ascii(b"INDX0300\x00\x00", 0, 8).as_deref(),
            Some("INDX0300")
        );
        assert_eq!(
            read_ascii(b"....MPLS0100", 4, 8).as_deref(),
            Some("MPLS0100")
        );
    }

    #[test]
    fn read_ascii_replaces_non_ascii_with_question_mark() {
        let buf = [b'A', 0x80, 0xFF, b'Z'];
        assert_eq!(read_ascii(&buf, 0, 4).as_deref(), Some("A??Z"));
    }

    #[test]
    fn read_ascii_zero_count_is_empty() {
        assert_eq!(read_ascii(b"AB", 0, 0).as_deref(), Some(""));
    }

    #[test]
    fn read_ascii_out_of_bounds_is_none() {
        assert_eq!(read_ascii(b"AB", 0, 3), None);
        assert_eq!(read_ascii(b"AB", usize::MAX, 1), None);
    }

    #[test]
    fn fallible_forms_read_in_bounds_values() {
        let buf = [0x12, 0x34, 0x56, 0x78, b'e', b'n', b'g'];
        assert_eq!(byte(&buf, 0).unwrap(), 0x12);
        assert_eq!(u16_be(&buf, 0).unwrap(), 0x1234);
        assert_eq!(u32_be(&buf, 0).unwrap(), 0x1234_5678);
        assert_eq!(u32_off(&buf, 0).unwrap(), 0x1234_5678);
        assert_eq!(ascii(&buf, 4, 3).unwrap(), "eng");
    }

    #[test]
    fn fallible_forms_map_short_reads_to_eof() {
        let buf = [0x12, 0x34];
        assert!(matches!(byte(&buf, 2), Err(BdError::UnexpectedEof)));
        assert!(matches!(u16_be(&buf, 1), Err(BdError::UnexpectedEof)));
        assert!(matches!(u32_be(&buf, 0), Err(BdError::UnexpectedEof)));
        assert!(matches!(u32_off(&buf, 0), Err(BdError::UnexpectedEof)));
        assert!(matches!(ascii(&buf, 1, 3), Err(BdError::UnexpectedEof)));
    }
}
