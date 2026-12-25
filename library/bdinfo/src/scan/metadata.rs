//! Playlists and clips as the measurement sees them.
//!
//! The parsers keep the integer fields of the disc. The scan works in
//! floating-point seconds, and its sums end up in the report, so the order of the
//! operations that derive them is part of the output. [`ScanPlaylist`] is also
//! where the demuxer counts.

use std::collections::BTreeMap;

use crate::clpi::ClipInfo;
use crate::mpls::{ClipCodec, ClipRef, PlayItem, Playlist, StnTable};
use crate::stream::{TsAudioMode, TsStream, coded_stream};

/// Ticks per second of the clock that playlist times are given in.
const TICKS_PER_SECOND: f64 = 45_000.0;

/// The `mark_type` of a chapter.
const CHAPTER_MARK: u8 = 1;

/// Share of the playlist that a play item must exceed for its streams to replace
/// streams that an earlier item declared with the same PID.
const REPLACING_SHARE: f64 = 0.01;

/// A chapter must start more than this many seconds before the playlist ends.
const LAST_CHAPTER_MARGIN: f64 = 1.0;

/// One clip of a playlist with what was counted in it. Times are seconds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScanClip {
    /// Camera angle; 0 is the main one.
    pub angle_index: i32,
    /// Name of the stream file, `00000.M2TS` or `00000.FMTS`.
    pub name: String,
    /// Where the playlist enters the clip, on the clip's timeline.
    pub time_in: f64,
    /// Where the playlist leaves the clip, on the clip's timeline.
    pub time_out: f64,
    /// Where the clip starts on the playlist's timeline.
    pub relative_time_in: f64,
    /// Where the clip ends on the playlist's timeline.
    pub relative_time_out: f64,
    /// `time_out - time_in`.
    pub length: f64,
    /// The clip's share of the playlist's length. Stays 0 for further angles; not
    /// finite when the playlist has no length.
    pub relative_length: f64,
    /// Payload bytes counted.
    pub payload_bytes: u64,
    /// Transport packets counted.
    pub packet_count: u64,
    /// Seconds from `time_in` to the end of the last counted interval.
    pub packet_seconds: f64,
    /// Chapters in this clip, on the clip's timeline.
    pub chapters: Vec<f64>,
}

/// A playlist with its streams and what was counted in them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScanPlaylist {
    /// File name in upper case, `00800.MPLS`.
    pub name: String,
    /// Whether the base view of a 3D title is the right eye's.
    pub mvc_base_view_r: bool,
    /// Chapters in seconds on the playlist's timeline.
    pub chapters: Vec<f64>,
    /// The streams that the stream number tables declare, by PID.
    pub playlist_streams: BTreeMap<u16, TsStream>,
    /// The presented streams by PID, for which the demuxer measures rates. Empty
    /// until the disc scan has chosen the clip they are copied from.
    pub streams: BTreeMap<u16, TsStream>,
    /// Copies of the presented video streams for every further angle; the first
    /// map belongs to `angle_index` 1.
    pub angle_streams: Vec<BTreeMap<u16, TsStream>>,
    /// The clips in playing order. Those of further angles follow the main one.
    pub stream_clips: Vec<ScanClip>,
    /// Highest number of further angles that a play item has.
    pub angle_count: usize,
}

impl ScanPlaylist {
    /// Derives the view from a parsed playlist. `streams` and `angle_streams` stay
    /// empty.
    #[must_use]
    pub fn new(playlist: &Playlist) -> Self {
        let mut stream_clips = Vec::new();
        // Where the main clip of each play item is in `stream_clips`.
        let mut main_clips = Vec::with_capacity(playlist.items.len());
        // Not `Iterator::sum`, which starts at -0.0.
        let mut total = 0.0;
        for item in &playlist.items {
            main_clips.push(stream_clips.len());
            push_item_clips(&mut stream_clips, item, total);
            total += item_length(item);
        }
        for &index in &main_clips {
            let clip: &mut ScanClip = &mut stream_clips[index];
            clip.relative_length = clip.length / total;
        }

        let mut chapters = Vec::new();
        for mark in &playlist.marks {
            if mark.kind != CHAPTER_MARK {
                continue;
            }
            let Some(&index) = main_clips.get(usize::from(mark.play_item)) else {
                continue;
            };
            let clip = &mut stream_clips[index];
            let time = seconds(mark.time);
            let relative_time = time - clip.time_in + clip.relative_time_in;
            if total - relative_time > LAST_CHAPTER_MARGIN {
                clip.chapters.push(time);
                chapters.push(relative_time);
            }
        }

        Self {
            name: playlist.name.clone(),
            mvc_base_view_r: playlist.mvc_base_view_r,
            chapters,
            playlist_streams: declared_streams(&playlist.items, total),
            streams: BTreeMap::new(),
            angle_streams: Vec::new(),
            stream_clips,
            angle_count: playlist
                .items
                .iter()
                .map(|item| item.angles.len())
                .max()
                .unwrap_or(0),
        }
    }

    /// Whether one of the clips is the stream file `name`.
    #[must_use]
    pub fn plays(&self, name: &str) -> bool {
        self.stream_clips.iter().any(|clip| clip.name == name)
    }
}

/// The streams of a clip information file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScanClipInfo {
    /// File name in upper case, `00000.CLPI`.
    pub name: String,
    /// The streams by PID; a PID that is listed twice has its last entry.
    pub streams: BTreeMap<u16, TsStream>,
}

impl ScanClipInfo {
    /// Builds the streams of a parsed file. Entries of MVC and of unknown types
    /// are left out.
    #[must_use]
    pub fn new(info: &ClipInfo) -> Self {
        let mut streams = BTreeMap::new();
        for entry in &info.streams {
            let stream = coded_stream(
                entry.pid,
                entry.coding_type,
                entry.format,
                entry.rate,
                Some(entry.aspect),
                entry.language.as_deref(),
            );
            if let Some(stream) = stream {
                streams.insert(entry.pid, stream);
            }
        }
        Self {
            name: info.name.clone(),
            streams,
        }
    }
}

fn seconds(ticks: u32) -> f64 {
    f64::from(ticks) / TICKS_PER_SECOND
}

fn item_length(item: &PlayItem) -> f64 {
    seconds(item.out_time) - seconds(item.in_time)
}

/// Appends the main clip of `item`, which starts at `relative_time_in`, and the
/// clips of its further angles.
fn push_item_clips(clips: &mut Vec<ScanClip>, item: &PlayItem, relative_time_in: f64) {
    let length = item_length(item);
    for (angle_index, clip) in (0..).zip(std::iter::once(&item.clip).chain(&item.angles)) {
        clips.push(ScanClip {
            angle_index,
            name: stream_file_name(clip),
            time_in: seconds(item.in_time),
            time_out: seconds(item.out_time),
            relative_time_in,
            relative_time_out: relative_time_in + length,
            length,
            ..ScanClip::default()
        });
    }
}

fn stream_file_name(clip: &ClipRef) -> String {
    let extension = match clip.codec {
        ClipCodec::M2ts => "M2TS",
        ClipCodec::Fmts => "FMTS",
    };
    format!("{}.{extension}", clip.stem)
}

/// Collects the streams of all play items. Of two with the same PID the later one
/// wins only when its item is long enough.
fn declared_streams(items: &[PlayItem], total: f64) -> BTreeMap<u16, TsStream> {
    let mut streams = BTreeMap::new();
    for item in items {
        let replaces = item_length(item) / total > REPLACING_SHARE;
        let StnTable {
            video,
            audio,
            pg,
            ig,
            secondary_audio,
            secondary_video,
        } = &item.streams;
        for entry in [video, audio, pg, ig, secondary_audio, secondary_video]
            .into_iter()
            .flatten()
        {
            let stream = coded_stream(
                entry.pid,
                entry.coding_type,
                entry.format,
                entry.rate,
                None,
                entry.language.as_deref(),
            );
            if let Some(stream) = stream
                && (replaces || !streams.contains_key(&entry.pid))
            {
                streams.insert(entry.pid, stream);
            }
        }
    }
    streams
}

/// Copies what the codec scanners found in a clip's `streams` into the streams
/// that `playlist` presents, those of further angles included.
///
/// The demuxer does this after every chunk when no quick pass ran before the full
/// one, because it reads `is_vbr` and the core of TrueHD streams from the
/// playlist while it counts.
pub fn backfill_playlist_detail(playlist: &mut ScanPlaylist, streams: &BTreeMap<u16, TsStream>) {
    merge_streams(&mut playlist.streams, streams, |_| true);
    for angle in &mut playlist.angle_streams {
        merge_streams(angle, streams, |_| true);
    }
}

/// Merges each stream of `scanned` that `selected` accepts into the stream of the
/// same PID in `presented`. PIDs that `presented` does not have are skipped.
pub fn merge_streams(
    presented: &mut BTreeMap<u16, TsStream>,
    scanned: &BTreeMap<u16, TsStream>,
    selected: fn(&TsStream) -> bool,
) {
    for (pid, source) in scanned {
        if selected(source)
            && let Some(target) = presented.get_mut(pid)
        {
            merge_stream(target, source);
        }
    }
}

/// Adds the codec detail of `source` to `target`, which keeps its language and
/// video format. Streams of different types are not merged.
fn merge_stream(target: &mut TsStream, source: &TsStream) {
    if target.stream_type() != source.stream_type() {
        return;
    }
    let base = target.base_mut();
    base.bit_rate = base.bit_rate.max(source.base().bit_rate);
    base.is_vbr = source.base().is_vbr;
    match (target, source) {
        (TsStream::Video(target), TsStream::Video(source)) => {
            target.encoding_profile.clone_from(&source.encoding_profile);
            target.extended_data.clone_from(&source.extended_data);
        }
        (TsStream::Audio(target), TsStream::Audio(source)) => {
            target.channel_count = target.channel_count.max(source.channel_count);
            target.lfe = target.lfe.max(source.lfe);
            target.sample_rate = target.sample_rate.max(source.sample_rate);
            target.bit_depth = target.bit_depth.max(source.bit_depth);
            target.dial_norm = target.dial_norm.min(source.dial_norm);
            if source.audio_mode != TsAudioMode::Unknown {
                target.audio_mode = source.audio_mode;
            }
            target.has_extensions = source.has_extensions;
            target.ext_data.clone_from(&source.ext_data);
            if target.core_stream.is_none() {
                target.core_stream.clone_from(&source.core_stream);
            }
        }
        (TsStream::Graphics(target), TsStream::Graphics(source)) => {
            target.captions = source.captions;
            target.forced_captions = source.forced_captions;
            target.width = source.width;
            target.height = source.height;
            target.caption_ids.clone_from(&source.caption_ids);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
