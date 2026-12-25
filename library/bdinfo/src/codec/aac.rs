//! MPEG-2 and MPEG-4 AAC.

use crate::bits::BitBuffer;
use crate::stream::{TsAudioMode, TsAudioStream};

/// Hz by `sampling_frequency_index`; the last three are reserved.
const SAMPLE_RATES: [i32; 16] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350, 0, 0, 0,
];

/// Full-range channels, low-frequency channels and mode by
/// `channel_configuration`.
const CHANNELS: [(i32, i32, TsAudioMode); 8] = [
    (0, 0, TsAudioMode::Unknown),
    (1, 0, TsAudioMode::Mono),
    (2, 0, TsAudioMode::Stereo),
    (3, 0, TsAudioMode::Extended),
    (4, 0, TsAudioMode::Surround),
    (5, 0, TsAudioMode::Surround),
    (6, 0, TsAudioMode::Surround),
    (7, 1, TsAudioMode::Surround),
];

/// Name by audio object type less one. An ADTS header can only state the first
/// four.
const fn profile_name(profile: u16) -> &'static str {
    match profile {
        0 => "AAC Main",
        1 => "AAC LC",
        2 => "AAC SSR",
        3 => "AAC LTP",
        16 => "ER AAC LC",
        18 => "ER AAC LTP",
        36 => "SLS",
        _ => "",
    }
}

/// Reads the ADTS header at the start of the access unit. Never sets the tag.
pub fn scan(stream: &mut TsAudioStream, buffer: &mut BitBuffer, _tag: &mut Option<String>) {
    if stream.base.is_initialized || buffer.read_bits2(12, false) != 0xFFF {
        return;
    }
    let is_mpeg2 = buffer.read_bool(false);
    buffer.skip_bits(3, false); // layer, protection_absent
    let profile = buffer.read_bits2(2, false);
    let sample_rate_index = buffer.read_bits2(4, false);
    buffer.skip_bits(1, false); // private_bit
    let channel_configuration = buffer.read_bits2(3, false);

    stream.sample_rate = SAMPLE_RATES[usize::from(sample_rate_index)];
    (stream.channel_count, stream.lfe, stream.audio_mode) =
        CHANNELS[usize::from(channel_configuration)];
    let standard = if is_mpeg2 { "MPEG-2" } else { "MPEG-4" };
    stream.ext_data = Some(format!("{standard} {}", profile_name(profile)));
    stream.base.is_vbr = true;
    stream.base.is_initialized = true;
}

#[cfg(test)]
mod tests;
