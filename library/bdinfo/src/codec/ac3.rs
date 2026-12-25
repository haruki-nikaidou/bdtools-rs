//! Dolby Digital (AC-3) and Dolby Digital Plus (E-AC-3).
//!
//! The sync word must be at the start of the access unit; it is not searched for.

use crate::bits::{BitBuffer, SeekOrigin};
use crate::stream::{TsAudioMode, TsAudioStream, TsStreamType};

/// kbps by `frmsizecod / 2`.
const BIT_RATES: [i64; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];

/// Full-range channels by `acmod`.
const CHANNELS: [i32; 8] = [2, 1, 2, 3, 3, 4, 4, 5];

const EMDF_SYNC: u32 = 0x5838;

/// EMDF payload with the parameters of joint object coding: Atmos.
const EMDF_PAYLOAD_JOC: u16 = 14;

/// What the end of [`scan`] needs from either kind of header.
struct Header {
    /// `fscod`, or `fscod2` for the reduced rates.
    sample_rate_code: u16,
    channel_mode: u16,
    lfe: i32,
    /// Magnitude of the dialogue normalization; 0 in an E-AC-3 header, which has
    /// it in `extended_dial_norm`.
    dial_norm: i32,
    extended_dial_norm: i32,
    rate: Rate,
}

/// Where the bit rate comes from.
enum Rate {
    /// AC-3: `frmsizecod` selects it.
    Table { frame_size_code: u16 },
    /// E-AC-3: it follows from the frame size in bytes.
    Frame {
        size: u32,
        /// `numblkscod` as coded, or 6 for the reduced sampling frequencies.
        blocks: u32,
        /// The sampling frequency is half of what the code stands for.
        is_half_rate: bool,
    },
}

/// Number of channels that the `chanmap` of a dependent substream adds: two for
/// each pair of locations in it. Single locations are not counted.
#[must_use]
pub fn ac3_chan_map(chan_map: u32) -> u8 {
    const PAIRS: [u32; 5] = [5, 6, 9, 10, 11];
    let mut channels = 0;
    for location in PAIRS {
        if chan_map >> (15 - location) & 1 == 1 {
            channels += 2;
        }
    }
    channels
}

/// Reads one frame header. Never sets the tag.
///
/// An E-AC-3 stream whose first frame is plain AC-3 with `bsid` 6 stays
/// uninitialized, so that its next frame is read as well.
pub fn scan(stream: &mut TsAudioStream, buffer: &mut BitBuffer, _tag: &mut Option<String>) {
    if stream.base.is_initialized || buffer.read_bytes(2) != Some([0x0B, 0x77].as_slice()) {
        return;
    }
    let is_second_frame = stream.channel_count > 0;

    let Some(&[_, _, _, id_byte]) = buffer.read_bytes(4) else {
        return;
    };
    let bsid = id_byte >> 3;
    buffer.seek(-4, SeekOrigin::Current);
    let header = if bsid <= 10 {
        read_ac3_header(stream, buffer, bsid)
    } else {
        read_eac3_header(stream, buffer)
    };

    if stream.channel_count == 0 {
        stream.channel_count = CHANNELS[usize::from(header.channel_mode)];
    }
    if stream.audio_mode == TsAudioMode::Unknown {
        stream.audio_mode = match header.channel_mode {
            0 => TsAudioMode::DualMono,
            2 => TsAudioMode::Stereo,
            _ => TsAudioMode::Unknown,
        };
    }
    stream.lfe = header.lfe;

    let sample_rate = match header.sample_rate_code {
        0 => 48_000,
        1 => 44_100,
        2 => 32_000,
        _ => 0,
    };
    match header.rate {
        Rate::Table { frame_size_code } => {
            // Values 9 and 10 halve and quarter the rates.
            let shift = bsid.saturating_sub(8);
            stream.sample_rate = sample_rate >> shift;
            if let Some(kbps) = BIT_RATES.get(usize::from(frame_size_code / 2)) {
                stream.base.bit_rate = (kbps * 1000) >> shift;
            }
        }
        Rate::Frame {
            size,
            blocks,
            is_half_rate,
        } => {
            stream.sample_rate = if is_half_rate {
                sample_rate / 2
            } else {
                sample_rate
            };
            // Zero blocks give an infinite rate, which the cast saturates.
            let bit_rate =
                4.0 * f64::from(size) * f64::from(stream.sample_rate) / f64::from(blocks * 256);
            stream.base.bit_rate = bit_rate as i64;
            if let Some(core) = &stream.core_stream {
                stream.base.bit_rate = stream.base.bit_rate.wrapping_add(core.base.bit_rate);
            }
        }
    }

    let is_plus = stream.base.stream_type == TsStreamType::Ac3PlusAudio;
    if stream.base.stream_type == TsStreamType::Ac3Audio || (is_plus && bsid == 6) {
        stream.dial_norm = -header.dial_norm;
    } else if is_plus && is_second_frame {
        stream.dial_norm = -header.extended_dial_norm;
    }
    stream.base.is_vbr = false;
    stream.base.is_initialized = !(is_plus && bsid == 6 && !is_second_frame);
}

/// Reads the synchronization and bit stream information of an AC-3 frame, from
/// the CRC on.
fn read_ac3_header(stream: &mut TsAudioStream, buffer: &mut BitBuffer, bsid: u8) -> Header {
    buffer.skip_bytes(2, false); // crc1
    let sample_rate_code = buffer.read_bits2(2, false);
    let frame_size_code = buffer.read_bits2(6, false);
    buffer.skip_bits(8, false); // bsid, bsmod
    let channel_mode = buffer.read_bits2(3, false);
    if channel_mode & 1 != 0 && channel_mode != 1 {
        buffer.skip_bits(2, false); // cmixlev
    }
    if channel_mode & 4 != 0 {
        buffer.skip_bits(2, false); // surmixlev
    }
    if channel_mode == 2 && buffer.read_bits2(2, false) == 2 {
        stream.audio_mode = TsAudioMode::Surround; // dsurmod
    }
    let lfe = i32::from(buffer.read_bool(false));
    let dial_norm = i32::from(buffer.read_bits2(5, false));
    skip_optional(buffer, 8); // compr
    skip_optional(buffer, 8); // langcod
    skip_optional(buffer, 7); // mixlevel, roomtyp
    if channel_mode == 0 {
        // The same fields for the second mono channel.
        buffer.skip_bits(5, false);
        skip_optional(buffer, 8);
        skip_optional(buffer, 8);
        skip_optional(buffer, 7);
    }
    buffer.skip_bits(2, false); // copyrightb, origbs
    if bsid == 6 {
        skip_optional(buffer, 14); // downmix levels
        if buffer.read_bool(false) && buffer.read_bits2(2, false) == 2 {
            stream.audio_mode = TsAudioMode::Extended; // dsurexmod
        }
    }
    Header {
        sample_rate_code,
        channel_mode,
        lfe,
        dial_norm,
        extended_dial_norm: 0,
        rate: Rate::Table { frame_size_code },
    }
}

/// Reads the bit stream information of an E-AC-3 frame. A dependent substream
/// turns what the stream was so far into its core. The rest of the frame is
/// searched for Atmos metadata.
fn read_eac3_header(stream: &mut TsAudioStream, buffer: &mut BitBuffer) -> Header {
    let frame_type = buffer.read_bits2(2, false);
    buffer.skip_bits(3, false); // substreamid
    let size = (buffer.read_bits4(11, false) + 1) * 2;
    let mut sample_rate_code = buffer.read_bits2(2, false);
    let is_half_rate = sample_rate_code == 3;
    let blocks = if is_half_rate {
        sample_rate_code = buffer.read_bits2(2, false);
        6
    } else {
        buffer.read_bits4(2, false)
    };
    let channel_mode = buffer.read_bits2(3, false);
    let mut lfe = i32::from(buffer.read_bool(false));
    buffer.skip_bits(5, false); // bsid
    let extended_dial_norm = i32::from(buffer.read_bits2(5, false));
    skip_optional(buffer, 8); // compr
    if channel_mode == 0 {
        buffer.skip_bits(5, false); // dialnorm2
        skip_optional(buffer, 8); // compr2
    }
    if frame_type == 1 {
        let mut core = stream.ts_clone();
        core.base.stream_type = TsStreamType::Ac3Audio;
        if buffer.read_bool(false) {
            let chan_map = buffer.read_bits4(16, false);
            stream.channel_count = core.channel_count + i32::from(ac3_chan_map(chan_map));
            lfe = core.lfe;
        }
        stream.core_stream = Some(Box::new(core));
    }
    if find_emdf(buffer) && has_joc_objects(buffer) {
        stream.has_extensions = true;
    }
    Header {
        sample_rate_code,
        channel_mode,
        lfe,
        dial_norm: 0,
        extended_dial_norm,
        rate: Rate::Frame {
            size,
            blocks,
            is_half_rate,
        },
    }
}

/// Skips a presence flag and, when it is set, the `count` bits it announces.
fn skip_optional(buffer: &mut BitBuffer, count: usize) {
    if buffer.read_bool(false) {
        buffer.skip_bits(count, false);
    }
}

/// Moves behind the next EMDF sync word, which may start at any bit.
fn find_emdf(buffer: &mut BitBuffer) -> bool {
    loop {
        if buffer.read_bits4(16, false) == EMDF_SYNC {
            return true;
        }
        buffer.seek(-2, SeekOrigin::Current);
        buffer.skip_bits(1, false);
        if buffer.position() >= buffer.length() {
            return false;
        }
    }
}

/// Walks the payloads of an EMDF container up to the one for joint object coding
/// and tells whether that has objects.
fn has_joc_objects(buffer: &mut BitBuffer) -> bool {
    buffer.skip_bits(16, false); // emdf_container_length
    // Any version but 0 has an unknown layout.
    if buffer.read_bits2(2, false) != 0 {
        return false;
    }
    if buffer.read_bits2(3, false) == 7 {
        buffer.skip_bits(2, false); // key_id_ext
    }
    // The first payload is skipped even when it is the wanted one.
    if (1..16).contains(&buffer.read_bits2(5, false)) {
        skip_emdf_payload_config(buffer);
        skip_emdf_payload(buffer);
    }
    loop {
        let payload_id = buffer.read_bits2(5, false);
        if payload_id == EMDF_PAYLOAD_JOC {
            break;
        }
        if buffer.position() >= buffer.length() {
            return false;
        }
        if payload_id == 0x1F {
            buffer.skip_bits(5, false); // emdf_payload_id_ext
        }
        skip_emdf_payload_config(buffer);
        skip_emdf_payload(buffer);
    }
    skip_emdf_payload_config(buffer);
    buffer.skip_bits(12, false);
    buffer.read_bits2(6, false) > 0
}

fn skip_emdf_payload(buffer: &mut BitBuffer) {
    let bytes = usize::from(buffer.read_bits2(8, false));
    buffer.skip_bits(bytes * 8 + 1, false);
}

fn skip_emdf_payload_config(buffer: &mut BitBuffer) {
    let has_sample_offset = buffer.read_bool(false);
    if has_sample_offset {
        buffer.skip_bits(12, false);
    }
    skip_optional(buffer, 11); // duration
    skip_optional(buffer, 2); // group id
    skip_optional(buffer, 8); // codec data
    if !buffer.read_bool(false) {
        buffer.skip_bits(1, false); // payload_frame_aligned
        if !has_sample_offset {
            skip_optional(buffer, 9);
        }
    }
}

#[cfg(test)]
mod tests;
