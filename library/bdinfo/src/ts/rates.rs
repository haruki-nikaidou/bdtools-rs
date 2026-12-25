//! Bit rate windows.
//!
//! Every time a video stream gives closes a window: what was counted since the
//! last one is added to the clips, to the streams that the playlists present and
//! to the file's own streams. The sums are floating-point and end up in the
//! report, so the order of the operations here is part of the output.

use std::collections::BTreeMap;

use crate::scan::metadata::{ScanClip, ScanPlaylist};
use crate::stream::{StreamKind, TsStream, TsStreamType};

use super::{Demuxer, TsStreamDiagnostics, bytes_to_f64, round_long, seconds};

/// What was counted for a PID in one window. Times are seconds.
struct Window {
    pid: u16,
    bytes: u64,
    packets: u64,
    /// The time that closed the window.
    time: f64,
    interval: f64,
}

impl Demuxer<'_> {
    /// Closes the window of the video stream `timed_pid`, which has reached `time`,
    /// `interval` ticks after its last one, and of every stream that is not video.
    pub(super) fn close_windows(&mut self, timed_pid: u16, time: i64, interval: i64) {
        for (&pid, state) in &mut self.states {
            let is_untimed_video = state.kind == StreamKind::Video && pid != timed_pid;
            if is_untimed_video || state.window_packets == 0 {
                continue;
            }
            let window = Window {
                pid,
                bytes: std::mem::take(&mut state.window_bytes),
                packets: std::mem::take(&mut state.window_packets),
                time: seconds(time),
                interval: seconds(interval),
            };
            for playlist in &mut self.playlists {
                count_in_playlist(playlist, &self.file.name, &window);
            }
            let Some(stream) = self.file.streams.get_mut(&pid) else {
                continue;
            };
            count_packets(stream, &window);
            if stream.base().is_video_stream() {
                stream.base_mut().packet_seconds += window.interval;
                self.file
                    .stream_diagnostics
                    .entry(pid)
                    .or_default()
                    .push(TsStreamDiagnostics {
                        bytes: window.bytes,
                        packets: window.packets,
                        marker: window.time,
                        interval: window.interval,
                        tag: state.tag.clone(),
                    });
            }
        }
        apply_variable_rates(&mut self.playlists);
    }
}

/// Adds `window` to those clips of `playlist` that play `file_name` at the
/// window's time, and to the presented stream of each clip's angle.
fn count_in_playlist(playlist: &mut ScanPlaylist, file_name: &str, window: &Window) {
    let ScanPlaylist {
        stream_clips,
        streams,
        angle_streams,
        ..
    } = playlist;
    for clip in stream_clips {
        let is_playing =
            window.time == 0.0 || (window.time >= clip.time_in && window.time <= clip.time_out);
        if clip.name != file_name || !is_playing {
            continue;
        }
        clip.payload_bytes += window.bytes;
        clip.packet_count += window.packets;
        clip.packet_seconds = clip
            .packet_seconds
            .max(window.time + window.interval - clip.time_in);
        let streams = angle_map(clip, streams, angle_streams);
        if let Some(stream) = streams.get_mut(&window.pid) {
            count_in_presented_stream(stream, window);
        }
    }
}

/// The streams that `clip` is counted for: those of its angle, or the main ones
/// if there is no such angle.
fn angle_map<'a>(
    clip: &ScanClip,
    main: &'a mut BTreeMap<u16, TsStream>,
    angles: &'a mut [BTreeMap<u16, TsStream>],
) -> &'a mut BTreeMap<u16, TsStream> {
    usize::try_from(clip.angle_index)
        .ok()
        .and_then(|angle_index| angle_index.checked_sub(1))
        .and_then(|index| angles.get_mut(index))
        .unwrap_or(main)
}

fn count_in_presented_stream(stream: &mut TsStream, window: &Window) {
    count_packets(stream, window);
    let base = stream.base_mut();
    if base.is_video_stream() {
        base.packet_seconds += window.interval;
        base.active_bit_rate =
            round_long(bytes_to_f64(base.payload_bytes) * 8.0 / base.packet_seconds);
    }
    // The rate of the AC-3 core is taken off once per window.
    if let TsStream::Audio(audio) = stream
        && audio.base.stream_type == TsStreamType::Ac3TrueHdAudio
        && let Some(core) = &audio.core_stream
    {
        audio.base.active_bit_rate = audio.base.active_bit_rate.wrapping_sub(core.base.bit_rate);
    }
}

fn count_packets(stream: &mut TsStream, window: &Window) {
    let base = stream.base_mut();
    base.payload_bytes += window.bytes;
    base.packet_count += window.packets;
}

/// Sets the bit rate of the presented streams that have a variable one, from the
/// seconds that were counted in the main clips of their playlist.
pub(super) fn apply_variable_rates(playlists: &mut [&mut ScanPlaylist]) {
    for playlist in playlists {
        let mut packet_seconds = 0.0;
        for clip in &playlist.stream_clips {
            if clip.angle_index == 0 {
                packet_seconds += clip.packet_seconds;
            }
        }
        if packet_seconds <= 0.0 {
            continue;
        }
        let streams = std::iter::once(&mut playlist.streams)
            .chain(&mut playlist.angle_streams)
            .flat_map(BTreeMap::values_mut);
        for stream in streams {
            let base = stream.base_mut();
            if base.is_vbr {
                base.bit_rate = round_long(bytes_to_f64(base.payload_bytes) * 8.0 / packet_seconds);
            }
        }
    }
}

#[cfg(test)]
mod tests;
