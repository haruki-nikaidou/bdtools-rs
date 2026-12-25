//! Bit reader over the collected payload of one elementary stream.
//!
//! [`BitBuffer`] stores the bytes the demuxer appends and hands them to the codec
//! scanners most significant bit first. Reads never fail; what they return
//! outside the stored content is part of the contract, because scanners run on
//! truncated access units and their results reach the report:
//!
//! - The buffer models a zero-filled stream of 5 MiB. A byte past the stored
//!   content reads as `0x00`, one at or past the end of the stream as `0xFF`.
//! - `read_bits2`, `read_bits4` and `read_bits8` load a window of 2, 4 or 8 bytes
//!   that starts at the current *byte*. Bits past that window are zero even when
//!   the stream has more data, so a full-width read from an unaligned position
//!   loses its last bits.
//! - `read_bool` at exactly the end of the content returns `false` and consumes
//!   nothing.
//!
//! The `strip_emulation` parameter of the reads removes H.264/H.265 emulation
//! prevention: a `0x03` that follows two zero bytes is dropped. When a window
//! load drops such a byte the cursor moves past it, even if the bits asked for
//! ended before it.

/// Size in bytes of the modelled stream, and the most content that is stored.
const CAPACITY: usize = 5 * 1024 * 1024;

/// Reference point of [`BitBuffer::seek`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekOrigin {
    /// The first byte.
    Begin,
    /// The current byte.
    Current,
    /// The end of the 5 MiB stream, not of the stored content.
    End,
}

/// A growing byte buffer with a bit cursor.
#[derive(Debug, Default)]
pub struct BitBuffer {
    content: Vec<u8>,
    /// Current byte; may lie past the content.
    position: usize,
    /// Bits already consumed of the current byte, `0..=7`.
    bit_offset: u8,
    transfer_length: usize,
}

impl BitBuffer {
    /// Creates an empty buffer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `length` bytes of `source` from `offset` on.
    ///
    /// Content beyond 5 MiB is dropped, and a source that is too short adds
    /// nothing. The transfer length grows by `length` in every case.
    pub fn add(&mut self, source: &[u8], offset: usize, length: usize) {
        self.add_transfer_length(length);
        let stored = length.min(CAPACITY - self.content.len());
        if let Some(bytes) = source.get(offset..offset.saturating_add(stored)) {
            self.content.extend_from_slice(bytes);
        }
    }

    /// Counts `length` transferred bytes without storing any.
    pub fn add_transfer_length(&mut self, length: usize) {
        self.transfer_length = self.transfer_length.wrapping_add(length);
    }

    /// Bytes transferred since the last [`reset`](Self::reset), stored or not.
    #[must_use]
    pub fn transfer_length(&self) -> usize {
        self.transfer_length
    }

    /// The stored bytes.
    #[must_use]
    pub fn content(&self) -> &[u8] {
        &self.content
    }

    /// Number of stored bytes.
    #[must_use]
    pub fn length(&self) -> usize {
        self.content.len()
    }

    /// Drops the content and the transfer length. The cursor stays where it is;
    /// [`begin_read`](Self::begin_read) rewinds it.
    pub fn reset(&mut self) {
        self.content.clear();
        self.transfer_length = 0;
    }

    /// Moves the cursor to the first bit.
    pub fn begin_read(&mut self) {
        self.position = 0;
        self.bit_offset = 0;
    }

    /// Index of the current byte.
    #[must_use]
    pub fn position(&self) -> usize {
        self.position
    }

    /// Moves the byte cursor, stopping at zero; the bit offset within the byte is
    /// kept.
    pub fn seek(&mut self, offset: i64, origin: SeekOrigin) {
        let base = match origin {
            SeekOrigin::Begin => 0,
            SeekOrigin::Current => to_i64(self.position),
            SeekOrigin::End => to_i64(CAPACITY),
        };
        self.position = usize::try_from(base.saturating_add(offset)).unwrap_or(0);
    }

    /// Whole bytes from the current byte to the end of the content; negative when
    /// the cursor is past it.
    #[must_use]
    pub fn remaining_bytes(&self) -> i64 {
        to_i64(self.content.len()) - to_i64(self.position)
    }

    /// Bits from the cursor to the end of the content; negative when the cursor
    /// is past it.
    #[must_use]
    pub fn remaining_bits(&self) -> i64 {
        self.remaining_bytes()
            .saturating_mul(8)
            .saturating_sub(i64::from(self.bit_offset))
    }

    /// Reads the current byte and moves to the next one, ignoring the bit offset.
    #[must_use]
    pub fn read_byte(&mut self, strip_emulation: bool) -> u8 {
        self.next_byte(strip_emulation).0
    }

    /// Reads `count` whole bytes, ignoring the bit offset.
    ///
    /// `None`, with the cursor unmoved, unless at least one more byte of content
    /// follows them: a read that ends exactly at the end of the content fails.
    #[must_use]
    pub fn read_bytes(&mut self, count: usize) -> Option<&[u8]> {
        let start = self.position;
        let end = start.checked_add(count)?;
        if end >= self.content.len() {
            return None;
        }
        self.position = end;
        Some(&self.content[start..end])
    }

    /// Reads one bit.
    #[must_use]
    pub fn read_bool(&mut self, strip_emulation: bool) -> bool {
        let start = self.position;
        if start == self.content.len() {
            return false;
        }
        let (byte, removed) = self.next_byte(strip_emulation);
        let bit = byte >> (7 - self.bit_offset) & 1;
        self.advance(start, 1, removed);
        bit == 1
    }

    /// Reads `count` bits from a 2-byte window, keeping the last 16 of them.
    #[must_use]
    pub fn read_bits2(&mut self, count: usize, strip_emulation: bool) -> u16 {
        let start = self.position;
        let mut window = [0; 8];
        let removed = self.load(start, &mut window[..2], strip_emulation);
        self.take(start, window, count, removed) as u16
    }

    /// Reads `count` bits from a 4-byte window, keeping the last 32 of them.
    #[must_use]
    pub fn read_bits4(&mut self, count: usize, strip_emulation: bool) -> u32 {
        let start = self.position;
        let mut window = [0; 8];
        let removed = self.load(start, &mut window[..4], strip_emulation);
        self.take(start, window, count, removed) as u32
    }

    /// Reads `count` bits from an 8-byte window, keeping the last 64 of them.
    #[must_use]
    pub fn read_bits8(&mut self, count: usize, strip_emulation: bool) -> u64 {
        let start = self.position;
        let mut window = [0; 8];
        let (high, low) = window.split_at_mut(4);
        let removed =
            self.load(start, high, strip_emulation) + self.load(start, low, strip_emulation);
        self.take(start, window, count, removed)
    }

    /// Moves forward by `count` bits.
    pub fn skip_bits(&mut self, count: usize, strip_emulation: bool) {
        // Stepping in 16-bit reads decides which emulation bytes are dropped.
        let mut left = count;
        while left > 0 {
            let step = left.min(16);
            let _ = self.read_bits2(step, strip_emulation);
            left -= step;
        }
    }

    /// Moves to the start of the next byte unless already at the start of one.
    pub fn align_to_byte(&mut self) {
        if self.bit_offset > 0 {
            self.skip_bits(usize::from(8 - self.bit_offset), false);
        }
    }

    /// Moves back to the first bit of the current byte.
    pub fn reset_bit_offset(&mut self) {
        self.bit_offset = 0;
    }

    /// Moves by `count` whole bytes, keeping the bit offset. Emulation bytes are
    /// dropped only when moving forward; moving backward stops at zero.
    pub fn skip_bytes(&mut self, count: i32, strip_emulation: bool) {
        let mut left = i64::from(count);
        // The zero fill past the content holds nothing to strip, so a huge
        // declared size costs no more than the content is long.
        while strip_emulation && left > 0 && self.position < self.content.len() {
            let _ = self.next_byte(true);
            left -= 1;
        }
        self.seek(left, SeekOrigin::Current);
    }

    /// Reads bytes until the last four equal `sync`, leaving the cursor behind
    /// them. Gives up after as many bytes as the content holds.
    #[must_use]
    pub fn find_sync32(&mut self, sync: u32) -> bool {
        let mut last_four = 0_u32;
        for _ in 0..self.content.len() {
            last_four = last_four << 8 | u32::from(self.read_byte(false));
            if last_four == sync {
                return true;
            }
        }
        false
    }

    /// Reads an unsigned Exp-Golomb code, `ue(v)`.
    #[must_use]
    pub fn read_exp(&mut self, strip_emulation: bool) -> u32 {
        let zeros = self.leading_zeros(strip_emulation);
        let suffix = self.read_bits4(usize::from(zeros), strip_emulation);
        1_u32
            .wrapping_shl(u32::from(zeros))
            .wrapping_sub(1)
            .wrapping_add(suffix)
    }

    /// Skips `count` Exp-Golomb codes.
    pub fn skip_exp(&mut self, count: usize, strip_emulation: bool) {
        for _ in 0..count {
            let zeros = self.leading_zeros(strip_emulation);
            self.skip_bits(usize::from(zeros), strip_emulation);
        }
    }

    /// Consumes zero bits up to and including the next one bit, or to the end of
    /// the content, and returns their number modulo 256.
    fn leading_zeros(&mut self, strip_emulation: bool) -> u8 {
        let mut zeros = 0_u8;
        while self.remaining_bits() > 0 && !self.read_bool(strip_emulation) {
            zeros = zeros.wrapping_add(1);
        }
        zeros
    }

    /// The byte at `index` of the modelled stream.
    fn byte_at(&self, index: usize) -> u8 {
        match self.content.get(index) {
            Some(&byte) => byte,
            None if index < CAPACITY => 0x00,
            None => 0xFF,
        }
    }

    /// Reads the current byte and moves past it. The second value is the number
    /// of emulation bytes dropped in front of it, 0 or 1.
    fn next_byte(&mut self, strip_emulation: bool) -> (u8, usize) {
        let index = self.position;
        let byte = self.byte_at(index);
        let is_emulation = strip_emulation
            && byte == 0x03
            && index >= 2
            && self.byte_at(index - 2) == 0
            && self.byte_at(index - 1) == 0;
        let removed = usize::from(is_emulation);
        self.position = index.saturating_add(1 + removed);
        if is_emulation {
            (self.byte_at(index + 1), removed)
        } else {
            (byte, removed)
        }
    }

    /// Fills `window` from the current byte on and returns the number of dropped
    /// emulation bytes. The slots are matched against the content from `start`,
    /// which is not the current byte in the second half of an 8-byte window or
    /// after a dropped byte; slots past the content stay as they are.
    fn load(&mut self, start: usize, window: &mut [u8], strip_emulation: bool) -> usize {
        let available = self.content.len().saturating_sub(start);
        let mut removed = 0;
        for slot in window.iter_mut().take(available) {
            let (byte, dropped) = self.next_byte(strip_emulation);
            *slot = byte;
            removed += dropped;
        }
        removed
    }

    /// Extracts `count` bits at the bit offset from a window loaded at `start`
    /// and moves the cursor behind them.
    fn take(&mut self, start: usize, window: [u8; 8], count: usize, removed: usize) -> u64 {
        let aligned = u64::from_be_bytes(window) << self.bit_offset;
        let value = match count {
            0 => 0,
            1..=64 => aligned >> (64 - count),
            65..=127 => aligned << (count - 64),
            _ => 0,
        };
        self.advance(start, count, removed);
        value
    }

    /// Places the cursor `count` bits and `removed` bytes after the current bit
    /// of byte `start`.
    fn advance(&mut self, start: usize, count: usize, removed: usize) {
        let bits = count.saturating_add(usize::from(self.bit_offset));
        self.position = start.saturating_add(bits / 8).saturating_add(removed);
        self.bit_offset = (bits % 8) as u8;
    }
}

fn to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Builders for the bit-level inputs of scanner tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::BitBuffer;

    /// A buffer that holds `data`, ready to be read.
    pub(crate) fn buf(data: &[u8]) -> BitBuffer {
        let mut buffer = BitBuffer::new();
        buffer.add(data, 0, data.len());
        buffer
    }

    /// Packs `(value, bit width)` fields most significant bit first; the last
    /// byte is padded with zero bits, and so is a field wider than 64 bits.
    pub(crate) fn pack(fields: &[(u64, u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut used = 0;
        for &(value, width) in fields {
            for shift in (0..width).rev() {
                if used % 8 == 0 {
                    bytes.push(0);
                }
                let bit = (value.checked_shr(shift).unwrap_or(0) & 1) as u8;
                *bytes.last_mut().expect("a byte was pushed") |= bit << (7 - used % 8);
                used += 1;
            }
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{buf, pack};
    use super::*;

    #[test]
    fn pack_handles_aligned_and_partial_inputs() {
        assert_eq!(pack(&[(0xABCD, 16)]), [0xAB, 0xCD]);
        assert_eq!(pack(&[(0xABC, 12)]), [0xAB, 0xC0]);
        assert_eq!(pack(&[(0b101, 3), (0b01100, 5), (1, 1)]), [0xAC, 0x80]);
    }

    #[test]
    fn new_is_empty() {
        let b = BitBuffer::new();
        assert_eq!(b.length(), 0);
        assert_eq!(b.position(), 0);
        assert_eq!(b.transfer_length(), 0);
        assert_eq!(b.remaining_bits(), 0);
        assert_eq!(b.remaining_bytes(), 0);
    }

    #[test]
    fn add_appends_and_tracks_transfer_length() {
        let mut b = BitBuffer::new();
        b.add(&[0x01, 0x02, 0x03], 0, 3);
        assert_eq!(b.length(), 3);
        assert_eq!(b.transfer_length(), 3);
        b.add(&[0x04, 0x05], 0, 2);
        assert_eq!(b.length(), 5);
        assert_eq!(b.transfer_length(), 5);
    }

    #[test]
    fn add_transfer_length_bumps_count_without_content() {
        let mut b = buf(&[0x01, 0x02]);
        b.add_transfer_length(100);
        assert_eq!(b.length(), 2);
        assert_eq!(b.transfer_length(), 102);
        b.add_transfer_length(0);
        assert_eq!(b.transfer_length(), 102);
    }

    #[test]
    fn content_exposes_stored_bytes() {
        let mut b = BitBuffer::new();
        assert!(b.content().is_empty());
        b.add(&[0xDE, 0xAD, 0xBE, 0xEF], 1, 2);
        assert_eq!(b.content(), [0xAD, 0xBE]);
        b.add_transfer_length(50);
        assert_eq!(b.content(), [0xAD, 0xBE]);
        b.reset();
        assert!(b.content().is_empty());
    }

    #[test]
    fn add_zero_length_is_noop() {
        let mut b = BitBuffer::new();
        b.add(&[], 0, 0);
        b.add(&[0xAB, 0xCD], 0, 0);
        assert_eq!(b.length(), 0);
        assert_eq!(b.transfer_length(), 0);
    }

    #[test]
    fn add_short_source_stores_nothing_but_counts_transfer() {
        let mut b = BitBuffer::new();
        b.add(&[0x01, 0x02], 0, 5);
        assert_eq!(b.length(), 0);
        assert_eq!(b.transfer_length(), 5);
    }

    #[test]
    fn add_clamps_to_capacity() {
        let mut b = BitBuffer::new();
        let big = vec![0x5A; CAPACITY + 16];
        b.add(&big, 0, big.len());
        assert_eq!(b.length(), CAPACITY);
        assert_eq!(b.transfer_length(), CAPACITY + 16);
        b.add(&[0x99], 0, 1);
        assert_eq!(b.length(), CAPACITY);
        assert_eq!(b.transfer_length(), CAPACITY + 17);
    }

    #[test]
    fn reset_clears_content_and_transfer_length() {
        let mut b = buf(&[0x01, 0x02, 0x03]);
        b.reset();
        assert_eq!(b.length(), 0);
        assert_eq!(b.transfer_length(), 0);
        b.add(&[0x04], 0, 1);
        assert_eq!(b.length(), 1);
    }

    #[test]
    fn seek_begin_current_end_and_clamp() {
        let mut b = buf(&[0x00, 0x11, 0x22, 0x33]);
        b.seek(3, SeekOrigin::Begin);
        assert_eq!(b.position(), 3);
        b.seek(2, SeekOrigin::Current);
        assert_eq!(b.position(), 5);
        b.seek(-1, SeekOrigin::End);
        assert_eq!(b.position(), 5_242_879);
        b.seek(-100, SeekOrigin::Begin);
        assert_eq!(b.position(), 0);
    }

    #[test]
    fn begin_read_rewinds() {
        let mut b = buf(&[0xBF, 0xFF]);
        let _ = b.read_bool(false);
        b.seek(2, SeekOrigin::Begin);
        b.begin_read();
        assert_eq!(b.position(), 0);
        assert_eq!(b.read_bits2(2, false), 0b10);
    }

    #[test]
    fn remaining_counts_bits_and_bytes() {
        let mut b = buf(&[0xAA, 0xBB, 0xCC, 0xDD]);
        assert_eq!(b.remaining_bits(), 32);
        assert_eq!(b.remaining_bytes(), 4);
        let _ = b.read_bool(false);
        assert_eq!(b.remaining_bits(), 31);
        assert_eq!(b.remaining_bytes(), 4);
    }

    #[test]
    fn remaining_is_negative_past_content() {
        let mut b = buf(&[0xAA]);
        b.seek(5, SeekOrigin::Begin);
        assert_eq!(b.remaining_bits(), -32);
        assert_eq!(b.remaining_bytes(), -4);
    }

    #[test]
    fn read_byte_reads_sequentially() {
        let mut b = buf(&[0x12, 0x34, 0x56]);
        assert_eq!(b.read_byte(false), 0x12);
        assert_eq!(b.read_byte(false), 0x34);
        assert_eq!(b.read_byte(false), 0x56);
    }

    #[test]
    fn read_bytes_reads_a_slice_and_advances() {
        let mut b = buf(&[0x0B, 0x77, 0x24, 0x40, 0xE1]);
        assert_eq!(b.read_bytes(2), Some(&[0x0B, 0x77][..]));
        assert_eq!(b.position(), 2);
        assert_eq!(b.read_bytes(2), Some(&[0x24, 0x40][..]));
        assert_eq!(b.position(), 4);
    }

    #[test]
    fn read_bytes_at_or_past_end_is_none() {
        let mut b = buf(&[0x0B, 0x77, 0x24, 0x40]);
        assert_eq!(b.read_bytes(4), None);
        assert_eq!(b.position(), 0);
        assert_eq!(b.read_bytes(3), Some(&[0x0B, 0x77, 0x24][..]));
        assert_eq!(b.position(), 3);
        assert_eq!(b.read_bytes(5), None);
        assert_eq!(b.position(), 3);
    }

    #[test]
    fn read_bytes_zero_length_needs_content_after_the_cursor() {
        let mut b = buf(&[0x0B, 0x77]);
        assert_eq!(b.read_bytes(0), Some(&[][..]));
        assert_eq!(b.position(), 0);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_bytes(0), None);
    }

    #[test]
    fn read_bytes_overflow_is_none() {
        let mut b = buf(&[0x0B, 0x77, 0x24]);
        b.seek(1, SeekOrigin::Begin);
        assert_eq!(b.read_bytes(usize::MAX), None);
        assert_eq!(b.position(), 1);
    }

    #[test]
    fn read_byte_keeps_emulation_byte_unless_asked() {
        let mut b = buf(&[0x00, 0x00, 0x03, 0x5A]);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_byte(false), 0x03);
    }

    #[test]
    fn read_byte_strips_emulation_byte_after_double_zero() {
        let mut b = buf(&[0x00, 0x00, 0x03, 0x5A]);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_byte(true), 0x5A);
        assert_eq!(b.position(), 4);
    }

    #[test]
    fn read_byte_keeps_three_without_double_zero_prefix() {
        let mut b = buf(&[0x01, 0x00, 0x03, 0x5A]);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_byte(true), 0x03);
        let mut b = buf(&[0x00, 0x01, 0x03, 0x5A]);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_byte(true), 0x03);
    }

    #[test]
    fn read_byte_keeps_three_too_close_to_start() {
        let mut b = buf(&[0x03, 0x5A]);
        assert_eq!(b.read_byte(true), 0x03);
        let mut b = buf(&[0x00, 0x03, 0x5A]);
        b.seek(1, SeekOrigin::Begin);
        assert_eq!(b.read_byte(true), 0x03);
    }

    #[test]
    fn read_bool_reads_bits_msb_first() {
        let mut b = buf(&[0xAC]);
        let bits: Vec<bool> = (0..8).map(|_| b.read_bool(false)).collect();
        assert_eq!(
            bits,
            [true, false, true, false, true, true, false, false],
            "0xAC = 1010_1100"
        );
        assert_eq!(b.position(), 1);
    }

    #[test]
    fn read_bool_at_end_is_false() {
        let mut b = buf(&[0xFF]);
        for _ in 0..8 {
            assert!(b.read_bool(false));
        }
        assert!(!b.read_bool(false));
        assert_eq!(b.position(), 1);
    }

    #[test]
    fn read_bool_past_content_reads_zero_fill() {
        let mut b = buf(&[0xFF]);
        b.seek(10, SeekOrigin::Begin);
        assert!(!b.read_bool(false));
    }

    #[test]
    fn read_bool_at_capacity_reads_one_fill() {
        let mut b = buf(&[0xAA]);
        b.seek(5_242_880, SeekOrigin::Begin);
        assert!(b.read_bool(false));
    }

    #[test]
    fn read_bool_through_emulation_byte() {
        let mut b = buf(&[0x00, 0x00, 0x03, 0x80]);
        b.seek(2, SeekOrigin::Begin);
        assert!(b.read_bool(true));
    }

    #[test]
    fn read_bits4_reads_msb_first() {
        let mut b = buf(&[0xAC]);
        assert_eq!(b.read_bits4(3, false), 0b101);
        assert_eq!(b.read_bits4(5, false), 0b0_1100);
        assert_eq!(b.position(), 1);
    }

    #[test]
    fn read_bits4_single_byte_and_full_widths() {
        assert_eq!(buf(&[0xAC]).read_bits4(8, false), 0xAC);
        let mut b = buf(&[0x12, 0x34, 0x56, 0x78]);
        assert_eq!(b.read_bits4(32, false), 0x1234_5678);
    }

    #[test]
    fn read_bits4_truncated_window_zero_fills() {
        assert_eq!(buf(&[0x12, 0x34]).read_bits4(32, false), 0x1234_0000);
    }

    #[test]
    fn read_bits2_reads_msb_first() {
        let mut b = buf(&[0xAC]);
        assert_eq!(b.read_bits2(4, false), 0xA);
        assert_eq!(b.read_bits2(4, false), 0xC);
        assert_eq!(buf(&[0xAC]).read_bits2(8, false), 0xAC);
        assert_eq!(buf(&[0x12, 0x34]).read_bits2(16, false), 0x1234);
    }

    #[test]
    fn find_sync32_stops_just_past_the_word_it_finds() {
        let mut b = buf(&[0x11, 0x22, 0xDE, 0xAD, 0xBE, 0xEF, 0x99]);
        assert!(b.find_sync32(0xDEAD_BEEF));
        assert_eq!(b.position(), 6);
        assert_eq!(b.read_byte(false), 0x99);

        let mut b = buf(&[0xDE, 0xAD, 0xBE]);
        assert!(!b.find_sync32(0xDEAD_BEEF));
        assert_eq!(b.position(), 3);

        assert!(!buf(&[]).find_sync32(0xDEAD_BEEF));
    }

    #[test]
    fn read_bits2_past_window_zero_extends() {
        let mut b = buf(&[0xFF, 0xFF]);
        assert_eq!(b.read_bits2(3, false), 0b111);
        assert_eq!(b.read_bits2(16, false), 0xFFF8);
        assert_eq!(buf(&[0xFF, 0xFF]).read_bits2(33, false), 0x0000);
    }

    #[test]
    fn read_bits8_full_and_partial_widths() {
        let bytes = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];
        assert_eq!(buf(&bytes).read_bits8(64, false), 0x0123_4567_89AB_CDEF);
        assert_eq!(buf(&bytes).read_bits8(8, false), 0x01);
        assert_eq!(buf(&bytes).read_bits8(16, false), 0x0123);
        assert_eq!(buf(&bytes).read_bits8(33, false), 0x0246_8ACF);
    }

    #[test]
    fn read_bits8_truncated_window_zero_fills() {
        assert_eq!(buf(&[0x12, 0x34]).read_bits8(16, false), 0x1234);
    }

    #[test]
    fn read_bits8_past_window_contributes_zero() {
        let mut b = buf(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF]);
        let _ = b.read_bool(false);
        assert_eq!(b.read_bits8(64, false), 0x0246_8ACF_1357_9BDE);
    }

    #[test]
    fn read_bits4_unaligned_full_width_zero_fills() {
        // The fifth byte is there to show that the reader does not reach it.
        let mut b = buf(&[0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(b.read_bits4(3, false), 0b111);
        assert_eq!(b.read_bits4(32, false), 0xFFFF_FFF8);
        let mut b = buf(&[0xF2, 0x34, 0x56, 0x78, 0x9A]);
        assert_eq!(b.read_bits4(3, false), 0b111);
        assert_eq!(b.read_bits4(32, false), 0x91A2_B3C0);
    }

    #[test]
    fn skip_bits_zero_is_noop() {
        let mut b = buf(&[0xAC]);
        b.skip_bits(0, false);
        assert_eq!(b.position(), 0);
        assert!(b.read_bool(false));
    }

    #[test]
    fn skip_bits_within_and_across_bytes() {
        let mut b = buf(&[0xAC, 0xFF]);
        b.skip_bits(5, false);
        assert_eq!(b.read_bits4(3, false), 0b100);
        let mut b = buf(&[0x00, 0x00, 0x00, 0xFF]);
        b.skip_bits(20, false);
        assert_eq!(b.position(), 2);
        assert_eq!(b.read_bits4(4, false), 0);
    }

    #[test]
    fn align_to_byte_aligns_then_is_noop() {
        let mut b = buf(&[0xAC, 0x3C]);
        let _ = b.read_bits4(3, false);
        b.align_to_byte();
        assert_eq!(b.position(), 1);
        b.align_to_byte();
        assert_eq!(b.position(), 1);
        assert_eq!(b.read_bits4(8, false), 0x3C);
    }

    #[test]
    fn reset_bit_offset_stays_on_the_byte() {
        let mut b = buf(&[0xAC]);
        let _ = b.read_bits4(3, false);
        b.reset_bit_offset();
        assert_eq!(b.position(), 0);
        assert_eq!(b.read_bits4(3, false), 0b101);
    }

    #[test]
    fn skip_bytes_moves_forward() {
        let mut b = buf(&[0x11, 0x22, 0x33, 0x44]);
        b.skip_bytes(3, false);
        assert_eq!(b.position(), 3);
        assert_eq!(b.read_bits4(8, false), 0x44);
    }

    #[test]
    fn skip_bytes_forward_honors_emulation() {
        let mut b = buf(&[0x00, 0x00, 0x03, 0x5A, 0x99]);
        b.seek(2, SeekOrigin::Begin);
        b.skip_bytes(1, true);
        assert_eq!(b.position(), 4);
        // The rest of the count continues past the content.
        b.skip_bytes(i32::MAX, true);
        assert_eq!(b.position(), 4 + 0x7FFF_FFFF);
    }

    #[test]
    fn skip_bytes_moves_backward_and_clamps() {
        let mut b = buf(&[0x11, 0x22, 0x33, 0x44, 0x55]);
        b.seek(4, SeekOrigin::Begin);
        b.skip_bytes(-2, false);
        assert_eq!(b.position(), 2);
        b.skip_bytes(0, false);
        assert_eq!(b.position(), 2);
        b.skip_bytes(-100, false);
        assert_eq!(b.position(), 0);
    }

    #[test]
    fn read_exp_decodes_small_codes() {
        // 1, 010, 011, 00100
        let mut b = buf(&[0xA6, 0x40]);
        assert_eq!(b.read_exp(false), 0);
        assert_eq!(b.read_exp(false), 1);
        assert_eq!(b.read_exp(false), 2);
        assert_eq!(b.read_exp(false), 3);
    }

    #[test]
    fn read_exp_decodes_code_with_suffix() {
        assert_eq!(buf(&[0x38]).read_exp(false), 6);
    }

    #[test]
    fn read_exp_without_a_one_bit_ends_with_the_content() {
        assert_eq!(buf(&[0x00]).read_exp(false), 255);
    }

    #[test]
    fn read_exp_strips_emulation_byte() {
        let mut b = buf(&[0x00, 0x00, 0x03, 0x80]);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_exp(true), 0);
        b.begin_read();
        b.seek(2, SeekOrigin::Begin);
        assert_ne!(b.read_exp(false), 0);
    }

    #[test]
    fn read_bits4_strips_emulation_byte() {
        let mut b = buf(&[0x00, 0x00, 0x03, 0xAB, 0xCD]);
        b.seek(2, SeekOrigin::Begin);
        assert_eq!(b.read_bits4(8, true), 0xAB);
        assert_eq!(b.position(), 4);
    }

    #[test]
    fn skip_exp_consumes_codes() {
        let mut b = buf(&[0xA6, 0x40]);
        b.skip_exp(2, false);
        assert_eq!(b.read_exp(false), 2);
        let mut b = buf(&[0xA6, 0x40]);
        b.skip_exp(0, false);
        assert_eq!(b.read_exp(false), 0);
    }
}
