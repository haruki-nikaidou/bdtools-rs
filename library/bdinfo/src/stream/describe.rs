//! Names and descriptions of streams.
//!
//! These strings are printed in the report, so every character of them is a
//! contract, odd ones included: a graphics description without a resolution
//! starts with its separator, and an embedded core of an unexpected type has an
//! empty label.

use std::fmt::Write as _;

use super::{
    HevcExtendedData, TsAspectRatio, TsAudioMode, TsAudioStream, TsChannelLayout, TsGraphicsStream,
    TsStream, TsStreamType, TsTextStream, TsVideoStream,
};

/// Name of a type that the stream's kind does not cover.
const UNKNOWN: &str = "UNKNOWN";

const SEPARATOR: &str = " / ";

impl TsStreamType {
    /// The type's identifier in the stream diagnostics.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Mpeg1Video => "MPEG1_VIDEO",
            Self::Mpeg2Video => "MPEG2_VIDEO",
            Self::AvcVideo => "AVC_VIDEO",
            Self::MvcVideo => "MVC_VIDEO",
            Self::HevcVideo => "HEVC_VIDEO",
            Self::Vc1Video => "VC1_VIDEO",
            Self::Mpeg1Audio => "MPEG1_AUDIO",
            Self::Mpeg2Audio => "MPEG2_AUDIO",
            Self::Mpeg2AacAudio => "MPEG2_AAC_AUDIO",
            Self::Mpeg4AacAudio => "MPEG4_AAC_AUDIO",
            Self::LpcmAudio => "LPCM_AUDIO",
            Self::Ac3Audio => "AC3_AUDIO",
            Self::Ac3PlusAudio => "AC3_PLUS_AUDIO",
            Self::Ac3PlusSecondaryAudio => "AC3_PLUS_SECONDARY_AUDIO",
            Self::Ac3TrueHdAudio => "AC3_TRUE_HD_AUDIO",
            Self::DtsAudio => "DTS_AUDIO",
            Self::DtsHdAudio => "DTS_HD_AUDIO",
            Self::DtsHdSecondaryAudio => "DTS_HD_SECONDARY_AUDIO",
            Self::DtsHdMasterAudio => "DTS_HD_MASTER_AUDIO",
            Self::PresentationGraphics => "PRESENTATION_GRAPHICS",
            Self::InteractiveGraphics => "INTERACTIVE_GRAPHICS",
            Self::Subtitle => "SUBTITLE",
        }
    }
}

impl TsVideoStream {
    /// The short codec name.
    #[must_use]
    pub const fn codec_short_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::Mpeg1Video => "MPEG-1",
            TsStreamType::Mpeg2Video => "MPEG-2",
            TsStreamType::AvcVideo => "AVC",
            TsStreamType::MvcVideo => "MVC",
            TsStreamType::HevcVideo => "HEVC",
            TsStreamType::Vc1Video => "VC-1",
            _ => UNKNOWN,
        }
    }

    /// The long codec name.
    #[must_use]
    pub const fn codec_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::Mpeg1Video => "MPEG-1 Video",
            TsStreamType::Mpeg2Video => "MPEG-2 Video",
            TsStreamType::AvcVideo => "MPEG-4 AVC Video",
            TsStreamType::MvcVideo => "MPEG-4 MVC Video",
            TsStreamType::HevcVideo => "MPEG-H HEVC Video",
            TsStreamType::Vc1Video => "VC-1 Video",
            _ => UNKNOWN,
        }
    }

    /// Eye, resolution, frame rate, aspect ratio, profile and HEVC details, as
    /// far as they are known.
    #[must_use]
    pub fn description(&self) -> String {
        let details = self.hevc_details(|data| data.extended_format_info.join(SEPARATOR));
        self.compose_description(&details)
    }

    /// [`description`](Self::description) with the mastering luminance given to
    /// four decimals; the report tables use it.
    #[must_use]
    pub fn full_description(&self) -> String {
        let details = self.hevc_details(|data| data.extended_format_info_exact().join(SEPARATOR));
        self.compose_description(&details)
    }

    fn hevc_details(&self, text: impl Fn(&HevcExtendedData) -> String) -> String {
        match &self.extended_data {
            Some(data) if self.base.stream_type == TsStreamType::HevcVideo => text(data),
            _ => String::new(),
        }
    }

    fn compose_description(&self, hevc_details: &str) -> String {
        let mut text = String::new();
        match self.base.base_view {
            Some(true) => text.push_str("Right Eye / "),
            Some(false) => text.push_str("Left Eye / "),
            None => {}
        }
        if self.height > 0 {
            let scan = if self.is_interlaced { 'i' } else { 'p' };
            let _ = write!(text, "{}{scan} / ", self.height);
        }
        let (enumerator, denominator) = (self.frame_rate_enumerator, self.frame_rate_denominator);
        if enumerator > 0 && denominator > 0 {
            if enumerator % denominator == 0 {
                let _ = write!(text, "{} fps / ", enumerator / denominator);
            } else {
                let rate = f64::from(enumerator) / f64::from(denominator);
                let _ = write!(text, "{rate:.3} fps / ");
            }
        }
        match self.aspect_ratio {
            TsAspectRatio::Aspect4_3 => text.push_str("4:3 / "),
            TsAspectRatio::Aspect16_9 => text.push_str("16:9 / "),
            TsAspectRatio::Aspect2_21 | TsAspectRatio::Unknown => {}
        }
        if let Some(profile) = &self.encoding_profile {
            text.push_str(profile);
            text.push_str(SEPARATOR);
        }
        text.push_str(hevc_details);
        if text.ends_with(SEPARATOR) {
            text.truncate(text.len() - SEPARATOR.len());
        }
        text
    }
}

impl TsAudioStream {
    fn is_extended(&self) -> bool {
        self.audio_mode == TsAudioMode::Extended
    }

    /// The short codec name.
    #[must_use]
    pub fn codec_short_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::Mpeg1Audio => "MP1",
            TsStreamType::Mpeg2Audio => "MP2",
            TsStreamType::Mpeg2AacAudio => "MPEG-2 AAC",
            TsStreamType::Mpeg4AacAudio => "MPEG-4 AAC",
            TsStreamType::LpcmAudio => "LPCM",
            TsStreamType::Ac3Audio if self.is_extended() => "AC3-EX",
            TsStreamType::Ac3Audio => "AC3",
            TsStreamType::Ac3PlusAudio | TsStreamType::Ac3PlusSecondaryAudio => "AC3+",
            TsStreamType::Ac3TrueHdAudio if self.has_extensions => "Atmos",
            TsStreamType::Ac3TrueHdAudio => "TrueHD",
            TsStreamType::DtsAudio if self.is_extended() => "DTS-ES",
            TsStreamType::DtsAudio => "DTS",
            TsStreamType::DtsHdAudio if self.has_extensions => "DTS:X HR",
            TsStreamType::DtsHdAudio => "DTS-HD HR",
            TsStreamType::DtsHdSecondaryAudio => "DTS Express",
            TsStreamType::DtsHdMasterAudio if self.has_extensions => "DTS:X MA",
            TsStreamType::DtsHdMasterAudio => "DTS-HD MA",
            _ => UNKNOWN,
        }
    }

    /// The long codec name. For MPEG audio and AAC this is the scanner's
    /// `ext_data`, or a fixed name while there is none.
    #[must_use]
    pub fn codec_name(&self) -> &str {
        match self.base.stream_type {
            TsStreamType::Mpeg1Audio => self.ext_data.as_deref().unwrap_or("MP1 Audio"),
            TsStreamType::Mpeg2Audio => self.ext_data.as_deref().unwrap_or("MP2 Audio"),
            TsStreamType::Mpeg2AacAudio => self.ext_data.as_deref().unwrap_or("MPEG-2 AAC"),
            TsStreamType::Mpeg4AacAudio => self.ext_data.as_deref().unwrap_or("MPEG-4 AAC"),
            TsStreamType::LpcmAudio => "LPCM Audio",
            TsStreamType::Ac3Audio if self.is_extended() => "Dolby Digital EX Audio",
            TsStreamType::Ac3Audio => "Dolby Digital Audio",
            TsStreamType::Ac3PlusAudio if self.has_extensions => "Dolby Digital Plus/Atmos Audio",
            TsStreamType::Ac3PlusAudio | TsStreamType::Ac3PlusSecondaryAudio => {
                "Dolby Digital Plus Audio"
            }
            TsStreamType::Ac3TrueHdAudio if self.has_extensions => "Dolby TrueHD/Atmos Audio",
            TsStreamType::Ac3TrueHdAudio => "Dolby TrueHD Audio",
            TsStreamType::DtsAudio if self.is_extended() => "DTS-ES Audio",
            TsStreamType::DtsAudio => "DTS Audio",
            TsStreamType::DtsHdAudio if self.has_extensions => "DTS:X High-Res Audio",
            TsStreamType::DtsHdAudio => "DTS-HD High-Res Audio",
            TsStreamType::DtsHdSecondaryAudio => "DTS Express",
            TsStreamType::DtsHdMasterAudio if self.has_extensions => "DTS:X Master Audio",
            TsStreamType::DtsHdMasterAudio => "DTS-HD Master Audio",
            _ => UNKNOWN,
        }
    }

    /// The channels as `5.1`, with `-EX` or `-ES` for matrixed back surround.
    /// While the channel count is unknown the layout code stands in for it.
    #[must_use]
    pub fn channel_description(&self) -> String {
        let mut text = if self.channel_count > 0 {
            format!("{}.{}", self.channel_count, self.lfe)
        } else {
            let assumed = match self.channel_layout {
                TsChannelLayout::ChannellayoutMono => "1.0",
                TsChannelLayout::ChannellayoutStereo => "2.0",
                TsChannelLayout::ChannellayoutMulti => "5.1",
                TsChannelLayout::ChannellayoutCombo | TsChannelLayout::Unknown => "",
            };
            assumed.to_owned()
        };
        if self.is_extended() {
            text.push_str(match self.base.stream_type {
                TsStreamType::Ac3Audio => "-EX",
                TsStreamType::DtsAudio
                | TsStreamType::DtsHdAudio
                | TsStreamType::DtsHdMasterAudio => "-ES",
                _ => "",
            });
        }
        text
    }

    /// Channels, sampling frequency, bit rate, bit depth, dialogue normalization,
    /// stereo mode and the core in parentheses, as far as they are known.
    #[must_use]
    pub fn description(&self) -> String {
        self.description_with_bit_rate(self.base.bit_rate)
    }

    /// [`description`](Self::description) with `bit_rate`, in bits per second, in
    /// place of the stream's own; the report tables pass the measured one.
    #[must_use]
    pub fn description_with_bit_rate(&self, bit_rate: i64) -> String {
        let mut text = self.channel_description();
        if self.sample_rate > 0 {
            let _ = write!(text, " / {} kHz", self.sample_rate / 1000);
        }
        if bit_rate > 0 {
            // A TrueHD stream is measured together with its AC-3 core.
            let core_bit_rate = match &self.core_stream {
                Some(core) if self.base.stream_type == TsStreamType::Ac3TrueHdAudio => {
                    core.base.bit_rate
                }
                _ => 0,
            };
            let kbps = round_kbps(bit_rate.wrapping_sub(core_bit_rate));
            let _ = write!(text, " / {kbps:5} kbps");
        }
        if self.bit_depth > 0 {
            let _ = write!(text, " / {}-bit", self.bit_depth);
        }
        if self.dial_norm != 0 {
            let _ = write!(text, " / DN {}dB", self.dial_norm);
        }
        if self.channel_count == 2 {
            text.push_str(match self.audio_mode {
                TsAudioMode::DualMono => " / Dual Mono",
                TsAudioMode::Surround => " / Dolby Surround",
                TsAudioMode::JointStereo => " / Joint Stereo",
                _ => "",
            });
        }
        if let Some(core) = &self.core_stream {
            let label = match core.base.stream_type {
                TsStreamType::Ac3Audio => "AC3 Embedded",
                TsStreamType::DtsAudio => "DTS Core",
                TsStreamType::Ac3PlusAudio => "DD+ Embedded",
                _ => "",
            };
            let _ = write!(text, " ({label}: {})", core.description());
        }
        text
    }
}

/// Bits per second to kbps, ties to even. A negative rate gives 0.
fn round_kbps(bit_rate: i64) -> u32 {
    (bit_rate as f64 / 1000.0).round_ties_even() as u32
}

impl TsGraphicsStream {
    /// The short codec name.
    #[must_use]
    pub const fn codec_short_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::PresentationGraphics => "PGS",
            TsStreamType::InteractiveGraphics => "IGS",
            _ => UNKNOWN,
        }
    }

    /// The long codec name.
    #[must_use]
    pub const fn codec_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::PresentationGraphics => "Presentation Graphics",
            TsStreamType::InteractiveGraphics => "Interactive Graphics",
            _ => UNKNOWN,
        }
    }

    /// Resolution and caption counts, as far as they are known.
    #[must_use]
    pub fn description(&self) -> String {
        let mut text = String::new();
        if self.width > 0 || self.height > 0 {
            let _ = write!(text, "{}x{}", self.width, self.height);
        }
        if self.captions > 0 {
            let plural = plural(self.captions);
            let _ = write!(text, " / {} Caption{plural}", self.captions);
        }
        if self.forced_captions > 0 {
            let count = self.forced_captions;
            let plural = plural(count);
            let _ = if self.captions > 0 {
                write!(text, " ({count} Forced Caption{plural})")
            } else {
                write!(text, " / {count} Forced Caption{plural}")
            };
        }
        text
    }
}

const fn plural(count: i32) -> &'static str {
    if count > 1 { "s" } else { "" }
}

impl TsTextStream {
    /// The short codec name.
    #[must_use]
    pub const fn codec_short_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::Subtitle => "SUB",
            _ => UNKNOWN,
        }
    }

    /// The long codec name.
    #[must_use]
    pub const fn codec_name(&self) -> &'static str {
        match self.base.stream_type {
            TsStreamType::Subtitle => "Subtitle",
            _ => UNKNOWN,
        }
    }

    /// Always empty; nothing is known about a text stream.
    #[must_use]
    pub const fn description(&self) -> String {
        String::new()
    }
}

impl TsStream {
    /// The short codec name.
    #[must_use]
    pub fn codec_short_name(&self) -> &'static str {
        match self {
            Self::Video(stream) => stream.codec_short_name(),
            Self::Audio(stream) => stream.codec_short_name(),
            Self::Graphics(stream) => stream.codec_short_name(),
            Self::Text(stream) => stream.codec_short_name(),
        }
    }

    /// The long codec name.
    #[must_use]
    pub fn codec_name(&self) -> &str {
        match self {
            Self::Video(stream) => stream.codec_name(),
            Self::Audio(stream) => stream.codec_name(),
            Self::Graphics(stream) => stream.codec_name(),
            Self::Text(stream) => stream.codec_name(),
        }
    }

    /// The codec name of the report's summary tables. It depends on the coding
    /// type alone, except that audio with extensions gets its own names.
    #[must_use]
    pub const fn codec_alt_name(&self) -> &'static str {
        let has_extensions = match self {
            Self::Audio(stream) => stream.has_extensions,
            _ => false,
        };
        match self.stream_type() {
            TsStreamType::Unknown => UNKNOWN,
            TsStreamType::Mpeg1Video => "MPEG-1",
            TsStreamType::Mpeg2Video => "MPEG-2",
            TsStreamType::AvcVideo => "AVC",
            TsStreamType::MvcVideo => "MVC",
            TsStreamType::HevcVideo => "HEVC",
            TsStreamType::Vc1Video => "VC-1",
            TsStreamType::Mpeg1Audio => "MP1",
            TsStreamType::Mpeg2Audio => "MP2",
            TsStreamType::Mpeg2AacAudio => "MPEG-2 AAC",
            TsStreamType::Mpeg4AacAudio => "MPEG-4 AAC",
            TsStreamType::LpcmAudio => "LPCM",
            TsStreamType::Ac3Audio => "DD AC3",
            TsStreamType::Ac3PlusAudio | TsStreamType::Ac3PlusSecondaryAudio => "DD AC3+",
            TsStreamType::Ac3TrueHdAudio if has_extensions => "Dolby Atmos",
            TsStreamType::Ac3TrueHdAudio => "Dolby TrueHD",
            TsStreamType::DtsAudio => "DTS",
            TsStreamType::DtsHdAudio if has_extensions => "DTS:X Hi-Res",
            TsStreamType::DtsHdAudio => "DTS-HD Hi-Res",
            TsStreamType::DtsHdSecondaryAudio => "DTS Express",
            TsStreamType::DtsHdMasterAudio if has_extensions => "DTS:X Master",
            TsStreamType::DtsHdMasterAudio => "DTS-HD Master",
            TsStreamType::PresentationGraphics => "PGS",
            TsStreamType::InteractiveGraphics => "IGS",
            TsStreamType::Subtitle => "SUB",
        }
    }

    /// What is known about the coded content.
    #[must_use]
    pub fn description(&self) -> String {
        match self {
            Self::Video(stream) => stream.description(),
            Self::Audio(stream) => stream.description(),
            Self::Graphics(stream) => stream.description(),
            Self::Text(stream) => stream.description(),
        }
    }

    /// [`description`](Self::description) as the report tables print it: video
    /// with the exact mastering luminance, audio with `measured_bit_rate` when
    /// that is positive.
    #[must_use]
    pub fn full_description(&self, measured_bit_rate: i64) -> String {
        match self {
            Self::Video(stream) => stream.full_description(),
            Self::Audio(stream) if measured_bit_rate > 0 => {
                stream.description_with_bit_rate(measured_bit_rate)
            }
            _ => self.description(),
        }
    }
}

#[cfg(test)]
mod tests;
