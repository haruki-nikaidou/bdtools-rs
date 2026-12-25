//! DTS core substream.

use crate::bits::BitBuffer;
use crate::stream::{TsAudioMode, TsAudioStream};

const SYNC: u32 = 0x7FFE_8001;

/// The smallest legal `FSIZE`.
const MIN_FRAME_SIZE: u32 = 95;

/// Hz by `SFREQ`.
const SAMPLE_RATES: [i32; 16] = [
    0, 8_000, 16_000, 32_000, 0, 0, 11_025, 22_050, 44_100, 0, 0, 12_000, 24_000, 48_000, 96_000,
    192_000,
];

/// Bits per second by `RATE`. The last three codes stand for an open, a variable
/// and a lossless rate; the stream reports 2 and 3 as they are here.
const BIT_RATES: [i64; 32] = [
    32_000, 56_000, 64_000, 96_000, 112_000, 128_000, 192_000, 224_000, 256_000, 320_000, 384_000,
    448_000, 512_000, 576_000, 640_000, 768_000, 896_000, 1_024_000, 1_152_000, 1_280_000,
    1_344_000, 1_408_000, 1_411_200, 1_472_000, 1_536_000, 1_920_000, 2_048_000, 3_072_000,
    3_840_000, OPEN, VARIABLE, LOSSLESS,
];

const OPEN: i64 = 1;
const VARIABLE: i64 = 2;
const LOSSLESS: i64 = 3;

/// Bits per sample by `PCMR`, whose last code is undefined. The odd codes also
/// mean DTS-ES.
const BIT_DEPTHS: [i32; 7] = [16, 16, 20, 20, 0, 24, 24];

/// Reads the first core frame in the access unit. Never sets the tag.
///
/// `bitrate` is the measured rate in bits per second. A stream with an open rate
/// takes it over, and stays uninitialized while it is 0.
pub fn scan(
    stream: &mut TsAudioStream,
    buffer: &mut BitBuffer,
    bitrate: i64,
    _tag: &mut Option<String>,
) {
    if stream.base.is_initialized || !buffer.find_sync32(SYNC) {
        return;
    }
    buffer.skip_bits(6, false); // FTYPE, SHORT
    let has_crc = buffer.read_bool(false);
    buffer.skip_bits(7, false); // NBLKS
    if buffer.read_bits4(14, false) < MIN_FRAME_SIZE {
        return;
    }
    buffer.skip_bits(6, false); // AMODE
    let sample_rate_code = buffer.read_bits2(4, false);
    let bit_rate_code = buffer.read_bits2(5, false);
    buffer.skip_bits(8, false);
    let extra_channel = i32::from(buffer.read_bool(false)); // EXT_AUDIO
    buffer.skip_bits(1, false); // ASPF
    let has_lfe = buffer.read_bits2(2, false) > 0;
    buffer.skip_bits(1, false); // HFLAG
    if has_crc {
        buffer.skip_bits(16, false); // HCRC
    }
    buffer.skip_bits(7, false); // FILTS, VERNUM, CHIST
    let resolution_code = buffer.read_bits2(3, false);
    buffer.skip_bits(2, false); // SUMF, SUMS
    let dial_norm = i32::from(buffer.read_bits2(4, false));
    let Some(&bit_depth) = BIT_DEPTHS.get(usize::from(resolution_code)) else {
        return;
    };
    buffer.skip_bits(4, false); // SUBFS
    let channels = i32::from(buffer.read_bits2(3, false)) + 1; // PCHS

    stream.sample_rate = SAMPLE_RATES[usize::from(sample_rate_code)];
    stream.channel_count = channels + extra_channel;
    stream.lfe = i32::from(has_lfe);
    stream.bit_depth = bit_depth;
    stream.dial_norm = -dial_norm;
    if resolution_code & 1 == 1 {
        stream.audio_mode = TsAudioMode::Extended;
    }
    stream.base.bit_rate = BIT_RATES[usize::from(bit_rate_code)];
    match stream.base.bit_rate {
        OPEN if bitrate > 0 => {
            stream.base.bit_rate = bitrate;
            stream.base.is_vbr = false;
        }
        OPEN => {
            stream.base.bit_rate = 0;
            return;
        }
        VARIABLE | LOSSLESS => stream.base.is_vbr = true,
        _ => stream.base.is_vbr = false,
    }
    stream.base.is_initialized = true;
}

#[cfg(test)]
mod tests;
