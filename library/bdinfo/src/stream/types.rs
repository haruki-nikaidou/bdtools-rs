//! Identifiers and coded fields of an elementary stream.
//!
//! Every enum keeps the numeric value the disc stores. `from_u8` maps a stored
//! value to its variant and everything undefined to `Unknown`.

use std::fmt;

/// Packet identifier of an elementary stream. It orders and prints like the
/// number it holds, including width and padding flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Pid(u16);

impl Pid {
    /// Wraps the 13-bit value of a transport packet header.
    #[must_use]
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// The raw value.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The part a stream plays in a presentation, and with it the variant of
/// [`TsStream`](super::TsStream) that models it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamKind {
    /// Not modelled.
    #[default]
    Unknown,
    /// Moving pictures.
    Video,
    /// Sound.
    Audio,
    /// Bitmap subtitles and menus.
    Graphics,
    /// Text subtitles.
    Text,
}

/// The `stream_coding_type` of an elementary stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsStreamType {
    /// Unset, or a code that is not listed here.
    #[default]
    Unknown = 0x00,
    /// MPEG-1 video.
    Mpeg1Video = 0x01,
    /// MPEG-2 video.
    Mpeg2Video = 0x02,
    /// MPEG-1 audio.
    Mpeg1Audio = 0x03,
    /// MPEG-2 audio.
    Mpeg2Audio = 0x04,
    /// MPEG-2 AAC.
    Mpeg2AacAudio = 0x0F,
    /// MPEG-4 AAC.
    Mpeg4AacAudio = 0x11,
    /// H.264.
    AvcVideo = 0x1B,
    /// H.264 multiview: the dependent view of a 3D title.
    MvcVideo = 0x20,
    /// H.265.
    HevcVideo = 0x24,
    /// Linear PCM.
    LpcmAudio = 0x80,
    /// Dolby Digital.
    Ac3Audio = 0x81,
    /// DTS.
    DtsAudio = 0x82,
    /// Dolby TrueHD.
    Ac3TrueHdAudio = 0x83,
    /// Dolby Digital Plus.
    Ac3PlusAudio = 0x84,
    /// DTS-HD High Resolution.
    DtsHdAudio = 0x85,
    /// DTS-HD Master Audio.
    DtsHdMasterAudio = 0x86,
    /// Presentation graphics: bitmap subtitles.
    PresentationGraphics = 0x90,
    /// Interactive graphics: menus.
    InteractiveGraphics = 0x91,
    /// Text subtitles.
    Subtitle = 0x92,
    /// Dolby Digital Plus as a secondary track.
    Ac3PlusSecondaryAudio = 0xA1,
    /// DTS Express as a secondary track.
    DtsHdSecondaryAudio = 0xA2,
    /// VC-1.
    Vc1Video = 0xEA,
}

impl TsStreamType {
    /// The type stored as `value`.
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            0x01 => Self::Mpeg1Video,
            0x02 => Self::Mpeg2Video,
            0x03 => Self::Mpeg1Audio,
            0x04 => Self::Mpeg2Audio,
            0x0F => Self::Mpeg2AacAudio,
            0x11 => Self::Mpeg4AacAudio,
            0x1B => Self::AvcVideo,
            0x20 => Self::MvcVideo,
            0x24 => Self::HevcVideo,
            0x80 => Self::LpcmAudio,
            0x81 => Self::Ac3Audio,
            0x82 => Self::DtsAudio,
            0x83 => Self::Ac3TrueHdAudio,
            0x84 => Self::Ac3PlusAudio,
            0x85 => Self::DtsHdAudio,
            0x86 => Self::DtsHdMasterAudio,
            0x90 => Self::PresentationGraphics,
            0x91 => Self::InteractiveGraphics,
            0x92 => Self::Subtitle,
            0xA1 => Self::Ac3PlusSecondaryAudio,
            0xA2 => Self::DtsHdSecondaryAudio,
            0xEA => Self::Vc1Video,
            _ => Self::Unknown,
        }
    }

    /// The stored value, `0x00` for `Unknown`.
    #[must_use]
    pub const fn value(self) -> u8 {
        self as u8
    }

    /// The kind of stream this type codes. All other classification goes through
    /// this function.
    #[must_use]
    pub const fn kind(self) -> StreamKind {
        match self {
            Self::Unknown => StreamKind::Unknown,
            Self::Mpeg1Video
            | Self::Mpeg2Video
            | Self::AvcVideo
            | Self::MvcVideo
            | Self::HevcVideo
            | Self::Vc1Video => StreamKind::Video,
            Self::Mpeg1Audio
            | Self::Mpeg2Audio
            | Self::Mpeg2AacAudio
            | Self::Mpeg4AacAudio
            | Self::LpcmAudio
            | Self::Ac3Audio
            | Self::DtsAudio
            | Self::Ac3TrueHdAudio
            | Self::Ac3PlusAudio
            | Self::DtsHdAudio
            | Self::DtsHdMasterAudio
            | Self::Ac3PlusSecondaryAudio
            | Self::DtsHdSecondaryAudio => StreamKind::Audio,
            Self::PresentationGraphics | Self::InteractiveGraphics => StreamKind::Graphics,
            Self::Subtitle => StreamKind::Text,
        }
    }

    /// Whether this is a video type.
    #[must_use]
    pub const fn is_video(self) -> bool {
        matches!(self.kind(), StreamKind::Video)
    }

    /// Whether this is an audio type.
    #[must_use]
    pub const fn is_audio(self) -> bool {
        matches!(self.kind(), StreamKind::Audio)
    }

    /// Whether this is a graphics type.
    #[must_use]
    pub const fn is_graphics(self) -> bool {
        matches!(self.kind(), StreamKind::Graphics)
    }

    /// Whether this is the text subtitle type.
    #[must_use]
    pub const fn is_text(self) -> bool {
        matches!(self.kind(), StreamKind::Text)
    }
}

/// Picture height and scan type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsVideoFormat {
    /// Unset or undefined.
    #[default]
    Unknown = 0,
    /// 480 lines, interlaced.
    Videoformat480i = 1,
    /// 576 lines, interlaced.
    Videoformat576i = 2,
    /// 480 lines, progressive.
    Videoformat480p = 3,
    /// 1080 lines, interlaced.
    Videoformat1080i = 4,
    /// 720 lines, progressive.
    Videoformat720p = 5,
    /// 1080 lines, progressive.
    Videoformat1080p = 6,
    /// 576 lines, progressive.
    Videoformat576p = 7,
    /// 2160 lines, progressive.
    Videoformat2160p = 8,
}

impl TsVideoFormat {
    /// The format stored as `value`.
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Videoformat480i,
            2 => Self::Videoformat576i,
            3 => Self::Videoformat480p,
            4 => Self::Videoformat1080i,
            5 => Self::Videoformat720p,
            6 => Self::Videoformat1080p,
            7 => Self::Videoformat576p,
            8 => Self::Videoformat2160p,
            _ => Self::Unknown,
        }
    }
}

/// Frames per second. The value 5 is not defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsFrameRate {
    /// Unset or undefined.
    #[default]
    Unknown = 0,
    /// 24000/1001.
    Framerate23_976 = 1,
    /// 24.
    Framerate24 = 2,
    /// 25.
    Framerate25 = 3,
    /// 30000/1001.
    Framerate29_97 = 4,
    /// 50.
    Framerate50 = 6,
    /// 60000/1001.
    Framerate59_94 = 7,
}

impl TsFrameRate {
    /// The frame rate stored as `value`.
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Framerate23_976,
            2 => Self::Framerate24,
            3 => Self::Framerate25,
            4 => Self::Framerate29_97,
            6 => Self::Framerate50,
            7 => Self::Framerate59_94,
            _ => Self::Unknown,
        }
    }
}

/// Display aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsAspectRatio {
    /// Unset or undefined.
    #[default]
    Unknown = 0,
    /// 4:3.
    Aspect4_3 = 2,
    /// 16:9.
    Aspect16_9 = 3,
    /// 2.21:1.
    Aspect2_21 = 4,
}

impl TsAspectRatio {
    /// The aspect ratio stored as `value`.
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            2 => Self::Aspect4_3,
            3 => Self::Aspect16_9,
            4 => Self::Aspect2_21,
            _ => Self::Unknown,
        }
    }
}

/// Channel arrangement as the disc metadata states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsChannelLayout {
    /// Unset or undefined.
    #[default]
    Unknown = 0,
    /// One channel.
    ChannellayoutMono = 1,
    /// Two channels.
    ChannellayoutStereo = 3,
    /// More than two channels.
    ChannellayoutMulti = 6,
    /// A stereo core with a multichannel extension.
    ChannellayoutCombo = 12,
}

impl TsChannelLayout {
    /// The layout stored as `value`.
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::ChannellayoutMono,
            3 => Self::ChannellayoutStereo,
            6 => Self::ChannellayoutMulti,
            12 => Self::ChannellayoutCombo,
            _ => Self::Unknown,
        }
    }
}

/// Audio sampling frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsSampleRate {
    /// Unset or undefined.
    #[default]
    Unknown = 0,
    /// 48 kHz.
    Samplerate48 = 1,
    /// 96 kHz.
    Samplerate96 = 4,
    /// 192 kHz.
    Samplerate192 = 5,
    /// 48 kHz core, 192 kHz extension.
    Samplerate48_192 = 12,
    /// 48 kHz core, 96 kHz extension.
    Samplerate48_96 = 14,
}

impl TsSampleRate {
    /// The sampling frequency stored as `value`.
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Samplerate48,
            4 => Self::Samplerate96,
            5 => Self::Samplerate192,
            12 => Self::Samplerate48_192,
            14 => Self::Samplerate48_96,
            _ => Self::Unknown,
        }
    }
}

/// Channel mode found by a codec scanner; not a field of the disc metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TsAudioMode {
    /// Not signalled.
    #[default]
    Unknown = 0,
    /// Two independent mono channels.
    DualMono = 1,
    /// Plain stereo.
    Stereo = 2,
    /// Stereo with matrixed Dolby Surround.
    Surround = 3,
    /// Matrixed back surround: AC3-EX or DTS-ES.
    Extended = 4,
    /// Jointly coded stereo.
    JointStereo = 5,
    /// One channel.
    Mono = 6,
}

#[cfg(test)]
mod tests;
