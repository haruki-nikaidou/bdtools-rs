//! Playlists and clips as the measurement sees them.
//!
//! The parsers keep the integer fields of the disc. The scan works in
//! floating-point seconds, and its sums end up in the report, so the order of the
//! operations that derive them is part of the output. [`ScanPlaylist`] is also
//! where the demuxer counts.
//!
//! The clip information files list the streams. A playlist presents those of one of
//! its clips, the reference clip, and gets copies of them to count in.

use std::collections::BTreeMap;

use crate::clpi::{self, ClipInfo};
use crate::disc::Sink;
use crate::disc::layout::{BackupFiles, Backups, Dir, Layout};
use crate::error::{BdError, ScanStage};
use crate::mpls::{self, ClipCodec, ClipRef, PlayItem, Playlist, StnTable};
use crate::stream::{Pid, TsAudioMode, TsStream, TsStreamType, TsVideoStream, coded_stream};
use crate::ts::TsStreamFile;
use crate::vfs::{BdFileKind, DiscFs, Entry};

/// Ticks per second of the clock that playlist times are given in.
const TICKS_PER_SECOND: f64 = 45_000.0;

/// The `mark_type` of a chapter.
const CHAPTER_MARK: u8 = 1;

/// Share of the playlist that a play item must exceed for its streams to replace
/// streams that an earlier item declared with the same PID.
const REPLACING_SHARE: f64 = 0.01;

/// A chapter must start more than this many seconds before the playlist ends.
const LAST_CHAPTER_MARGIN: f64 = 1.0;

/// PID of the dependent view of a 3D title. Clip information files do not list it.
pub(super) const MVC_PID: u16 = 0x1012;

/// The stream files that one pass has read, by their names in upper case.
pub(super) type ScannedFiles = BTreeMap<String, TsStreamFile>;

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

/// What the playlists refer to. File names are in upper case.
#[derive(Debug, Default)]
pub(super) struct DiscFiles {
    /// Bytes of the stream files.
    pub(super) stream_sizes: BTreeMap<String, u64>,
    /// Bytes of the interleaved files.
    pub(super) interleaved_sizes: BTreeMap<String, u64>,
    /// The clip information files.
    pub(super) clips: BTreeMap<String, ScanClipInfo>,
}

impl DiscFiles {
    pub(super) fn read(
        fs: &dyn DiscFs,
        layout: &Layout,
        backups: &Backups,
        sink: &mut Sink<'_>,
    ) -> Result<Self, BdError> {
        let mut sizes = |dir: Option<&Dir>, kind| match dir {
            Some(dir) => {
                let sizes = dir.file_sizes(fs, kind);
                sink.absorb(ScanStage::Discovery, dir.name(), BTreeMap::new(), sizes)
            }
            None => Ok(BTreeMap::new()),
        };
        Ok(Self {
            stream_sizes: sizes(layout.stream.as_ref(), BdFileKind::Stream)?,
            interleaved_sizes: sizes(layout.ssif.as_ref(), BdFileKind::Interleaved)?,
            clips: read_clips(fs, &layout.clipinf, &backups.clipinf, sink)?,
        })
    }

    /// Bytes of the interleaved file that belongs to the stream file `name`.
    pub(super) fn interleaved_size(&self, name: &str) -> Option<u64> {
        self.interleaved_sizes.get(&interleaved_name(name)).copied()
    }
}

/// Reads all playlists, sorted by name.
pub(super) fn read_playlists(
    fs: &dyn DiscFs,
    dir: &Dir,
    backup: &BackupFiles,
    sink: &mut Sink<'_>,
) -> Result<Vec<ScanPlaylist>, BdError> {
    let mut files = list_files(fs, dir, BdFileKind::Playlist, sink)?;
    files.sort_by_key(|file| file.name.to_ascii_uppercase());
    let mut playlists = Vec::new();
    for file in files {
        let parse = |name: &str, data: &[u8]| Ok(ScanPlaylist::new(&mpls::parse(name, data)?));
        let playlist = read_parsed(
            fs,
            dir,
            &file.name,
            ScanStage::Playlist,
            backup,
            parse,
            sink,
        )?;
        playlists.extend(playlist);
    }
    Ok(playlists)
}

/// Reads all clip information files. Of names that differ only in case the last
/// one counts.
fn read_clips(
    fs: &dyn DiscFs,
    dir: &Dir,
    backup: &BackupFiles,
    sink: &mut Sink<'_>,
) -> Result<BTreeMap<String, ScanClipInfo>, BdError> {
    let mut clips = BTreeMap::new();
    for file in list_files(fs, dir, BdFileKind::ClipInfo, sink)? {
        let parse = |name: &str, data: &[u8]| Ok(ScanClipInfo::new(&clpi::parse(name, data)?));
        let clip = read_parsed(
            fs,
            dir,
            &file.name,
            ScanStage::ClipInfo,
            backup,
            parse,
            sink,
        )?;
        if let Some(clip) = clip {
            clips.insert(clip.name.clone(), clip);
        }
    }
    Ok(clips)
}

/// Lists the files of a kind; none if the directory cannot be listed.
pub(super) fn list_files(
    fs: &dyn DiscFs,
    dir: &Dir,
    kind: BdFileKind,
    sink: &mut Sink<'_>,
) -> Result<Vec<Entry>, BdError> {
    let files = dir.files_of_kind(fs, kind).map_err(BdError::Io);
    sink.absorb(ScanStage::Discovery, dir.name(), Vec::new(), files)
}

/// Reads and parses a file, or its copy in `backup` if that fails. `None` when
/// neither is usable.
fn read_parsed<T>(
    fs: &dyn DiscFs,
    dir: &Dir,
    name: &str,
    stage: ScanStage,
    backup: &BackupFiles,
    parse: impl Fn(&str, &[u8]) -> Result<T, BdError>,
    sink: &mut Sink<'_>,
) -> Result<Option<T>, BdError> {
    let parse = |name: &str, data: &[u8]| parse(name, data).map(Some);
    let primary = dir.read(fs, name).and_then(|data| parse(name, &data));
    sink.absorb_with_backup(stage, name, None, primary, || {
        backup.recover(fs, name, parse)
    })
}

/// The part of a stream file's name that the clip information file and the
/// interleaved file share with it.
fn clip_stem(name: &str) -> &str {
    name.strip_suffix(".M2TS")
        .or_else(|| name.strip_suffix(".FMTS"))
        .unwrap_or(name)
}

/// The name of the interleaved file that belongs to the stream file `name`.
pub(super) fn interleaved_name(name: &str) -> String {
    format!("{}.SSIF", clip_stem(name))
}

/// A clip of a playlist as a possible reference clip.
#[derive(Debug, Clone, Copy)]
pub(super) struct ClipCandidate<'a> {
    /// The streams of the clip information file.
    pub(super) streams: &'a BTreeMap<u16, TsStream>,
    /// The stream file, if it was read.
    pub(super) scanned: Option<&'a TsStreamFile>,
    length: f64,
    relative_length: f64,
    has_stream_file: bool,
    has_interleaved_file: bool,
}

/// The clips of `playlist` that have clip information. Only clips of further
/// angles may lack it.
pub(super) fn clip_candidates<'a>(
    playlist: &ScanPlaylist,
    files: &'a DiscFiles,
    scanned: &'a ScannedFiles,
) -> Result<Vec<ClipCandidate<'a>>, BdError> {
    let mut candidates = Vec::with_capacity(playlist.stream_clips.len());
    for clip in &playlist.stream_clips {
        let info_name = format!("{}.CLPI", clip_stem(&clip.name));
        if let Some(info) = files.clips.get(&info_name) {
            candidates.push(ClipCandidate {
                streams: &info.streams,
                scanned: scanned.get(&clip.name),
                length: clip.length,
                relative_length: clip.relative_length,
                has_stream_file: files.stream_sizes.contains_key(&clip.name),
                has_interleaved_file: files.interleaved_size(&clip.name).is_some(),
            });
        } else if clip.angle_index == 0 {
            return Err(BdError::MissingClipFile(info_name));
        }
    }
    Ok(candidates)
}

/// Picks the clip whose streams the playlist presents. A later clip replaces the
/// choice if it is the first one with a stream file, if it has more streams and is
/// not very short, or if it is longer and has a stream file.
pub(super) fn select_reference<'a>(clips: &[ClipCandidate<'a>]) -> Option<ClipCandidate<'a>> {
    let mut reference = *clips.first()?;
    for &clip in clips {
        if !reference.has_stream_file && clip.has_stream_file {
            reference = clip;
        }
        if (clip.streams.len() > reference.streams.len() && clip.relative_length > REPLACING_SHARE)
            || (clip.length > reference.length && clip.has_stream_file)
        {
            reference = clip;
        }
    }
    Some(reference)
}

/// Gives `playlist` its own uncounted copies of the reference clip's streams, with
/// what a quick pass found out about them, and of the video streams one more for
/// every further angle.
///
/// `expects_mvc` says that no quick pass has looked for a dependent view. A clip
/// with an interleaved file then gets one, for the full pass to count in;
/// [`remove_absent_mvc`] takes it away if there is none.
pub(super) fn resolve_streams(
    playlist: &mut ScanPlaylist,
    reference: &ClipCandidate<'_>,
    expects_mvc: bool,
) {
    let mut streams: BTreeMap<u16, TsStream> = reference
        .streams
        .iter()
        .map(|(&pid, stream)| (pid, stream.ts_clone()))
        .collect();
    if expects_mvc && reference.has_interleaved_file {
        streams.entry(MVC_PID).or_insert_with(mvc_stream);
    }
    if let Some(file) = reference.scanned {
        if file.interleaved_name.is_some()
            && let Some(mvc) = file.streams.get(&MVC_PID)
        {
            streams.entry(MVC_PID).or_insert_with(|| mvc.ts_clone());
        }
        merge_streams(&mut streams, &file.streams, |_| true);
    }
    playlist.angle_streams = (1..)
        .take(playlist.angle_count)
        .map(|angle_index| angle_copies(&streams, angle_index))
        .collect();
    playlist.streams = streams;
}

fn angle_copies(streams: &BTreeMap<u16, TsStream>, angle_index: i32) -> BTreeMap<u16, TsStream> {
    streams
        .iter()
        .filter(|(_, stream)| stream.base().is_video_stream())
        .map(|(&pid, stream)| {
            let mut copy = stream.ts_clone();
            copy.base_mut().angle_index = angle_index;
            (pid, copy)
        })
        .collect()
}

/// A dependent view of which nothing but its existence is known.
fn mvc_stream() -> TsStream {
    let mut mvc = TsVideoStream::default();
    mvc.base.pid = Pid::new(MVC_PID);
    mvc.base.stream_type = TsStreamType::MvcVideo;
    TsStream::Video(mvc)
}

/// Removes the dependent view that [`resolve_streams`] only expected, if the full
/// pass did not find it. A reference clip that could not be read keeps it.
pub(super) fn remove_absent_mvc(playlist: &mut ScanPlaylist, reference: &ClipCandidate<'_>) {
    if let Some(file) = reference.scanned
        && !file.streams.contains_key(&MVC_PID)
        && !reference.streams.contains_key(&MVC_PID)
    {
        playlist.streams.remove(&MVC_PID);
        for angle in &mut playlist.angle_streams {
            angle.remove(&MVC_PID);
        }
    }
}

/// Resets what a quick pass counted in the clips.
pub(super) fn clear_measurements(playlists: &mut [ScanPlaylist]) {
    for clip in playlists
        .iter_mut()
        .flat_map(|playlist| &mut playlist.stream_clips)
    {
        clip.payload_bytes = 0;
        clip.packet_count = 0;
        clip.packet_seconds = 0.0;
    }
}

pub(super) const fn is_graphics(stream: &TsStream) -> bool {
    matches!(stream, TsStream::Graphics(_))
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
