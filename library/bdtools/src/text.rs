//! Reading files and decoding text.

use std::borrow::Cow;
use std::path::Path;

use encoding_rs::{Encoding, UTF_8};

use crate::error::Error;

/// Reads a whole file; the error names it.
pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, Error> {
    std::fs::read(path).map_err(|err| {
        std::io::Error::new(err.kind(), format!("cannot read {}: {err}", path.display())).into()
    })
}

/// Decodes text. A byte order mark decides the character set, then the declaration of an XML
/// document, then `charset`; without any of them the text must be UTF-8.
pub fn decode<'a>(bytes: &'a [u8], charset: Option<&str>) -> Result<Cow<'a, str>, Error> {
    let (encoding, content) = match Encoding::for_bom(bytes) {
        Some((encoding, bom_len)) => (encoding, &bytes[bom_len..]),
        None => {
            let encoding = match declared_charset(bytes).or(charset) {
                // A declaration that was readable cannot be UTF-16, whatever it says.
                Some(label) => encoding_of(label)?.output_encoding(),
                None => UTF_8,
            };
            (encoding, bytes)
        }
    };
    encoding
        .decode_without_bom_handling_and_without_replacement(content)
        .ok_or_else(|| Error::Invalid(format!("the text is not valid {}", encoding.name())))
}

/// Finds a character set by one of its common names.
pub fn encoding_of(label: &str) -> Result<&'static Encoding, Error> {
    Encoding::for_label(label.as_bytes())
        .ok_or_else(|| Error::Invalid(format!("unknown character set '{label}'")))
}

/// The encoding in an XML declaration at the start of `bytes`.
fn declared_charset(bytes: &[u8]) -> Option<&str> {
    let declaration = bytes.trim_ascii_start().strip_prefix(b"<?xml")?;
    let end = declaration.iter().position(|&byte| byte == b'>')?;
    let declaration = str::from_utf8(&declaration[..end]).ok()?;
    let (_, value) = declaration.split_once("encoding")?;
    let value = value.trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let (label, _) = value[1..].split_once(quote)?;
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_character_set_comes_from_the_best_source() {
        let cases: [(&[u8], Option<&str>, &str); 7] = [
            ("é".as_bytes(), None, "é"),
            (b"\xEF\xBB\xBFa", Some("utf-16le"), "a"),
            (b"\xFF\xFEa\0", None, "a"),
            (b"\xFE\xFF\0a", Some("windows-1252"), "a"),
            (b"\xE9", Some("ISO-8859-1"), "é"),
            (b"\x82\xA0", Some("shift_jis"), "あ"),
            (
                b"<?xml version='1.0' encoding='iso-8859-1'?>\xE9",
                Some("shift_jis"),
                "<?xml version='1.0' encoding='iso-8859-1'?>é",
            ),
        ];
        for (bytes, charset, expected) in cases {
            assert_eq!(decode(bytes, charset).unwrap(), expected);
        }
        assert!(decode(b"\xE9", None).is_err());
        assert!(decode(b"a", Some("klingon")).is_err());
    }
}
