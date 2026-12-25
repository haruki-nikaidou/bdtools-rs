//! Model of the elementary streams in a clip.
//!
//! The clip and playlist parsers describe a stream by its coded fields, from
//! which [`coded_stream`] builds a [`TsStream`]. The demuxer adds counters and bit
//! rates, the codec scanners add what only the payload tells, and `describe`
//! derives the texts of the report from all of it.

mod audio;
mod describe;
mod graphics;
mod types;
mod video;

pub use audio::TsAudioStream;
pub use graphics::{PgsFrame, TsGraphicsStream, TsTextStream};
pub use types::{
    Pid, StreamKind, TsAspectRatio, TsAudioMode, TsChannelLayout, TsFrameRate, TsSampleRate,
    TsStreamType, TsVideoFormat,
};
pub use video::{HevcExtendedData, TsVideoStream};

use crate::language;

/// A descriptor from the program map table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsDescriptor {
    /// Descriptor tag.
    pub name: u8,
    /// Descriptor payload.
    pub value: Vec<u8>,
}

impl TsDescriptor {
    /// A descriptor with `length` zero bytes, to be filled by the parser.
    #[must_use]
    pub fn new(name: u8, length: u8) -> Self {
        Self {
            name,
            value: vec![0; usize::from(length)],
        }
    }
}

/// Members common to all kinds of streams.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TsStreamBase {
    /// Packet identifier.
    pub pid: Pid,
    /// Coding type.
    pub stream_type: TsStreamType,
    /// Descriptors of the program map table; `None` until the demuxer saw them.
    pub descriptors: Option<Vec<TsDescriptor>>,
    /// Bits per second over the whole stream.
    pub bit_rate: i64,
    /// Bits per second over the time in which the stream had data.
    pub active_bit_rate: i64,
    /// Whether the bit rate varies and has to be measured.
    pub is_vbr: bool,
    /// Whether the codec scanner has read all it needs.
    pub is_initialized: bool,
    /// Whether the playlist does not list the stream.
    pub is_hidden: bool,
    /// Payload bytes counted.
    pub payload_bytes: u64,
    /// Transport packets counted.
    pub packet_count: u64,
    /// Seconds in which the stream had data.
    pub packet_seconds: f64,
    /// Camera angle; 0 is the main one.
    pub angle_index: i32,
    /// For 3D video, whether this is the right eye's view.
    pub base_view: Option<bool>,
    /// English language name; follows the language code.
    pub language_name: Option<String>,
    language_code: Option<String>,
}

impl TsStreamBase {
    /// The ISO 639-2 language code.
    #[must_use]
    pub fn language_code(&self) -> Option<&str> {
        self.language_code.as_deref()
    }

    /// Sets the language code and its name.
    pub fn set_language_code(&mut self, code: &str) {
        self.language_name = Some(language::name(code).to_owned());
        self.language_code = Some(code.to_owned());
    }

    /// Size of the counted packets in bytes, including their 4-byte arrival
    /// timestamps.
    #[must_use]
    pub const fn packet_size(&self) -> u64 {
        self.packet_count.wrapping_mul(192)
    }

    /// A copy that keeps what the stream is and drops what was counted: identity,
    /// language, descriptors, `bit_rate`, `is_vbr` and `is_initialized` stay,
    /// everything else starts over. The language name is looked up again.
    #[must_use]
    pub fn reset_copy(&self) -> Self {
        let mut copy = Self {
            pid: self.pid,
            stream_type: self.stream_type,
            descriptors: self.descriptors.clone(),
            bit_rate: self.bit_rate,
            is_vbr: self.is_vbr,
            is_initialized: self.is_initialized,
            ..Self::default()
        };
        if let Some(code) = self.language_code() {
            copy.set_language_code(code);
        }
        copy
    }

    /// Whether the coding type is a video type.
    #[must_use]
    pub const fn is_video_stream(&self) -> bool {
        self.stream_type.is_video()
    }

    /// Whether the coding type is an audio type.
    #[must_use]
    pub const fn is_audio_stream(&self) -> bool {
        self.stream_type.is_audio()
    }

    /// Whether the coding type is a graphics type.
    #[must_use]
    pub const fn is_graphics_stream(&self) -> bool {
        self.stream_type.is_graphics()
    }

    /// Whether the coding type is the text subtitle type.
    #[must_use]
    pub const fn is_text_stream(&self) -> bool {
        self.stream_type.is_text()
    }
}

/// An elementary stream.
#[derive(Debug, Clone, PartialEq)]
pub enum TsStream {
    /// Video.
    Video(TsVideoStream),
    /// Audio.
    Audio(TsAudioStream),
    /// Bitmap subtitles or menus.
    Graphics(TsGraphicsStream),
    /// Text subtitles.
    Text(TsTextStream),
}

impl TsStream {
    /// The members common to all kinds.
    #[must_use]
    pub const fn base(&self) -> &TsStreamBase {
        match self {
            Self::Video(stream) => &stream.base,
            Self::Audio(stream) => &stream.base,
            Self::Graphics(stream) => &stream.base,
            Self::Text(stream) => &stream.base,
        }
    }

    /// Mutable access to the members common to all kinds.
    pub const fn base_mut(&mut self) -> &mut TsStreamBase {
        match self {
            Self::Video(stream) => &mut stream.base,
            Self::Audio(stream) => &mut stream.base,
            Self::Graphics(stream) => &mut stream.base,
            Self::Text(stream) => &mut stream.base,
        }
    }

    /// The packet identifier.
    #[must_use]
    pub const fn pid(&self) -> Pid {
        self.base().pid
    }

    /// The coding type.
    #[must_use]
    pub const fn stream_type(&self) -> TsStreamType {
        self.base().stream_type
    }

    /// The same stream before any packet was counted; see
    /// [`TsStreamBase::reset_copy`]. A playlist takes such a copy of a clip's
    /// stream to count for itself.
    #[must_use]
    pub fn ts_clone(&self) -> Self {
        match self {
            Self::Video(stream) => Self::Video(stream.ts_clone()),
            Self::Audio(stream) => Self::Audio(stream.ts_clone()),
            Self::Graphics(stream) => Self::Graphics(stream.ts_clone()),
            Self::Text(stream) => Self::Text(stream.ts_clone()),
        }
    }
}

impl TsStreamType {
    /// An empty stream of this type's kind, as the demuxer registers it for an
    /// entry of the program map table. PID and coding type are left unset.
    ///
    /// Unlike [`coded_stream`] this accepts MVC: the dependent view of a 3D title
    /// is known only from the transport stream.
    #[must_use]
    pub fn default_stream(self) -> Option<TsStream> {
        match self.kind() {
            StreamKind::Unknown => None,
            StreamKind::Video => Some(TsStream::Video(TsVideoStream::default())),
            StreamKind::Audio => Some(TsStream::Audio(TsAudioStream::default())),
            StreamKind::Graphics => Some(TsStream::Graphics(TsGraphicsStream::default())),
            StreamKind::Text => Some(TsStream::Text(TsTextStream::default())),
        }
    }
}

/// The kind that decides which coding info fields a clip information or playlist
/// entry has.
///
/// MVC gives [`StreamKind::Unknown`]: such entries are not decoded, so a parser
/// that reads their fields must not fail when they are cut off.
#[must_use]
pub const fn coded_kind(coding_type: u8) -> StreamKind {
    match TsStreamType::from_u8(coding_type) {
        TsStreamType::MvcVideo => StreamKind::Unknown,
        stream_type => stream_type.kind(),
    }
}

/// Builds the stream that an entry of a clip information file or of a playlist's
/// stream number table describes, or `None` when [`coded_kind`] is
/// [`StreamKind::Unknown`].
///
/// The arguments are the raw fields of the entry. The coding info starts at the
/// byte behind `coding_type`:
///
/// | Kind | byte 0 | byte 1 | bytes 1..4 |
/// |---|---|---|---|
/// | video | `format` high nibble, `rate` low nibble | `aspect` high nibble | |
/// | audio | `format` high nibble, `rate` low nibble | | `language` |
/// | text | character code, not used | | `language` |
///
/// Graphics entries have `language` in bytes 0..3.
///
/// - `format`: [`TsVideoFormat`] or [`TsChannelLayout`].
/// - `rate`: [`TsFrameRate`] or [`TsSampleRate`].
/// - `aspect`: [`TsAspectRatio`]. Only clip information has it; the byte means
///   something else in a playlist, for which `None` must be passed.
/// - `language`: three characters, with `?` for each byte that is not ASCII, as
///   [`crate::bytes::read_ascii`] decodes them. `None` leaves the language unset.
///
/// Fields that the kind does not have are ignored.
#[must_use]
pub fn coded_stream(
    pid: u16,
    coding_type: u8,
    format: u8,
    rate: u8,
    aspect: Option<u8>,
    language: Option<&str>,
) -> Option<TsStream> {
    let mut stream = match coded_kind(coding_type) {
        StreamKind::Unknown => return None,
        StreamKind::Video => {
            let mut video = TsVideoStream::default();
            video.set_video_format(TsVideoFormat::from_u8(format));
            video.set_frame_rate(TsFrameRate::from_u8(rate));
            if let Some(aspect) = aspect {
                video.aspect_ratio = TsAspectRatio::from_u8(aspect);
            }
            TsStream::Video(video)
        }
        StreamKind::Audio => TsStream::Audio(TsAudioStream {
            channel_layout: TsChannelLayout::from_u8(format),
            sample_rate: TsAudioStream::convert_sample_rate(TsSampleRate::from_u8(rate)),
            ..TsAudioStream::default()
        }),
        StreamKind::Graphics => TsStream::Graphics(TsGraphicsStream::default()),
        StreamKind::Text => TsStream::Text(TsTextStream::default()),
    };
    let base = stream.base_mut();
    base.pid = Pid::new(pid);
    base.stream_type = TsStreamType::from_u8(coding_type);
    if !base.is_video_stream()
        && let Some(code) = language
    {
        base.set_language_code(code);
    }
    Some(stream)
}

#[cfg(test)]
mod tests;
