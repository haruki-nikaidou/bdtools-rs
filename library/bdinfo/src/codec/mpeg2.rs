//! MPEG-2 video.

use crate::bits::BitBuffer;
use crate::stream::TsVideoStream;

/// Takes the picture type for the tag from the picture header. The stream is
/// initialized by a sequence header; nothing in that is of interest.
pub fn scan(stream: &mut TsVideoStream, buffer: &mut BitBuffer, tag: &mut Option<String>) {
    let mut window = 0_u32;
    // Bytes left to the one that matters. A sequence header holds up the count for
    // a picture header that starts inside it.
    let mut sequence_bytes = 0_u8;
    let mut picture_bytes = 0_u8;
    for &byte in buffer.content() {
        window = window << 8 | u32::from(byte);
        if window == 0x0000_0100 {
            picture_bytes = 2;
        } else if window == 0x0000_01B3 {
            sequence_bytes = 7;
        } else if sequence_bytes > 0 {
            sequence_bytes -= 1;
            if sequence_bytes == 0 {
                stream.base.is_vbr = true;
                stream.base.is_initialized = true;
            }
        } else if picture_bytes > 0 {
            picture_bytes -= 1;
            if picture_bytes == 0 {
                match byte >> 3 & 7 {
                    1 => *tag = Some("I".to_owned()),
                    2 => *tag = Some("P".to_owned()),
                    3 => *tag = Some("B".to_owned()),
                    _ => {}
                }
                if stream.base.is_initialized {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
