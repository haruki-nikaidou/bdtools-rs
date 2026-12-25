//! MPEG audio, layers I to III.

use crate::bits::BitBuffer;
use crate::stream::{TsAudioMode, TsAudioStream};

/// kbps by version, layer and `bitrate_index`, in the order of the codes: version
/// 2.5, reserved, 2, 1; layer reserved, III, II, I.
const BIT_RATES: [[[i64; 16]; 4]; 4] = [
    LOW_BIT_RATES,
    [[0; 16]; 4],
    LOW_BIT_RATES,
    [
        [0; 16],
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
        ],
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 0,
        ],
        [
            0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 0,
        ],
    ],
];

/// The rates that versions 2 and 2.5 share.
const LOW_BIT_RATES: [[i64; 16]; 4] = [
    [0; 16],
    [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ],
    [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ],
    [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256, 0,
    ],
];

/// Hz by version and `sampling_frequency`.
const SAMPLE_RATES: [[i32; 4]; 4] = [
    [11_025, 12_000, 8_000, 0],
    [0; 4],
    [22_050, 24_000, 16_000, 0],
    [44_100, 48_000, 32_000, 0],
];

const VERSIONS: [&str; 4] = ["MPEG 2.5", "Unknown MPEG", "MPEG 2", "MPEG 1"];

const LAYERS: [&str; 4] = ["Unknown Layer", "Layer III", "Layer II", "Layer I"];

/// Channel count and mode by `mode`.
const CHANNELS: [(i32, TsAudioMode); 4] = [
    (2, TsAudioMode::Stereo),
    (2, TsAudioMode::JointStereo),
    (2, TsAudioMode::DualMono),
    (1, TsAudioMode::Mono),
];

/// Reads the frame header at the start of the access unit. Never sets the tag.
pub fn scan(stream: &mut TsAudioStream, buffer: &mut BitBuffer, _tag: &mut Option<String>) {
    if stream.base.is_initialized || buffer.read_bits2(11, false) != 0x7FF {
        return;
    }
    let version = usize::from(buffer.read_bits2(2, false));
    let layer = usize::from(buffer.read_bits2(2, false));
    buffer.skip_bits(1, false); // protection_bit
    let bit_rate_index = usize::from(buffer.read_bits2(4, false));
    let sample_rate_index = usize::from(buffer.read_bits2(2, false));
    buffer.skip_bits(2, false); // padding_bit, private_bit
    let mode = usize::from(buffer.read_bits2(2, false));

    stream.base.bit_rate = BIT_RATES[version][layer][bit_rate_index] * 1000;
    stream.sample_rate = SAMPLE_RATES[version][sample_rate_index];
    (stream.channel_count, stream.audio_mode) = CHANNELS[mode];
    stream.lfe = 0;
    stream.ext_data = Some(format!("{} {}", VERSIONS[version], LAYERS[layer]));
    stream.base.is_vbr = false;
    stream.base.is_initialized = true;
}

#[cfg(test)]
mod tests;
