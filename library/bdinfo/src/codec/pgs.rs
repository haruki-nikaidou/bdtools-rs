//! Presentation graphics: counts captions and reads the size of the video plane.

use crate::bits::BitBuffer;
use crate::stream::{PgsFrame, TsGraphicsStream};

/// Reads one segment. A caption is an object definition within an open display
/// set; it sets the tag to `F` when it is forced and to `N` when not.
pub fn scan(stream: &mut TsGraphicsStream, buffer: &mut BitBuffer, tag: &mut Option<String>) {
    match buffer.read_byte(false) {
        0x15 => *tag = count_caption(stream).map(str::to_owned),
        0x16 => read_composition(stream, buffer),
        0x80 => stream.last_frame.finished = true,
        _ => {}
    }
    stream.base.is_vbr = true;
}

/// Counts the object of an object definition segment and returns its tag.
const fn count_caption(stream: &mut TsGraphicsStream) -> Option<&'static str> {
    if stream.last_frame.finished {
        return None;
    }
    if stream.last_frame.forced {
        stream.forced_captions = stream.forced_captions.wrapping_add(1);
        Some("F")
    } else {
        stream.captions = stream.captions.wrapping_add(1);
        Some("N")
    }
}

/// Reads a presentation composition segment from behind its type on. The size of
/// the video plane is taken from the first one only.
fn read_composition(stream: &mut TsGraphicsStream, buffer: &mut BitBuffer) {
    buffer.skip_bits(16, false); // segment_length
    let width = buffer.read_bits2(16, false);
    let height = buffer.read_bits2(16, false);
    if !stream.base.is_initialized {
        stream.width = i32::from(width);
        stream.height = i32::from(height);
        stream.base.is_initialized = true;
    }
    buffer.skip_bits(8, false); // frame rate
    let composition_number = i32::from(buffer.read_bits2(16, false));
    buffer.skip_bits(24, false); // composition_state, palette_update_flag, palette_id_ref
    let object_count = buffer.read_byte(false);
    for _ in 0..object_count {
        buffer.skip_bits(24, false); // object_id_ref, window_id_ref
        let flags = buffer.read_byte(false);
        buffer.skip_bits(32, false); // position
        if flags & 0x80 != 0 {
            buffer.skip_bits(64, false); // cropping rectangle
        }
        let frame = PgsFrame {
            started: true,
            forced: flags & 0x40 != 0,
            finished: false,
        };
        stream.last_frame = frame;
        stream
            .caption_ids
            .entry(composition_number)
            .or_insert(frame);
    }
}

#[cfg(test)]
mod tests;
