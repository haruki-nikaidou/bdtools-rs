//! Audio streams.

use super::{TsAudioMode, TsChannelLayout, TsSampleRate, TsStreamBase};

/// An audio stream.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TsAudioStream {
    /// Members common to all kinds.
    pub base: TsStreamBase,
    /// Sampling frequency in Hz.
    pub sample_rate: i32,
    /// Number of full-range channels.
    pub channel_count: i32,
    /// Bits per sample.
    pub bit_depth: i32,
    /// Number of low-frequency channels.
    pub lfe: i32,
    /// Dialogue normalization in dB; 0 when not signalled.
    pub dial_norm: i32,
    /// Whether the stream carries Atmos or DTS:X objects.
    pub has_extensions: bool,
    /// Channel mode.
    pub audio_mode: TsAudioMode,
    /// Channel arrangement from the disc metadata, shown while no channel count
    /// is known.
    pub channel_layout: TsChannelLayout,
    /// Codec name composed by the scanner; MPEG audio and AAC only.
    pub ext_data: Option<String>,
    /// The stream that players without support for this codec decode instead,
    /// such as the AC-3 frames interleaved with TrueHD.
    pub core_stream: Option<Box<Self>>,
}

impl TsAudioStream {
    /// Sampling frequency in Hz; the extension's where core and extension differ,
    /// 0 for `Unknown`.
    #[must_use]
    pub const fn convert_sample_rate(sample_rate: TsSampleRate) -> i32 {
        match sample_rate {
            TsSampleRate::Unknown => 0,
            TsSampleRate::Samplerate48 => 48_000,
            TsSampleRate::Samplerate96 | TsSampleRate::Samplerate48_96 => 96_000,
            TsSampleRate::Samplerate192 | TsSampleRate::Samplerate48_192 => 192_000,
        }
    }

    /// The same stream before any packet was counted; see
    /// [`TsStreamBase::reset_copy`]. The core is copied the same way, and
    /// `has_extensions` is dropped.
    #[must_use]
    pub fn ts_clone(&self) -> Self {
        // All fields are listed so that a new one forces a decision here.
        Self {
            base: self.base.reset_copy(),
            sample_rate: self.sample_rate,
            channel_count: self.channel_count,
            bit_depth: self.bit_depth,
            lfe: self.lfe,
            dial_norm: self.dial_norm,
            has_extensions: false,
            audio_mode: self.audio_mode,
            channel_layout: self.channel_layout,
            ext_data: self.ext_data.clone(),
            core_stream: self
                .core_stream
                .as_ref()
                .map(|core| Box::new(core.ts_clone())),
        }
    }
}

#[cfg(test)]
mod tests;
