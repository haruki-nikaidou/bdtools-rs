//! Inputs for the tests of the packetizers.

use ffmpeg_next::codec::Id;
use ffmpeg_next::media;

use super::{AvPacket, Packetizer};
use crate::av::stream_info::AvStreamInfo;
use crate::matroska::writer::Frame;

/// A video stream of 320x240 pixels and 24000/1001 frames per second, without anything else.
pub(super) fn video_info(codec: Id) -> AvStreamInfo {
    AvStreamInfo {
        medium: media::Type::Video,
        width: 320,
        height: 240,
        avg_frame_rate: (24000, 1001),
        r_frame_rate: (24000, 1001),
        ..info(codec)
    }
}

/// A stereo stream of 48 kHz with 1024 samples per packet, without anything else.
pub(super) fn audio_info(codec: Id) -> AvStreamInfo {
    AvStreamInfo {
        medium: media::Type::Audio,
        sample_rate: 48000,
        channels: 2,
        channel_mask: 3,
        frame_size: 1024,
        ..info(codec)
    }
}

pub(super) fn subtitle_info(codec: Id) -> AvStreamInfo {
    AvStreamInfo {
        medium: media::Type::Subtitle,
        ..info(codec)
    }
}

/// Everything has the value for "unknown".
fn info(codec: Id) -> AvStreamInfo {
    AvStreamInfo {
        index: 0,
        id: 0,
        medium: media::Type::Unknown,
        codec,
        codec_tag: 0,
        time_base: (1, 1000),
        start_time: None,
        extradata: Vec::new(),
        profile: -99,
        level: -99,
        bit_rate: 0,
        format: -1,
        width: 0,
        height: 0,
        sar: (0, 1),
        avg_frame_rate: (0, 0),
        r_frame_rate: (0, 0),
        field_order: 0,
        color_range: 0,
        color_primaries: 2,
        color_trc: 2,
        color_space: 2,
        chroma_location: 0,
        bits_per_raw_sample: 0,
        bits_per_coded_sample: 0,
        sample_rate: 0,
        channels: 0,
        channel_mask: 0,
        frame_size: 0,
        block_align: 0,
        initial_padding: 0,
        seek_preroll: 0,
        disposition: 0,
        metadata: Vec::new(),
        side_data: Vec::new(),
    }
}

/// A keyframe of 40 ns at `time`.
pub(super) fn packet(data: impl Into<Vec<u8>>, time: i64) -> AvPacket {
    AvPacket {
        data: data.into(),
        pts: Some(time),
        dts: Some(time),
        duration: Some(40),
        key: true,
        ..AvPacket::default()
    }
}

/// The units as a byte stream.
pub(super) fn annexb(units: &[&[u8]]) -> Vec<u8> {
    let mut data = Vec::new();
    for unit in units {
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(unit);
    }
    data
}

pub(super) fn pop_all(packetizer: &mut dyn Packetizer) -> Vec<(i64, Frame)> {
    std::iter::from_fn(|| packetizer.pop()).collect()
}
