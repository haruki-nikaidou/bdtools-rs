//! The scanned disc as the report shows it.
//!
//! Sizes called estimated come from the file system. Everything measured is 0
//! until the packets of the stream files have been read.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::BdError;
use crate::playlist::chapters::{ChapterClip, ChapterSummary, walk_chapters};
use crate::playlist::order::{self, PlaylistFilter};
use crate::scan::metadata::{
    self, ClipCandidate, DiscFiles, MVC_PID, ScanClip, ScanPlaylist, ScannedFiles,
};
use crate::scan::packets::ScannedStreams;
use crate::scan::shortfall::{self, ShortStreamFile};
use crate::stream::{Pid, TsFrameRate, TsStream, TsStreamType};
use crate::ts::{bytes_to_f64, packet_size, round_long};

/// Printed below a list of playlists when one of them
/// [has hidden streams](PlaylistSummary::has_hidden_streams).
pub const HIDDEN_STREAMS_NOTE: &str =
    "(*) Some playlists on this disc have hidden tracks. These tracks are marked with an asterisk.";

/// The most additional angles a playlist can declare: the number of angles is
/// stored in one byte and includes the main one. [`PlaylistSummary::angle_count`]
/// can be set to anything, so [`PlaylistSummary::angle_totals`] needs a limit.
const MAX_EXTRA_ANGLES: usize = 254;

/// A scanned disc.
#[derive(Debug, Clone, PartialEq)]
pub struct Disc {
    /// Volume label of an image, or the name of the disc's root directory.
    pub volume_label: String,
    /// Title from the disc's metadata; `None` when it is missing or only says
    /// "blu-ray".
    pub disc_title: Option<String>,
    /// Bytes of all files except the interleaved ones (`*.ssif`).
    pub size: u64,
    /// Bytes of the interleaved files; 0 unless the disc is 3D.
    pub interleaved_size: u64,
    /// The disc has interleaved files.
    pub is_3d: bool,
    /// A playlist has video with 25 or 50 frames per second.
    pub is_50hz: bool,
    /// Ultra HD Blu-ray, by the version of `index.bdmv`.
    pub is_uhd: bool,
    /// The disc has an AACS key file and its streams look encrypted.
    pub is_aacs_encrypted: bool,
    /// The disc has a BD+ directory.
    pub is_bd_plus: bool,
    /// The disc has BD-Java objects.
    pub is_bd_java: bool,
    /// The disc has D-BOX motion code.
    pub is_dbox: bool,
    /// The disc has a digital copy for the PSP.
    pub is_psp: bool,
    /// All playlists, sorted by name.
    pub playlists: Vec<PlaylistSummary>,
}

impl Disc {
    /// Bytes of all files.
    #[must_use]
    pub const fn full_size(&self) -> u64 {
        self.size.saturating_add(self.interleaved_size)
    }

    /// The playlists that `filter` keeps, as indices into `playlists` in
    /// [presentation order](order::presentation_order).
    #[must_use]
    pub fn presentation_order(&self, filter: &PlaylistFilter) -> Vec<usize> {
        order::presentation_order(&self.playlists, filter)
    }

    /// The stream files in which much less was measured than the playlists
    /// declare. Files that were not measured are not among them. A file whose
    /// reading failed is, if the part that was read has been kept.
    #[must_use]
    pub fn short_stream_files(&self) -> Vec<ShortStreamFile> {
        shortfall::short_stream_files(&self.playlists)
    }

    /// The names of the disc's special features in the order the report lists
    /// them.
    #[must_use]
    pub fn extra_features(&self) -> Vec<&'static str> {
        [
            (self.is_uhd, "Ultra HD"),
            (self.is_bd_java, "BD-Java"),
            (self.is_50hz, "50Hz Content"),
            (self.is_3d, "Blu-ray 3D"),
            (self.is_dbox, "D-BOX Motion Code"),
            (self.is_psp, "PSP Digital Copy"),
        ]
        .into_iter()
        .filter_map(|(present, name)| present.then_some(name))
        .collect()
    }
}

/// A playlist of a scanned disc.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistSummary {
    /// File name in upper case, such as `00000.MPLS`.
    pub name: String,
    /// Playing time in seconds, without the additional angles.
    pub total_length: f64,
    /// Bytes of the `*.m2ts` files of all clips.
    pub file_size: u64,
    /// Bytes of the `*.ssif` files of all clips.
    pub interleaved_file_size: u64,
    /// Number of chapters.
    pub chapter_count: usize,
    /// Number of entries in `streams`, without those that are
    /// [`ssif_only`](StreamSummary::ssif_only).
    pub stream_count: usize,
    /// Number of camera angles besides the main one.
    pub angle_count: usize,
    /// The main angle plays the same part of a clip more than once.
    pub has_loops: bool,
    /// The streams by PID. A video stream is followed by one entry per
    /// additional angle.
    pub streams: Vec<StreamSummary>,
    /// The clips in playing order, those of the additional angles included.
    pub clips: Vec<ClipSummary>,
    /// Video statistics of each chapter.
    pub chapters: Vec<ChapterSummary>,
}

impl PlaylistSummary {
    /// Measured bytes of the main angle.
    #[must_use]
    pub fn total_packet_size(&self) -> u64 {
        self.clips
            .iter()
            .filter(|clip| clip.angle_index == 0)
            .fold(0, |sum: u64, clip| sum.saturating_add(clip.packet_size()))
    }

    /// Measured bytes of all angles.
    #[must_use]
    pub fn total_angle_packet_size(&self) -> u64 {
        self.clips
            .iter()
            .fold(0, |sum: u64, clip| sum.saturating_add(clip.packet_size()))
    }

    /// Seconds of all angles.
    #[must_use]
    pub fn total_angle_length(&self) -> f64 {
        self.clips.iter().fold(0.0, |sum, clip| sum + clip.length)
    }

    /// Measured bits per second of the main angle over the playing time.
    #[must_use]
    pub fn total_bit_rate(&self) -> u64 {
        rate_over(self.total_packet_size(), self.total_length)
    }

    /// Measured bits per second of all angles over their summed length.
    #[must_use]
    pub fn total_angle_bit_rate(&self) -> u64 {
        rate_over(self.total_angle_packet_size(), self.total_angle_length())
    }

    /// Whether a stream [is hidden](StreamSummary::is_hidden).
    #[must_use]
    pub fn has_hidden_streams(&self) -> bool {
        self.streams.iter().any(|stream| stream.is_hidden)
    }

    /// Bytes of the playlist's files; `None` when there are none.
    #[must_use]
    pub const fn estimated_bytes(&self) -> Option<u64> {
        estimated_bytes(self.interleaved_file_size, self.file_size)
    }

    /// Totals of each additional angle, starting with angle 1. There are at most
    /// 254, the most a playlist can declare.
    #[must_use]
    pub fn angle_totals(&self) -> Vec<AngleTotals> {
        (1..=self.angle_count.min(MAX_EXTRA_ANGLES))
            .map(|angle| self.totals_of_angle(angle as i32))
            .collect()
    }

    /// Follows `angle` through the playlist. Its clips take the place of the main
    /// clips that start at exactly the same time.
    fn totals_of_angle(&self, angle: i32) -> AngleTotals {
        let mut timeline: Vec<&ClipSummary> = Vec::new();
        for clip in &self.clips {
            if clip.angle_index != 0 && clip.angle_index != angle {
                continue;
            }
            let start = clip.relative_time_in.to_bits();
            match timeline
                .iter_mut()
                .find(|other| other.relative_time_in.to_bits() == start)
            {
                Some(replaced) => *replaced = clip,
                None => timeline.push(clip),
            }
        }

        let mut totals = AngleTotals {
            length: 0.0,
            packet_size: 0,
            timeline_packet_size: 0,
        };
        for clip in timeline {
            let size = clip.packet_size();
            totals.timeline_packet_size = totals.timeline_packet_size.saturating_add(size);
            if clip.angle_index == angle {
                totals.packet_size = totals.packet_size.saturating_add(size);
                totals.length += clip.length;
            }
        }
        totals
    }
}

/// What was measured for one additional angle of a playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct AngleTotals {
    /// Seconds of the angle's own clips.
    pub length: f64,
    /// Bytes of the angle's own clips.
    pub packet_size: u64,
    /// Bytes of the whole playlist when played with this angle.
    pub timeline_packet_size: u64,
}

/// A clip of a playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSummary {
    /// Name of the stream file in upper case, such as `00001.M2TS`.
    pub name: String,
    /// Name of the interleaved file when it was read instead, else `name`.
    pub display_name: String,
    /// Bytes of the `*.m2ts` file; 0 when it is missing.
    pub file_size: u64,
    /// Bytes of the `*.ssif` file; 0 when there is none.
    pub interleaved_file_size: u64,
    /// Camera angle; 0 is the main one.
    pub angle_index: i32,
    /// Where the clip starts, in seconds of the playlist's timeline.
    pub relative_time_in: f64,
    /// Declared length in seconds.
    pub length: f64,
    /// Whether the stream file was read for measuring. This tells a file without
    /// any content from one that was not looked at.
    pub measured: bool,
    /// Payload bytes measured within the clip.
    pub payload_bytes: u64,
    /// Transport packets measured within the clip.
    pub packet_count: u64,
    /// Seconds measured within the clip.
    pub packet_seconds: f64,
    /// Measured length of the whole stream file in seconds.
    pub file_seconds: f64,
    /// Counts over the whole stream file for each stream that the playlist has,
    /// in the order the file declares them.
    pub streams: Vec<ClipStreamTally>,
}

impl ClipSummary {
    /// Measured bytes.
    #[must_use]
    pub const fn packet_size(&self) -> u64 {
        packet_size(self.packet_count)
    }

    /// Measured bits per second.
    #[must_use]
    pub fn packet_bit_rate(&self) -> u64 {
        rate_over(self.packet_size(), self.packet_seconds)
    }

    /// Bytes of the clip's file; `None` when it is missing.
    #[must_use]
    pub const fn estimated_bytes(&self) -> Option<u64> {
        estimated_bytes(self.interleaved_file_size, self.file_size)
    }
}

/// What was counted for one stream over a whole stream file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipStreamTally {
    /// Packet identifier.
    pub pid: Pid,
    /// Type that the stream file declares; the playlist may say otherwise.
    pub stream_type: TsStreamType,
    /// Short codec name of the stream in the file.
    pub codec_short_name: String,
    /// Payload bytes.
    pub payload_bytes: u64,
    /// Transport packets.
    pub packet_count: u64,
}

/// A stream of a playlist, or its video in one additional angle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSummary {
    /// Packet identifier.
    pub pid: Pid,
    /// Coding type; it decides in which table of the report the stream appears.
    pub stream_type: TsStreamType,
    /// Short codec name, such as `DTS-HD MA`.
    pub codec_short_name: String,
    /// Long codec name, such as `MPEG-4 AVC Video`.
    pub codec_name: String,
    /// Codec name of the forum table, such as `DD AC3`.
    pub codec_alt_name: &'static str,
    /// Bits per second over the playing time, measured or, for a codec with a
    /// constant rate, as coded. 0 without measurement.
    pub bitrate: i64,
    /// Measured bits per second over the time in which the stream had data; only
    /// for video and TrueHD.
    pub active_bitrate: i64,
    /// English language name, or empty.
    pub language_name: String,
    /// ISO 639-2 language code, or empty.
    pub language_code: String,
    /// Description from the coded properties.
    pub description: String,
    /// Description with the measured bit rate and the exact mastering luminance.
    pub full_description: String,
    /// Channels such as `5.1`; empty unless audio.
    pub channel_description: String,
    /// Sampling frequency in Hz; 0 unless audio.
    pub sample_rate: i32,
    /// Bits per sample; 0 unless audio.
    pub bit_depth: i32,
    /// Channels without LFE; 0 unless audio.
    pub channel_count: i32,
    /// Lines per frame; 0 unless video.
    pub height: i32,
    /// Camera angle of a video entry; 0 is the main one.
    pub angle_index: usize,
    /// The clip has the stream, but the playlist does not list it.
    pub is_hidden: bool,
    /// The dependent view of a 3D title, known only from the interleaved file.
    pub ssif_only: bool,
}

/// The interleaved file contains the bytes of the plain one, so it counts alone.
const fn estimated_bytes(interleaved_file_size: u64, file_size: u64) -> Option<u64> {
    if interleaved_file_size > 0 {
        Some(interleaved_file_size)
    } else if file_size > 0 {
        Some(file_size)
    } else {
        None
    }
}

/// Bits per second of `size` bytes, ties to even; 0 without a duration.
fn rate_over(size: u64, seconds: f64) -> u64 {
    if seconds > 0.0 {
        round_long(bytes_to_f64(size) * 8.0 / seconds).max(0) as u64
    } else {
        0
    }
}

/// Summarizes `playlist`. The flag tells whether it has video with 25 or 50 frames
/// per second.
///
/// Fails with [`BdError::MissingClipFile`] when a clip of the main angle has no
/// clip information.
pub(super) fn summarize(
    playlist: &ScanPlaylist,
    files: &DiscFiles,
    scanned: &ScannedStreams,
) -> Result<(PlaylistSummary, bool), BdError> {
    let candidates = metadata::clip_candidates(playlist, files, scanned.described())?;
    let reference = metadata::select_reference(&candidates);
    let streams = reference
        .as_ref()
        .map_or_else(Vec::new, |reference| stream_rows(playlist, reference));

    let mut total_length = 0.0;
    let mut file_size: u64 = 0;
    let mut interleaved_file_size: u64 = 0;
    for clip in &playlist.stream_clips {
        if clip.angle_index == 0 {
            total_length += clip.length;
        }
        if let Some(&size) = files.stream_sizes.get(&clip.name) {
            let interleaved = files.interleaved_size(&clip.name).unwrap_or(0);
            file_size = file_size.saturating_add(size);
            interleaved_file_size = interleaved_file_size.saturating_add(interleaved);
        }
    }
    let summary = PlaylistSummary {
        name: playlist.name.clone(),
        total_length,
        file_size,
        interleaved_file_size,
        chapter_count: playlist.chapters.len(),
        stream_count: streams.iter().filter(|stream| !stream.ssif_only).count(),
        angle_count: playlist.angle_count,
        has_loops: has_loops(playlist),
        streams,
        clips: playlist
            .stream_clips
            .iter()
            .map(|clip| summarize_clip(clip, playlist, files, &scanned.measured))
            .collect(),
        chapters: summarize_chapters(playlist, &scanned.measured, total_length),
    };
    let is_50hz = reference.is_some_and(|reference| has_50hz_video(reference.streams));
    Ok((summary, is_50hz))
}

fn has_50hz_video(streams: &BTreeMap<u16, TsStream>) -> bool {
    streams.values().any(|stream| match stream {
        TsStream::Video(video) => matches!(
            video.frame_rate(),
            TsFrameRate::Framerate25 | TsFrameRate::Framerate50
        ),
        _ => false,
    })
}

/// Whether two clips of the main angle start at the same place of the same file.
fn has_loops(playlist: &ScanPlaylist) -> bool {
    let mut seen = BTreeSet::new();
    playlist
        .stream_clips
        .iter()
        .filter(|clip| clip.angle_index == 0)
        .any(|clip| !seen.insert((clip.name.as_str(), clip.time_in.to_bits())))
}

/// The streams of the reference clip, described by what was scanned of it, with the
/// rates that `playlist` has counted.
fn stream_rows(playlist: &ScanPlaylist, reference: &ClipCandidate<'_>) -> Vec<StreamSummary> {
    let mut streams = reference.streams.clone();
    if let Some(file) = reference.scanned {
        metadata::merge_streams(&mut streams, &file.streams, |_| true);
    }
    // Captions are only known to the presented streams, which got them from the
    // full pass.
    metadata::merge_streams(&mut streams, &playlist.streams, metadata::is_graphics);
    // A dependent view that the clip information does not list.
    let ssif_only = match playlist.streams.get(&MVC_PID) {
        Some(mvc) if !streams.contains_key(&MVC_PID) => {
            streams.insert(MVC_PID, mvc.ts_clone());
            Some(MVC_PID)
        }
        _ => None,
    };

    let mut rows = Vec::new();
    for (pid, stream) in &streams {
        let ssif_only = ssif_only == Some(*pid);
        let row = |angle_index, counted: Option<&BTreeMap<u16, TsStream>>| StreamSummary {
            angle_index,
            is_hidden: !ssif_only && !playlist.playlist_streams.contains_key(pid),
            ssif_only,
            ..stream_row(stream, counted.and_then(|streams| streams.get(pid)))
        };
        rows.push(row(0, Some(&playlist.streams)));
        if stream.base().is_video_stream() {
            for angle_index in 1..=playlist.angle_count {
                rows.push(row(
                    angle_index,
                    playlist.angle_streams.get(angle_index - 1),
                ));
            }
        }
    }
    rows
}

/// Describes `stream` with the rates of `counted`, as a visible stream of the main
/// angle.
fn stream_row(stream: &TsStream, counted: Option<&TsStream>) -> StreamSummary {
    let base = stream.base();
    let (bitrate, active_bitrate) = counted.map_or((0, 0), |counted| {
        let base = counted.base();
        (base.bit_rate, base.active_bit_rate)
    });
    let mut row = StreamSummary {
        pid: base.pid,
        stream_type: base.stream_type,
        codec_short_name: stream.codec_short_name().to_owned(),
        codec_name: stream.codec_name().to_owned(),
        codec_alt_name: stream.codec_alt_name(),
        bitrate,
        active_bitrate,
        language_name: base.language_name.clone().unwrap_or_default(),
        language_code: base.language_code().unwrap_or_default().to_owned(),
        description: stream.description(),
        full_description: stream.full_description(bitrate),
        channel_description: String::new(),
        sample_rate: 0,
        bit_depth: 0,
        channel_count: 0,
        height: 0,
        angle_index: 0,
        is_hidden: false,
        ssif_only: false,
    };
    match stream {
        TsStream::Video(video) => row.height = video.height,
        TsStream::Audio(audio) => {
            row.channel_description = audio.channel_description();
            row.sample_rate = audio.sample_rate;
            row.bit_depth = audio.bit_depth;
            row.channel_count = audio.channel_count;
        }
        TsStream::Graphics(_) | TsStream::Text(_) => {}
    }
    row
}

/// Summarizes a clip of `playlist` with the counts of its stream file.
fn summarize_clip(
    clip: &ScanClip,
    playlist: &ScanPlaylist,
    files: &DiscFiles,
    measured: &ScannedFiles,
) -> ClipSummary {
    let file = measured.get(&clip.name);
    let mut streams = Vec::new();
    if let Some(file) = file {
        for pid in &file.stream_order {
            if let Some(stream) = file.streams.get(pid)
                && playlist.streams.contains_key(pid)
            {
                streams.push(ClipStreamTally {
                    pid: Pid::new(*pid),
                    stream_type: stream.stream_type(),
                    codec_short_name: stream.codec_short_name().to_owned(),
                    payload_bytes: stream.base().payload_bytes,
                    packet_count: stream.base().packet_count,
                });
            }
        }
    }
    ClipSummary {
        name: clip.name.clone(),
        display_name: file
            .map_or(clip.name.as_str(), |file| file.display_name())
            .to_owned(),
        file_size: files.stream_sizes.get(&clip.name).copied().unwrap_or(0),
        interleaved_file_size: files.interleaved_size(&clip.name).unwrap_or(0),
        angle_index: clip.angle_index,
        relative_time_in: clip.relative_time_in,
        length: clip.length,
        measured: file.is_some(),
        payload_bytes: clip.payload_bytes,
        packet_count: clip.packet_count,
        packet_seconds: clip.packet_seconds,
        file_seconds: file.map_or(0.0, |file| file.length),
        streams,
    }
}

/// The statistics of the first presented video stream per chapter.
fn summarize_chapters(
    playlist: &ScanPlaylist,
    measured: &ScannedFiles,
    total_length: f64,
) -> Vec<ChapterSummary> {
    let video = playlist
        .streams
        .iter()
        .find(|(_, stream)| stream.base().is_video_stream());
    let frames_of = |clip: &ScanClip| {
        let (pid, _) = video?;
        let frames = measured.get(&clip.name)?.stream_diagnostics.get(pid)?;
        Some(frames.as_slice())
    };
    let clips: Vec<ChapterClip<'_>> = playlist
        .stream_clips
        .iter()
        .map(|clip| ChapterClip {
            angle_index: clip.angle_index,
            time_in: clip.time_in,
            relative_time_in: clip.relative_time_in,
            diagnostics: frames_of(clip),
        })
        .collect();
    walk_chapters(&playlist.chapters, total_length, &clips)
}

/// Builds summaries for tests, with everything that is not an argument empty.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::{ClipSummary, PlaylistSummary};

    /// An unmeasured clip of the main angle.
    pub(crate) fn clip(name: &str, length: f64) -> ClipSummary {
        ClipSummary {
            name: name.to_owned(),
            display_name: name.to_owned(),
            file_size: 0,
            interleaved_file_size: 0,
            angle_index: 0,
            relative_time_in: 0.0,
            length,
            measured: false,
            payload_bytes: 0,
            packet_count: 0,
            packet_seconds: 0.0,
            file_seconds: 0.0,
            streams: Vec::new(),
        }
    }

    /// Clips of the same length, one per name.
    pub(crate) fn clips(names: &[&str], length: f64) -> Vec<ClipSummary> {
        names.iter().map(|name| clip(name, length)).collect()
    }

    /// A playlist without streams, chapters and sizes.
    pub(crate) fn playlist(
        name: &str,
        total_length: f64,
        clips: Vec<ClipSummary>,
    ) -> PlaylistSummary {
        PlaylistSummary {
            name: name.to_owned(),
            total_length,
            file_size: 0,
            interleaved_file_size: 0,
            chapter_count: 0,
            stream_count: 0,
            angle_count: 0,
            has_loops: false,
            streams: Vec::new(),
            clips,
            chapters: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
