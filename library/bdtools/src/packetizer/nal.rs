//! Writing of bit fields.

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

    #[test]
    fn bit_fields_are_replaced_in_place() {
        let mut data = [0xFF, 0, 0xFF];
        set_bits(&mut data, 6, 12, 0b0110_0000_0001);
        assert_eq!(data, [0b1111_1101, 0b1000_0000, 0b0111_1111]);
    }
}
