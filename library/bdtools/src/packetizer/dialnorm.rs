//! Removes the dialogue normalization from audio frames: decoders then play them as loud as they
//! are.
//!
//! The layout of the frames follows `ac3enc.c`, `ac3_parser.c`, `mlp.c` and `mlpenc.c` of FFmpeg
//! (`libavcodec`, LGPL-2.1-or-later), ETSI TS 102 366 and ETSI TS 102 114. A frame that is not
//! understood is not changed.

use super::nal::{BitReader, set_bits};

/// The generator x^16 + x^15 + x^2 + 1 of AC-3 without its highest bit.
const AC3_POLY: u16 = 0x8005;
/// The generator x^16 + x^5 + x^3 + x^2 + 1 of the major syncs of TrueHD without its highest bit.
const TRUEHD_POLY: u16 = 0x002D;

/// -31 dB, the level that needs no change.
const FULL_LEVEL: u64 = 31;

/// Changes all AC-3 and E-AC-3 frames in a packet. A packet can have frames of both, a core and
/// its extension.
pub(super) fn remove_ac3(mut data: &mut [u8]) {
    while let Some(len) = ac3_frame_len(data) {
        let Some((frame, rest)) = data.split_at_mut_checked(len) else {
            return;
        };
        let is_enhanced = bsid(frame) > 10;
        if let Some(positions) = ac3_dialnorm_positions(frame, is_enhanced) {
            for pos in positions.into_iter().flatten() {
                set_bits(frame, pos, 5, FULL_LEVEL);
            }
            if is_enhanced {
                update_eac3_crc(frame);
            } else {
                update_ac3_crc(frame);
            }
        }
        data = rest;
    }
}

/// The bit stream identification, which tells AC-3 and E-AC-3 apart.
fn bsid(frame: &[u8]) -> u8 {
    frame[5] >> 3
}

/// The size of the frame at the start of the data.
fn ac3_frame_len(data: &[u8]) -> Option<usize> {
    /// In kbit/s.
    const BIT_RATES: [usize; 19] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
    ];
    let &[0x0B, 0x77, size_high, size_low, code, _, _, _] = data.first_chunk()? else {
        return None;
    };
    let words = match bsid(data) {
        0..=10 => {
            let size_code = usize::from(code & 0x3F);
            let bit_rate = BIT_RATES.get(size_code / 2)?;
            match code >> 6 {
                0 => bit_rate * 2,
                1 => bit_rate * 320 / 147 + size_code % 2,
                2 => bit_rate * 3,
                _ => return None,
            }
        }
        11..=16 => usize::from(size_high & 7) << 8 | usize::from(size_low),
        _ => return None,
    };
    let is_enhanced = bsid(data) > 10;
    Some(2 * (words + usize::from(is_enhanced)))
}

/// The positions in bits of `dialnorm` and, when the two channels are independent, `dialnorm2`.
fn ac3_dialnorm_positions(frame: &[u8], is_enhanced: bool) -> Option<[Option<usize>; 2]> {
    let mut reader = BitReader::new(frame);
    let channel_mode;
    if is_enhanced {
        // sync word, stream type, substream, frame size, sample rate and number of blocks
        reader.skip(16 + 2 + 3 + 11 + 4)?;
        channel_mode = reader.bits(3)?;
        reader.skip(1 + 5)?; // LFE, bsid
    } else {
        // sync word, CRC, sample rate and frame size, bsid, bsmod
        reader.skip(16 + 16 + 8 + 5 + 3)?;
        channel_mode = reader.bits(3)?;
        if channel_mode == 2 {
            reader.skip(2)?; // Dolby Surround mode
        } else {
            if channel_mode & 1 != 0 && channel_mode != 1 {
                reader.skip(2)?; // center mix level
            }
            if channel_mode & 4 != 0 {
                reader.skip(2)?; // surround mix level
            }
        }
        reader.skip(1)?; // LFE
    }
    let first = reader.position();
    reader.skip(5)?;
    let is_dual_mono = channel_mode == 0;
    if !is_dual_mono {
        return Some([Some(first), None]);
    }
    if reader.flag()? {
        reader.skip(8)?; // compression gain
    }
    if !is_enhanced {
        if reader.flag()? {
            reader.skip(8)?; // language code
        }
        if reader.flag()? {
            reader.skip(7)?; // production information
        }
    }
    let second = reader.position();
    reader.skip(5)?;
    Some([Some(first), Some(second)])
}

/// Sets `crc1`, which covers the first 5/8 of the frame. `crc2` covers the rest, which has not
/// changed.
fn update_ac3_crc(frame: &mut [u8]) {
    let len = ((frame.len() >> 2) + (frame.len() >> 4)) << 1;
    let rest = crc16(AC3_POLY, &frame[4..len]);
    // The checksum stands in front of what it covers: it must be the value that the following
    // zeros turn into the checksum of the rest. The inverse of a shift by one bit undoes them.
    const INVERSE_SHIFT: u32 = (0x1_0000 | AC3_POLY as u32) >> 1;
    let undo = pow_poly(INVERSE_SHIFT, 8 * len - 16);
    let crc = mul_poly(undo, rest.into());
    frame[2..4].copy_from_slice(&(crc as u16).to_be_bytes());
}

/// Sets `crc2`, which covers the frame after the sync word.
fn update_eac3_crc(frame: &mut [u8]) {
    const SYNC_WORD: u16 = 0x0B77;
    let end = frame.len() - 2;
    let mut crc = crc16(AC3_POLY, &frame[2..end]);
    if crc == SYNC_WORD {
        // The last bit in front is there to avoid this value.
        frame[end - 1] ^= 1;
        crc ^= AC3_POLY;
    }
    frame[end..].copy_from_slice(&crc.to_be_bytes());
}

/// The product of two polynomials modulo the generator of AC-3.
fn mul_poly(mut a: u32, mut b: u32) -> u32 {
    let mut product = 0;
    while a != 0 {
        if a & 1 != 0 {
            product ^= b;
        }
        a >>= 1;
        b <<= 1;
        if b & 0x1_0000 != 0 {
            b ^= 0x1_0000 | u32::from(AC3_POLY);
        }
    }
    product
}

fn pow_poly(mut base: u32, mut exponent: usize) -> u32 {
    let mut power = 1;
    while exponent != 0 {
        if exponent & 1 != 0 {
            power = mul_poly(power, base);
        }
        base = mul_poly(base, base);
        exponent >>= 1;
    }
    power
}

/// A checksum of 16 bits, most significant bit first, that starts with 0.
fn crc16(poly: u16, data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte) << 8, |crc, _| {
            let shifted = crc << 1;
            if crc & 0x8000 != 0 {
                shifted ^ poly
            } else {
                shifted
            }
        })
    })
}

/// Changes the core of a DTS frame.
///
/// The header has no checksum over this field: `HCRC` covers what stands in front of it. The
/// checksum of the audio header after the field does cover it, but ETSI TS 102 114 forbids
/// decoders to test that.
pub(super) fn remove_dts(data: &mut [u8]) {
    const SYNC_WORD: [u8; 4] = [0x7F, 0xFE, 0x80, 0x01];
    const HAS_CRC: u8 = 0x02;
    /// The position of `VERNUM` when there is no `HCRC`.
    const VERSION: usize = 89;
    /// From `VERNUM` to `DIALNORM`.
    const TO_DIALNORM: usize = 11;

    if data.len() < 16 || !data.starts_with(&SYNC_WORD) {
        return;
    }
    let version_pos = VERSION + if data[4] & HAS_CRC != 0 { 16 } else { 0 };
    let mut reader = BitReader::new(data);
    let version = reader.skip(version_pos).and_then(|()| reader.byte(4));
    match version {
        Some(7) => {}
        // Its gain is 16 dB lower than that of version 7, which is the same otherwise.
        Some(6) => set_bits(data, version_pos, 4, 7),
        // The field has no meaning.
        _ => return,
    }
    set_bits(data, version_pos + TO_DIALNORM, 4, 0);
}

/// Changes the major sync of a TrueHD access unit, if it has one.
pub(super) fn remove_truehd(data: &mut [u8]) {
    const SYNC_WORD: [u8; 4] = [0xF8, 0x72, 0x6F, 0xBA];
    const MIN_LEN: usize = 28;
    // The positions of the fields for 2, 6 and 8 channels, and their sizes.
    const FIELDS: [(usize, usize); 3] = [(161, 6), (173, 5), (189, 5)];
    /// The one for 16 channels, in the extension.
    const EXTENDED_FIELD: (usize, usize) = (212, 5);

    // The access unit starts with its size and a time.
    let Some(sync) = data.get_mut(4..) else {
        return;
    };
    if sync.len() < MIN_LEN || !sync.starts_with(&SYNC_WORD) {
        return;
    }
    let has_extension = sync[25] & 1 != 0;
    let extension_words = if has_extension {
        1 + usize::from(sync[26] >> 4)
    } else {
        0
    };
    let has_16_channels = sync[17] & 0x80 != 0;
    let len = MIN_LEN + 2 * extension_words;
    let Some(sync) = sync.get_mut(..len) else {
        return;
    };
    for (pos, bits) in FIELDS {
        set_bits(sync, pos, bits, FULL_LEVEL);
    }
    if has_extension && has_16_channels {
        let (pos, bits) = EXTENDED_FIELD;
        set_bits(sync, pos, bits, FULL_LEVEL);
    }
    let crc = truehd_checksum(&sync[..len - 2]);
    sync[len - 2..].copy_from_slice(&crc.to_be_bytes());
}

/// The last 2 bytes are not a part of the checksum but combined with it.
fn truehd_checksum(data: &[u8]) -> u16 {
    let (data, last) = data.split_at(data.len() - 2);
    crc16(TRUEHD_POLY, data) ^ u16::from_be_bytes([last[0], last[1]])
}

#[cfg(test)]
mod tests;
