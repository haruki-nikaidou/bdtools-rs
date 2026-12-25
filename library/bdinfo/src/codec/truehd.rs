//! Dolby TrueHD.
//!
//! On Blu-ray the TrueHD access units are interleaved with those of an AC-3 core.

use super::{ac3, scan_embedded_core};
use crate::bits::BitBuffer;
use crate::stream::{TsAudioStream, TsStreamType};

const MAJOR_SYNC: u32 = 0xF872_6FBA;

/// Full-range and low-frequency channels by the bits of the channel assignment,
/// in stream order.
const CHANNEL_GROUPS: [(i32, i32); 13] = [
    (0, 1),
    (1, 0),
    (2, 0),
    (2, 0),
    (1, 0),
    (1, 0),
    (2, 0),
    (2, 0),
    (2, 0),
    (2, 0),
    (0, 1),
    (1, 0),
    (2, 0),
];

/// Reads an access unit as TrueHD, or as an AC-3 frame when it has no major sync;
/// the tag becomes `HD` or `CORE`. The stream is initialized once both were read.
pub fn scan(stream: &mut TsAudioStream, buffer: &mut BitBuffer, tag: &mut Option<String>) {
    let has_core = matches!(&stream.core_stream, Some(core) if core.base.is_initialized);
    if stream.base.is_initialized && has_core {
        return;
    }

    if !buffer.find_sync32(MAJOR_SYNC) {
        *tag = Some("CORE".to_owned());
        scan_embedded_core(stream, buffer, TsStreamType::Ac3Audio, |core, buffer| {
            ac3::scan(core, buffer, tag);
        });
        return;
    }
    *tag = Some("HD".to_owned());

    let rate_code = buffer.read_bits2(4, false);
    if rate_code != 0xF {
        let base_rate = if rate_code & 8 != 0 { 44_100 } else { 48_000 };
        stream.sample_rate = base_rate << (rate_code & 7);
    }
    buffer.skip_bits(15, false);
    stream.channel_count = 0;
    stream.lfe = 0;
    for (channels, lfe) in CHANNEL_GROUPS {
        if buffer.read_bool(false) {
            stream.channel_count += channels;
            stream.lfe += lfe;
        }
    }
    buffer.skip_bits(49, false);

    // The peak data rate tells the bit depth: more than 14 bits per sample and
    // channel need 24-bit samples. Without channels the quotient is not a number.
    let peak_rate_code = i64::from(buffer.read_bits4(15, false));
    let peak_bit_rate = ((peak_rate_code * i64::from(stream.sample_rate)) >> 4) as u32;
    let peak_bit_depth = f64::from(peak_bit_rate)
        / f64::from(stream.channel_count + stream.lfe)
        / f64::from(stream.sample_rate);
    stream.bit_depth = if peak_bit_depth > 14.0 { 24 } else { 16 };
    buffer.skip_bits(79, false);

    if buffer.read_bool(false) {
        let extension_bytes = buffer.read_bits2(4, false) * 2 + 1;
        let mut has_content = buffer.read_bits2(4, false) != 0;
        for _ in 0..extension_bytes {
            has_content |= buffer.read_bits2(8, false) != 0;
        }
        if has_content {
            stream.has_extensions = true;
        }
    }
    stream.base.is_vbr = true;
    if has_core {
        stream.base.is_initialized = true;
    }
}

#[cfg(test)]
mod tests;
