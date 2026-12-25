//! Strings in the OSTA CS0 character set (UDF 2.1.1).
//!
//! The first byte tells how the characters are stored: 8 means one byte each
//! (Latin-1), 16 means UTF-16 big-endian. Malformed strings decode as empty.

/// Decodes a string whose length is known.
pub(super) fn decode_dchars(data: &[u8]) -> String {
    match data.split_first() {
        Some((8, characters)) => characters.iter().map(|&byte| char::from(byte)).collect(),
        Some((16, characters)) => {
            let (units, _) = characters.as_chunks();
            char::decode_utf16(units.iter().map(|&unit| u16::from_be_bytes(unit)))
                .map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        _ => String::new(),
    }
}

/// Decodes a field of fixed size whose last byte is the length of the string
/// (UDF 2.1.3).
pub(super) fn decode_dstring(field: &[u8]) -> String {
    field
        .split_last()
        .and_then(|(&length, characters)| characters.get(..usize::from(length)))
        .map_or_else(String::new, decode_dchars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_8_is_latin1() {
        assert_eq!(decode_dchars(&[8, b'B', b'D', b'M', b'V']), "BDMV");
        assert_eq!(decode_dchars(&[8, 0xE9]), "é");
    }

    #[test]
    fn compression_16_is_utf16_be() {
        assert_eq!(decode_dchars(&[16, 0x00, 0x41, 0x00, 0xE9]), "Aé");
        assert_eq!(decode_dchars(&[16, 0xD8, 0x3D, 0xDE, 0x00]), "😀");
        assert_eq!(decode_dchars(&[16, 0xD8, 0x3D]), "\u{FFFD}");
        // The odd last byte is dropped.
        assert_eq!(decode_dchars(&[16, 0x00, 0x41, 0x00]), "A");
    }

    #[test]
    fn empty_and_unknown_strings_are_empty() {
        assert_eq!(decode_dchars(&[]), "");
        assert_eq!(decode_dchars(&[8]), "");
        assert_eq!(decode_dchars(&[16]), "");
        assert_eq!(decode_dchars(&[0, b'x', b'y']), "");
        assert_eq!(decode_dchars(&[255, 1, 2, 3]), "");
    }

    #[test]
    fn dstring_uses_trailing_length_byte() {
        let mut field = *b"\x08PLAYLIST\0\0\x09";
        assert_eq!(decode_dstring(&field), "PLAYLIST");
        field[11] = 7;
        assert_eq!(decode_dstring(&field), "PLAYLI");
        assert_eq!(decode_dstring(&[8, b'X', b'Y', 0]), "");
    }

    #[test]
    fn dstring_length_must_leave_out_the_length_byte() {
        assert_eq!(decode_dstring(&[8, b'A', b'B', 3]), "AB");
        assert_eq!(decode_dstring(&[8, b'A', b'B', 4]), "");
        assert_eq!(decode_dstring(&[8, b'A', b'B', 200]), "");
        assert_eq!(decode_dstring(&[]), "");
    }
}
