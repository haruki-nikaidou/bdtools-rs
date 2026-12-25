//! A stream described by plain values.

use ffmpeg_next::codec::{self, packet};
use ffmpeg_next::media;

/// What libavformat knows about a stream after probing.
///
/// The numbers of FFmpeg enumerations are kept as they are (`format` is an `AVSampleFormat` or an
/// `AVPixelFormat`), and a value FFmpeg does not know is what FFmpeg uses for that: 0, 0/1,
/// `AV_PROFILE_UNKNOWN`, or the "unspecified" member of an enumeration.
#[derive(Debug, Clone, PartialEq)]
pub struct AvStreamInfo {
    /// The position in the stream list of the input.
    pub index: usize,
    /// The ID the container gives the stream: the PID in MPEG-TS, the TrackNumber in Matroska.
    pub id: i32,
    pub medium: media::Type,
    pub codec: codec::Id,
    pub codec_tag: u32,
    /// The unit of `start_time` and of the packet times, in seconds.
    pub time_base: (i32, i32),
    pub start_time: Option<i64>,
    pub extradata: Vec<u8>,
    pub profile: i32,
    pub level: i32,
    pub bit_rate: i64,
    pub format: i32,
    pub width: u32,
    pub height: u32,
    /// The pixel aspect ratio: the one of the container, else the one of the codec.
    pub sar: (i32, i32),
    pub avg_frame_rate: (i32, i32),
    pub r_frame_rate: (i32, i32),
    pub field_order: i32,
    pub color_range: i32,
    pub color_primaries: i32,
    pub color_trc: i32,
    pub color_space: i32,
    pub chroma_location: i32,
    pub bits_per_raw_sample: i32,
    pub bits_per_coded_sample: i32,
    pub sample_rate: u32,
    pub channels: u32,
    /// The `AV_CH_…` bits, 0 when the channel layout is unknown or is not made of such bits.
    pub channel_mask: u64,
    pub frame_size: u32,
    pub block_align: u32,
    pub initial_padding: u32,
    pub seek_preroll: u32,
    /// The `AV_DISPOSITION_…` bits.
    pub disposition: u32,
    pub metadata: Vec<(String, String)>,
    pub side_data: Vec<(packet::side_data::Type, Vec<u8>)>,
}
