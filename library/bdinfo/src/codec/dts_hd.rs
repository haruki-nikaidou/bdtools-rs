//! DTS-HD Master Audio, High Resolution and Express, with DTS:X.
//!
//! A DTS-HD stream alternates between frames of a DTS core and extension
//! substreams. Only the first asset of a substream is read.

use super::{dts, scan_embedded_core};
use crate::bits::BitBuffer;
use crate::stream::{TsAudioMode, TsAudioStream, TsStreamType};

const SYNC: u32 = 0x6458_2025;

/// Hz by `nuMaxSampleRate`.
const SAMPLE_RATES: [i32; 16] = [
    8_000, 16_000, 32_000, 64_000, 128_000, 22_050, 44_100, 88_200, 176_400, 352_800, 12_000,
    24_000, 48_000, 96_000, 192_000, 384_000,
];

/// The two low-frequency positions of the speaker activity mask.
const LFE_MASKS: [u32; 2] = [0x0008, 0x1000];

/// Reads an access unit as an extension substream, or as a core frame when it has
/// no extension sync word; the tag becomes `HD` or `CORE`.
///
/// `bitrate` is the measured rate in bits per second. All types but Master Audio
/// take it over, and stay uninitialized while it is 0.
pub fn scan(
    stream: &mut TsAudioStream,
    buffer: &mut BitBuffer,
    bitrate: i64,
    tag: &mut Option<String>,
) {
    let has_core = matches!(&stream.core_stream, Some(core) if core.base.is_initialized);
    let is_express = stream.base.stream_type == TsStreamType::DtsHdSecondaryAudio;
    if stream.base.is_initialized && (is_express || has_core) {
        return;
    }

    if !buffer.find_sync32(SYNC) {
        *tag = Some("CORE".to_owned());
        scan_embedded_core(stream, buffer, TsStreamType::DtsAudio, |core, buffer| {
            dts::scan(core, buffer, bitrate, tag);
        });
        return;
    }
    *tag = Some("HD".to_owned());
    read_substream(stream, buffer);
    if !stream.has_extensions {
        stream.has_extensions = has_dts_x(buffer);
    }

    if stream.channel_count == 5
        && matches!(&stream.core_stream, Some(core) if core.audio_mode == TsAudioMode::Extended)
    {
        stream.audio_mode = TsAudioMode::Extended;
    }
    if stream.base.stream_type == TsStreamType::DtsHdMasterAudio {
        stream.base.is_vbr = true;
        stream.base.is_initialized = true;
    } else if bitrate > 0 {
        let core_bit_rate = match &stream.core_stream {
            Some(core) => core.base.bit_rate,
            None => 0,
        };
        stream.base.bit_rate = bitrate.wrapping_add(core_bit_rate);
        stream.base.is_vbr = false;
        stream.base.is_initialized = true;
    }
}

/// Reads the substream header and the descriptor of the first asset, from behind
/// the sync word on.
fn read_substream(stream: &mut TsAudioStream, buffer: &mut BitBuffer) {
    buffer.skip_bits(8, false); // UserDefinedBits
    let substream_index = usize::from(buffer.read_bits2(2, false));
    let has_long_sizes = buffer.read_bool(false); // bHeaderSizeType
    buffer.skip_bits(if has_long_sizes { 32 } else { 24 }, false);

    let has_static_fields = buffer.read_bool(false);
    let asset_count = if has_static_fields {
        skip_static_fields(buffer, substream_index)
    } else {
        1
    };
    for _ in 0..asset_count {
        buffer.skip_bits(if has_long_sizes { 20 } else { 16 }, false); // nuAssetFsize
    }
    buffer.skip_bits(12, false); // nuAssetDescriptFsize, nuAssetIndex
    if has_static_fields {
        read_asset_static_fields(stream, buffer);
    }
}

/// Skips the static fields of the substream header and returns the number of
/// assets they state.
fn skip_static_fields(buffer: &mut BitBuffer, substream_index: usize) -> u16 {
    buffer.skip_bits(5, false); // nuRefClockCode, nuExSSFrameDurationCode
    if buffer.read_bool(false) {
        buffer.skip_bits(36, false); // nuTimeStamp
    }
    let presentation_count = buffer.read_bits2(3, false) + 1;
    let asset_count = buffer.read_bits2(3, false) + 1;
    for _ in 0..presentation_count {
        buffer.skip_bits(substream_index + 1, false); // nuActiveExSSMask
    }
    for _ in 0..presentation_count {
        // nuActiveAssetMask, for every other substream
        buffer.skip_bits((substream_index / 2 + 1) * 8, false);
    }
    if buffer.read_bool(false) {
        buffer.skip_bits(2, false); // nuMixMetadataAdjLevel
        let mask_width = usize::from(buffer.read_bits2(2, false)) * 4 + 4;
        let configuration_count = buffer.read_bits2(2, false) + 1;
        for _ in 0..configuration_count {
            buffer.skip_bits(mask_width, false); // nuMixOutChMask
        }
    }
    asset_count
}

/// Reads sampling frequency, bit depth and channels from the static fields of an
/// asset descriptor.
fn read_asset_static_fields(stream: &mut TsAudioStream, buffer: &mut BitBuffer) {
    if buffer.read_bool(false) {
        buffer.skip_bits(4, false); // nuAssetTypeDescriptor
    }
    if buffer.read_bool(false) {
        buffer.skip_bits(24, false); // LanguageDescriptor
    }
    if buffer.read_bool(false) {
        let text_length = usize::from(buffer.read_bits2(10, false)) + 1;
        buffer.skip_bits(text_length * 8, false); // InfoTextString
    }
    stream.bit_depth = i32::from(buffer.read_bits2(5, false)) + 1;
    stream.sample_rate = SAMPLE_RATES[usize::from(buffer.read_bits2(4, false))];
    let channels = i32::from(buffer.read_bits2(8, false)) + 1;
    let mut speaker_mask = 0;
    if buffer.read_bool(false) {
        if channels > 2 {
            buffer.skip_bits(1, false); // bEmbeddedStereoFlag
        }
        if channels > 6 {
            buffer.skip_bits(1, false); // bEmbeddedSixChFlag
        }
        if buffer.read_bool(false) {
            let mask_width = usize::from(buffer.read_bits2(2, false)) * 4 + 4;
            speaker_mask = buffer.read_bits4(mask_width, false);
        }
    }
    stream.lfe = 0;
    for mask in LFE_MASKS {
        if speaker_mask & mask != 0 {
            stream.lfe += 1;
        }
    }
    stream.channel_count = channels - stream.lfe;
}

/// Looks for the sync word of one of the coding components and, behind that, for
/// the one of DTS:X. All are byte-aligned.
fn has_dts_x(buffer: &mut BitBuffer) -> bool {
    let mut word = 0_u32;
    let mut in_component = false;
    for _ in buffer.position()..buffer.length() {
        word = word << 8 | u32::from(buffer.read_byte(false));
        if in_component {
            // The last two are the IMAX variant, whose lowest bit is free.
            if matches!(word, 0x0200_0850 | 0xF140_00D0 | 0xF140_00D1) {
                return true;
            }
        } else if matches!(
            word,
            0x41A2_9547 // XLL
                | 0x655E_315E // XBR
                | 0x0A80_1921 // XSA
                | 0x1D95_F262 // X96
                | 0x4700_4A03 // XXCH
                | 0x5A5A_5A5A // XCH
        ) {
            in_component = true;
            word = 0;
        }
    }
    false
}

#[cfg(test)]
mod tests;
