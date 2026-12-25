//! Linear PCM.

use crate::bits::BitBuffer;
use crate::stream::TsAudioStream;

/// Reads the four-byte header in front of the samples. Never sets the tag.
pub fn scan(stream: &mut TsAudioStream, buffer: &mut BitBuffer, _tag: &mut Option<String>) {
    if stream.base.is_initialized {
        return;
    }
    // The first two bytes are the size of the sample data.
    let Some(&[_, _, layout, depth]) = buffer.read_bytes(4) else {
        return;
    };
    (stream.channel_count, stream.lfe) = match layout >> 4 {
        1 => (1, 0),
        3 => (2, 0),
        4 | 5 => (3, 0),
        6 | 7 => (4, 0),
        8 => (5, 0),
        9 => (5, 1),
        10 => (7, 0),
        11 => (7, 1),
        _ => (0, 0),
    };
    stream.sample_rate = match layout & 0x0F {
        1 => 48_000,
        4 => 96_000,
        5 => 192_000,
        _ => 0,
    };
    stream.bit_depth = match depth >> 6 {
        1 => 16,
        2 => 20,
        3 => 24,
        _ => 0,
    };
    stream.base.bit_rate =
        i64::from(stream.sample_rate * stream.bit_depth * (stream.channel_count + stream.lfe));
    stream.base.is_vbr = false;
    stream.base.is_initialized = true;
}

#[cfg(test)]
mod tests;
