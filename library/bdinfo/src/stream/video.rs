//! Video streams.

use super::{TsAspectRatio, TsFrameRate, TsStreamBase, TsVideoFormat};

/// Prefix of the format entry that carries the mastering luminance.
const LUMINANCE_LABEL: &str = "Mastering display luminance: ";

/// What the HEVC scanner found beyond the encoding profile.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HevcExtendedData {
    /// Chroma format, bit depth, colour and HDR entries, in display order.
    pub extended_format_info: Vec<String>,
    /// The mastering luminance with four decimals on both bounds; empty when
    /// none was signalled.
    pub mastering_display_luminance_exact: String,
}

impl HevcExtendedData {
    /// [`extended_format_info`](Self::extended_format_info) with the mastering
    /// luminance replaced by its four-decimal form.
    #[must_use]
    pub fn extended_format_info_exact(&self) -> Vec<String> {
        let exact = &self.mastering_display_luminance_exact;
        self.extended_format_info
            .iter()
            .map(|entry| {
                if entry.starts_with(LUMINANCE_LABEL) && !exact.is_empty() {
                    format!("{LUMINANCE_LABEL}{exact}")
                } else {
                    entry.clone()
                }
            })
            .collect()
    }
}

/// A video stream.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TsVideoStream {
    /// Members common to all kinds.
    pub base: TsStreamBase,
    /// Picture width in pixels.
    pub width: i32,
    /// Picture height in pixels; follows the video format.
    pub height: i32,
    /// Scan type; follows the video format.
    pub is_interlaced: bool,
    /// Numerator of the frame rate; follows the frame rate code.
    pub frame_rate_enumerator: i32,
    /// Denominator of the frame rate; follows the frame rate code.
    pub frame_rate_denominator: i32,
    /// Display aspect ratio.
    pub aspect_ratio: TsAspectRatio,
    /// Profile and level text from the codec scanner.
    pub encoding_profile: Option<String>,
    /// Colour and HDR details; only HEVC streams have them.
    pub extended_data: Option<HevcExtendedData>,
    video_format: TsVideoFormat,
    frame_rate: TsFrameRate,
}

impl TsVideoStream {
    /// The video format code.
    #[must_use]
    pub const fn video_format(&self) -> TsVideoFormat {
        self.video_format
    }

    /// Sets the video format and the height and scan type it stands for.
    /// `Unknown` leaves those two as they are.
    pub const fn set_video_format(&mut self, value: TsVideoFormat) {
        self.video_format = value;
        let (height, is_interlaced) = match value {
            TsVideoFormat::Unknown => return,
            TsVideoFormat::Videoformat480i => (480, true),
            TsVideoFormat::Videoformat480p => (480, false),
            TsVideoFormat::Videoformat576i => (576, true),
            TsVideoFormat::Videoformat576p => (576, false),
            TsVideoFormat::Videoformat720p => (720, false),
            TsVideoFormat::Videoformat1080i => (1080, true),
            TsVideoFormat::Videoformat1080p => (1080, false),
            TsVideoFormat::Videoformat2160p => (2160, false),
        };
        self.height = height;
        self.is_interlaced = is_interlaced;
    }

    /// The frame rate code.
    #[must_use]
    pub const fn frame_rate(&self) -> TsFrameRate {
        self.frame_rate
    }

    /// Sets the frame rate code and the fraction it stands for. `Unknown` leaves
    /// the fraction as it is.
    pub const fn set_frame_rate(&mut self, value: TsFrameRate) {
        self.frame_rate = value;
        let (enumerator, denominator) = match value {
            TsFrameRate::Unknown => return,
            TsFrameRate::Framerate23_976 => (24_000, 1001),
            TsFrameRate::Framerate24 => (24_000, 1000),
            TsFrameRate::Framerate25 => (25_000, 1000),
            TsFrameRate::Framerate29_97 => (30_000, 1001),
            TsFrameRate::Framerate50 => (50_000, 1000),
            TsFrameRate::Framerate59_94 => (60_000, 1001),
        };
        self.frame_rate_enumerator = enumerator;
        self.frame_rate_denominator = denominator;
    }

    /// The same stream before any packet was counted; see
    /// [`TsStreamBase::reset_copy`].
    #[must_use]
    pub fn ts_clone(&self) -> Self {
        // All fields are listed so that a new one forces a decision here.
        Self {
            base: self.base.reset_copy(),
            width: self.width,
            height: self.height,
            is_interlaced: self.is_interlaced,
            frame_rate_enumerator: self.frame_rate_enumerator,
            frame_rate_denominator: self.frame_rate_denominator,
            aspect_ratio: self.aspect_ratio,
            encoding_profile: self.encoding_profile.clone(),
            extended_data: self.extended_data.clone(),
            video_format: self.video_format,
            frame_rate: self.frame_rate,
        }
    }
}

#[cfg(test)]
mod tests;
