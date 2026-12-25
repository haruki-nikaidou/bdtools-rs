//! VC-1.

use crate::bits::BitBuffer;
use crate::stream::TsVideoStream;

/// Takes profile and level from the sequence header, and the picture type for the
/// tag from the frame header.
pub fn scan(stream: &mut TsVideoStream, buffer: &mut BitBuffer, tag: &mut Option<String>) {
    let mut window = 0_u32;
    // Bytes left to the one that matters.
    let mut frame_bytes = 0_u8;
    let mut sequence_bytes = 0_u8;
    // Known only while the sequence header is in the same access unit.
    let mut is_interlaced = false;
    for &byte in buffer.content() {
        window = window << 8 | u32::from(byte);
        if window == 0x0000_010D {
            frame_bytes = 4;
        } else if frame_bytes > 0 {
            frame_bytes -= 1;
            if frame_bytes == 0 {
                *tag = picture_type(window, is_interlaced).map(str::to_owned);
                if stream.base.is_initialized {
                    return;
                }
            }
        } else if window == 0x0000_010F {
            sequence_bytes = 6;
        } else if sequence_bytes > 0 {
            sequence_bytes -= 1;
            match sequence_bytes {
                5 => {
                    let profile = if byte >> 6 == 3 { "Advanced" } else { "Main" };
                    let level = byte >> 3 & 7;
                    stream.encoding_profile = Some(format!("{profile} Profile {level}"));
                }
                0 => is_interlaced = byte & 0x40 != 0,
                _ => {}
            }
            stream.base.is_vbr = true;
            stream.base.is_initialized = true;
        }
    }
}

/// Picture type by the first four bytes of a frame header; `None` for a skipped
/// picture.
///
/// Interlaced sequences start the header with the frame coding mode: `0` for a
/// progressive, `10` for an interlaced frame and `11` for two fields. The type of a
/// frame is a unary code; a field pair has a fixed-length code, and the type of its
/// first field stands for both.
const fn picture_type(header: u32, is_interlaced: bool) -> Option<&'static str> {
    let unary_shift = match (is_interlaced, header >> 30) {
        (false, _) => 28,
        (true, 0 | 1) => 27,
        (true, 2) => 26,
        (true, _) => {
            return Some(match header >> 28 & 3 {
                0 => "I",
                1 => "P",
                2 => "B",
                _ => "BI",
            });
        }
    };
    match header >> unary_shift & 0xF {
        0b0000..=0b0111 => Some("P"),
        0b1000..=0b1011 => Some("B"),
        0b1100 | 0b1101 => Some("I"),
        0b1110 => Some("BI"),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
