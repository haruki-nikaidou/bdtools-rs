//! NAL units, as in H.264, HEVC and VVC, and reading and writing of bit fields.
//!
//! A "byte stream" is the form of Annex B of the standards, with start codes between the units.

/// The NAL units of a byte stream, without start codes and without the zeros that may follow a
/// unit. Bytes in front of the first start code are left out.
pub(crate) fn units(data: &[u8]) -> Units<'_> {
    Units {
        rest: find_start_code(data).map(|pos| &data[pos + 3..]),
    }
}

/// See [`units`].
pub(crate) struct Units<'a> {
    /// What follows the last start code that was found.
    rest: Option<&'a [u8]>,
}

impl<'a> Iterator for Units<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(rest) = self.rest.take() {
            let unit = match find_start_code(rest) {
                Some(pos) => {
                    self.rest = Some(&rest[pos + 3..]);
                    &rest[..pos]
                }
                None => rest,
            };
            // A unit never ends with a zero, so these are padding or a part of the start code.
            let len = unit
                .iter()
                .rposition(|&byte| byte != 0)
                .map_or(0, |i| i + 1);
            if len > 0 {
                return Some(&unit[..len]);
            }
        }
        None
    }
}

/// The position of the first 00 00 01.
fn find_start_code(data: &[u8]) -> Option<usize> {
    let mut pos = 0;
    while let Some(&[first, second, third]) = data.get(pos..pos + 3) {
        match (first, second, third) {
            (0, 0, 1) => return Some(pos),
            (_, _, 0) => pos += 1,
            // No start code contains the third byte.
            _ => pos += 3,
        }
    }
    None
}

/// Turns a byte stream into units with a length field of 4 bytes and leaves out those that `keep`
/// refuses.
pub(super) fn to_length_prefixed(data: &[u8], keep: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    // A start code of 3 bytes becomes one byte longer.
    let mut out = Vec::with_capacity(data.len() + 16);
    for unit in units(data).filter(|unit| keep(unit)) {
        write_unit(&mut out, unit);
    }
    out
}

/// Appends a unit with a length field of 4 bytes.
pub(crate) fn write_unit(out: &mut Vec<u8>, unit: &[u8]) {
    let len = u32::try_from(unit.len()).expect("a packet is smaller than 4 GiB");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(unit);
}

/// Appends a unit with a length field of 2 bytes, as in configuration records. `None` when it is
/// too long.
pub(super) fn write_short_unit(out: &mut Vec<u8>, unit: &[u8]) -> Option<()> {
    out.extend_from_slice(&u16::try_from(unit.len()).ok()?.to_be_bytes());
    out.extend_from_slice(unit);
    Some(())
}

/// The payload of a unit without its emulation prevention bytes.
pub(super) fn unescape(unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for &byte in unit {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

/// The different units of a stream that belong into a configuration record.
#[derive(Default)]
pub(super) struct ParameterSets {
    units: Vec<Vec<u8>>,
}

impl ParameterSets {
    /// Adds the units of a byte stream that `wanted` accepts, unless they are already there.
    pub(super) fn collect(&mut self, data: &[u8], wanted: impl Fn(&[u8]) -> bool) {
        for unit in units(data).filter(|unit| wanted(unit)) {
            if !self.units.iter().any(|known| known == unit) {
                self.units.push(unit.to_vec());
            }
        }
    }

    pub(super) fn units(&self) -> impl Iterator<Item = &[u8]> + Clone {
        self.units.iter().map(Vec::as_slice)
    }
}

/// Reads bit fields, most significant bit first. Every function returns `None` at the end of the
/// data.
#[derive(Clone)]
pub(super) struct BitReader<'a> {
    data: &'a [u8],
    /// In bits.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// The position in bits.
    pub(super) fn position(&self) -> usize {
        self.pos
    }

    pub(super) fn flag(&mut self) -> Option<bool> {
        let byte = self.data.get(self.pos / 8)?;
        let bit = byte >> (7 - self.pos % 8) & 1;
        self.pos += 1;
        Some(bit == 1)
    }

    /// Reads a number of up to 64 bits.
    pub(super) fn bits(&mut self, count: u32) -> Option<u64> {
        let mut value = 0;
        for _ in 0..count {
            value = value << 1 | u64::from(self.flag()?);
        }
        Some(value)
    }

    /// Reads a number of up to 8 bits.
    pub(super) fn byte(&mut self, count: u32) -> Option<u8> {
        self.bits(count).and_then(|value| u8::try_from(value).ok())
    }

    pub(super) fn skip(&mut self, count: usize) -> Option<()> {
        let pos = self.pos.checked_add(count)?;
        if pos > self.data.len() * 8 {
            return None;
        }
        self.pos = pos;
        Some(())
    }

    /// Skips to the next byte boundary.
    pub(super) fn align(&mut self) {
        self.pos = self.pos.next_multiple_of(8);
    }

    /// Reads an unsigned number of up to 32 bits.
    pub(super) fn number(&mut self, count: u32) -> Option<i64> {
        self.bits(count).and_then(|value| value.try_into().ok())
    }

    /// Reads an unsigned Exp-Golomb number, `ue(v)`.
    pub(super) fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
        }
        if zeros > 32 {
            return None;
        }
        let value = (1_u64 << zeros) - 1 + self.bits(zeros)?;
        u32::try_from(value).ok()
    }

    /// Skips `count` Exp-Golomb numbers. Signed ones have the same length.
    pub(super) fn skip_ue(&mut self, count: usize) -> Option<()> {
        for _ in 0..count {
            self.ue()?;
        }
        Some(())
    }

    /// Reads a signed Exp-Golomb number.
    pub(super) fn se(&mut self) -> Option<i64> {
        let number = i64::from(self.ue()?);
        Some(if number % 2 == 0 {
            -number / 2
        } else {
            (number + 1) / 2
        })
    }
}

/// Replaces `count` bits from the bit position `pos` on. The caller has checked that they exist.
pub(super) fn set_bits(data: &mut [u8], pos: usize, count: usize, value: u64) {
    for i in 0..count {
        let bit = (value >> (count - 1 - i) & 1) as u8;
        let mask = 0x80 >> ((pos + i) % 8);
        let byte = &mut data[(pos + i) / 8];
        *byte = if bit == 1 {
            *byte | mask
        } else {
            *byte & !mask
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(data: &[u8]) -> Vec<&[u8]> {
        units(data).collect()
    }

    #[test]
    fn both_start_codes_separate_units() {
        let data = [
            9, 0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 0, 0, 1, 0x65, 0, 0, 3, 1, 0, 0,
        ];
        assert_eq!(
            split(&data),
            [&[0x67, 1][..], &[0x68, 2], &[0x65, 0, 0, 3, 1]]
        );
        assert_eq!(split(&[0, 0, 1, 0, 0, 1, 0, 0, 0, 1]), Vec::<&[u8]>::new());
        assert_eq!(split(&[1, 2, 3]), Vec::<&[u8]>::new());
    }

    #[test]
    fn a_start_code_is_found_at_every_offset() {
        for filler in [0xFF, 1] {
            for before in 0..7 {
                let mut data = vec![filler; before];
                data.extend_from_slice(&[0, 0, 1, 0x65]);
                assert_eq!(find_start_code(&data), Some(before));
                assert_eq!(find_start_code(&data[..before + 2]), None);
            }
        }
    }

    #[test]
    fn length_fields_replace_start_codes() {
        let data = [0, 0, 0, 1, 9, 0x10, 0, 0, 1, 0x65, 7, 8];
        let out = to_length_prefixed(&data, |unit| unit[0] != 9);
        assert_eq!(out, [0, 0, 0, 3, 0x65, 7, 8]);
    }

    #[test]
    fn emulation_prevention_bytes_are_removed() {
        assert_eq!(
            unescape(&[1, 0, 0, 3, 0, 0, 3, 1, 3, 0, 3]),
            [1, 0, 0, 0, 0, 1, 3, 0, 3]
        );
    }

    #[test]
    fn parameter_sets_are_kept_once() {
        let mut sets = ParameterSets::default();
        sets.collect(&[0, 0, 1, 7, 1, 0, 0, 1, 8, 1], |unit| unit[0] == 7);
        sets.collect(&[0, 0, 1, 7, 1, 0, 0, 1, 7, 2], |_| true);
        assert_eq!(sets.units().collect::<Vec<_>>(), [[7, 1], [7, 2]]);
    }

    #[test]
    fn bit_fields_are_read_in_order() {
        // 1, 010, 011, 00100, 00101, then 0s
        let data = [0b1010_0110, 0b0100_0010, 0b1000_0000];
        let mut reader = BitReader::new(&data);
        let numbers = [0; 5].map(|_| reader.ue().unwrap());
        assert_eq!(numbers, [0, 1, 2, 3, 4]);
        assert_eq!(reader.position(), 17);
        assert_eq!(reader.ue(), None);

        let mut reader = BitReader::new(&data);
        assert_eq!(reader.bits(12), Some(0b1010_0110_0100));
        reader.align();
        assert_eq!(reader.byte(8), Some(0x80));
        assert_eq!(reader.flag(), None);
        assert_eq!(reader.skip(1), None);
    }

    #[test]
    fn bit_fields_are_replaced_in_place() {
        let mut data = [0xFF, 0, 0xFF];
        set_bits(&mut data, 6, 12, 0b0110_0000_0001);
        assert_eq!(data, [0b1111_1101, 0b1000_0000, 0b0111_1111]);
    }
}
