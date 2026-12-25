//! Counts of a scan that is still running.
//!
//! While a file is measured the demuxer holds the playlists, so an observer gets
//! an owned copy of the counts instead. Within one pass the byte counts only grow,
//! and the last values are those that the finished scan reports.

use crate::stream::{Pid, TsStream};
use crate::ts::packet_size;

use super::metadata::ScanPlaylist;

/// The counts at one moment of the measurement.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasuredSnapshot {
    /// The stream file that is being read, in upper case.
    pub file: String,
    /// The playlists that play the file, in the order of the disc's list. The
    /// others cannot have changed.
    pub playlists: Vec<MeasuredPlaylist>,
}

/// The counts of a playlist.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasuredPlaylist {
    /// File name in upper case, `00000.MPLS`.
    pub name: String,
    /// Bytes counted in all clips, those of further angles included. Becomes
    /// [`PlaylistSummary::total_angle_packet_size`](super::PlaylistSummary::total_angle_packet_size).
    pub measured_bytes: u64,
    /// One entry for each of [`PlaylistSummary::clips`](super::PlaylistSummary::clips),
    /// in the same order.
    pub clips: Vec<MeasuredClip>,
    /// The rates of the presented streams, main angle first. Empty when the
    /// playlist presents none.
    pub streams: Vec<MeasuredStream>,
}

/// The counts of a clip in a playlist.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasuredClip {
    /// Name of the clip's stream file, `00011.M2TS`.
    pub name: String,
    /// Camera angle; 0 is the main one.
    pub angle_index: i32,
    /// Bytes counted. Becomes
    /// [`ClipSummary::packet_size`](super::ClipSummary::packet_size).
    pub measured_bytes: u64,
}

/// The rates of a presented stream.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasuredStream {
    /// Packet identifier.
    pub pid: Pid,
    /// Camera angle; 0 is the main one. With `pid` it identifies a row of the
    /// report.
    pub angle_index: usize,
    /// Bits per second over the measured time. Constant from the start for a
    /// stream of constant bit rate. Becomes
    /// [`StreamSummary::bitrate`](super::StreamSummary::bitrate).
    pub bitrate: i64,
    /// Bits per second over the time in which the stream had data. Becomes
    /// [`StreamSummary::active_bitrate`](super::StreamSummary::active_bitrate).
    pub active_bitrate: i64,
}

/// Copies the counts of those `playlists` that play `file`, which is compared to
/// the clip names as it is.
pub fn snapshot<'a>(
    file: &str,
    playlists: impl IntoIterator<Item = &'a ScanPlaylist>,
) -> MeasuredSnapshot {
    MeasuredSnapshot {
        file: file.to_owned(),
        playlists: playlists
            .into_iter()
            .filter(|playlist| playlist.plays(file))
            .map(measured_playlist)
            .collect(),
    }
}

fn measured_playlist(playlist: &ScanPlaylist) -> MeasuredPlaylist {
    let clips: Vec<MeasuredClip> = playlist
        .stream_clips
        .iter()
        .map(|clip| MeasuredClip {
            name: clip.name.clone(),
            angle_index: clip.angle_index,
            measured_bytes: packet_size(clip.packet_count),
        })
        .collect();
    let streams = std::iter::once(&playlist.streams)
        .chain(&playlist.angle_streams)
        .enumerate()
        .flat_map(|(angle_index, streams)| {
            streams
                .iter()
                .map(move |(&pid, stream)| measured_stream(pid, angle_index, stream))
        })
        .collect();
    MeasuredPlaylist {
        name: playlist.name.clone(),
        measured_bytes: clips
            .iter()
            .fold(0, |sum: u64, clip| sum.saturating_add(clip.measured_bytes)),
        clips,
        streams,
    }
}

const fn measured_stream(pid: u16, angle_index: usize, stream: &TsStream) -> MeasuredStream {
    MeasuredStream {
        pid: Pid::new(pid),
        angle_index,
        bitrate: stream.base().bit_rate,
        active_bitrate: stream.base().active_bit_rate,
    }
}

#[cfg(test)]
mod tests;
