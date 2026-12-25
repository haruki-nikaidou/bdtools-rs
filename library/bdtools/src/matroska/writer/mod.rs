//! Writes Matroska and WebM files.
//!
//! [`SegmentWriter::create`] writes everything in front of the Clusters,
//! [`SegmentWriter::write_frame`] collects frames and writes them Cluster by Cluster, and
//! [`SegmentWriter::finish`] adds what is known only at the end. The layout of a file is:
//!
//! 1. the EBML header and the start of the Segment
//! 2. 256 bytes for the SeekHead
//! 3. Info, Tracks and a Void of 1024 bytes
//! 4. Chapters or the reserve for them, Attachments, Tags or the reserve for them
//! 5. the Clusters
//! 6. Chapters and Tags that did not fit in front of the Clusters
//! 7. Cues and, if requested, a second SeekHead that lists all Clusters
//!
//! The decisions and the encoding are pure functions in the submodules; only the methods of
//! [`SegmentWriter`] do IO.

mod cluster;
mod cues;
mod finish;
mod layout;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::io::{Seek, Write};

use crate::ebml::{Element, encode, write_id, write_size, write_unknown_size};
use crate::error::Error;
use crate::matroska::cues::Cue;
use crate::matroska::info;
use crate::matroska::schema::ids;
use crate::matroska::track::{self, TrackKind};

pub use cluster::ticks;
use cluster::{LacingRule, NextFrame, OpenCluster, Track};
use layout::Slot;

/// One frame of a track. All times are nanoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The index of the track in the list given to [`SegmentWriter::create`].
    pub track: usize,
    pub timestamp: i64,
    /// Stored for subtitle tracks, and for all tracks with [`WriterOptions::enable_durations`].
    pub duration: Option<u64>,
    pub keyframe: bool,
    /// Stored in a SimpleBlock only, that is, when the frame has none of the fields below and no
    /// stored duration.
    pub discardable: bool,
    pub data: Vec<u8>,
    /// BlockAddID and BlockAdditional.
    pub additions: Vec<(u64, Vec<u8>)>,
    pub discard_padding: Option<i64>,
    /// Left out in WebM files.
    pub codec_state: Option<Vec<u8>>,
}

/// Which blocks of a track the Cues list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueMode {
    None,
    Keyframes,
    All,
    /// The first block of the track in every Cluster.
    FirstPerCluster,
}

/// How the frames of a track are compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// Frames are stored as they are given. ContentEncodings in the entry are kept.
    None,
    Zlib,
}

/// How several frames of an audio track are put into one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LacingMode {
    Off,
    /// `Fixed` for frames of equal size, `Ebml` otherwise.
    Auto,
    Xiph,
    Ebml,
    Fixed,
}

/// A track of the output file.
#[derive(Debug, Clone, PartialEq)]
pub struct OutTrack {
    /// The complete TrackEntry with a unique TrackNumber. The writer sets FlagLacing, and
    /// ContentEncodings according to `compression`.
    pub entry: Element,
    pub kind: TrackKind,
    pub cue_mode: CueMode,
    pub compression: Compression,
    /// Applies to audio tracks whose entry has a DefaultDuration.
    pub lacing: LacingMode,
    /// Keyframes of this track start new Clusters.
    pub primary_video: bool,
}

/// Settings for a whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterOptions {
    /// Write a WebM file: other codecs are refused, other elements are left out.
    pub webm: bool,
    /// Nanoseconds per tick; the Info must say the same.
    pub timestamp_scale: u64,
    /// The longest time between two blocks in a Cluster.
    pub cluster_max_ns: u64,
    pub cluster_max_blocks: u32,
    pub write_cues: bool,
    /// Write a second SeekHead that lists all Clusters.
    pub clusters_in_seek_head: bool,
    /// Store the durations of all frames, not only of subtitles.
    pub enable_durations: bool,
    /// Bytes to keep free in front of the Clusters for Chapters given to `finish`, at least 2.
    pub chapters_reserve: Option<u64>,
    /// Like `chapters_reserve`, for Tags.
    pub tags_reserve: Option<u64>,
}

/// Writes one Segment, see the [module documentation](self).
///
/// The output gets few and large writes, so it does not need a buffer. After an error the file is
/// incomplete and the writer cannot go on.
pub struct SegmentWriter<W: Write + Seek> {
    out: W,
    opts: WriterOptions,
    /// The end of the file so far. All positions are absolute unless they say otherwise.
    pos: u64,
    /// The start of the Segment payload, which is the place of the first SeekHead.
    data_start: u64,
    info_pos: u64,
    info_payload_len: u64,
    tracks_pos: Option<u64>,
    attachments_pos: Option<u64>,
    chapters: Option<Slot>,
    tags: Option<Slot>,
    tracks: Vec<Track>,
    cluster: Option<OpenCluster>,
    /// The places of the written Clusters in the Segment payload.
    clusters: Vec<u64>,
    cues: Vec<Cue>,
    /// The payload of the Cluster that is being written, kept to reuse the allocation.
    buf: Vec<u8>,
}

impl<W: Write + Seek> SegmentWriter<W> {
    /// Writes everything in front of the Clusters to `out`, which must be empty.
    ///
    /// `info` must be as long as the final one, so it needs a Duration (0.0) if the final one has
    /// one; see [`SegmentWriter::finish`]. Elements without children count as `None`.
    pub fn create(
        mut out: W,
        opts: WriterOptions,
        mut info: Element,
        tracks: Vec<OutTrack>,
        chapters: Option<Element>,
        attachments: Option<Element>,
        tags: Option<Element>,
    ) -> Result<Self, Error> {
        check_timestamp_scale(&info, &opts)?;
        if opts.webm {
            check_webm_tracks(&tracks)?;
            layout::retain_webm(&mut info);
        }
        let states = tracks
            .iter()
            .map(Track::new)
            .collect::<Result<Vec<_>, _>>()?;
        let mut numbers = HashSet::new();
        if let Some(track) = states.iter().find(|track| !numbers.insert(track.number)) {
            return Err(Error::Invalid(format!(
                "two tracks have the TrackNumber {}",
                track.number
            )));
        }
        let entries = tracks.into_iter().map(track_entry).collect();
        let tracks = layout::level1(Some(Element::master(ids::TRACKS, entries)), opts.webm);
        let chapters = layout::level1(chapters, opts.webm);
        let attachments = layout::level1(attachments, opts.webm);
        let tags = layout::level1(tags, opts.webm);
        let elements = [&tracks, &chapters, &attachments, &tags];
        let version = layout::doc_type_version(elements.into_iter().flatten().chain([&info]));

        let mut head = Vec::new();
        encode(&layout::ebml_header(opts.webm, version), &mut head);
        write_id(&mut head, ids::SEGMENT);
        write_unknown_size(&mut head, layout::SEGMENT_SIZE_WIDTH);
        let data_start = head.len() as u64;
        layout::write_void(&mut head, layout::SEEK_HEAD_REGION);
        let info_pos = head.len() as u64;
        encode(&info, &mut head);
        let tracks_pos = layout::write_slot(&mut head, tracks.as_ref(), None)?.map(|slot| slot.pos);
        layout::write_void(&mut head, layout::TRACKS_PADDING);
        let chapters = layout::write_slot(&mut head, chapters.as_ref(), opts.chapters_reserve)?;
        let attachments_pos =
            layout::write_slot(&mut head, attachments.as_ref(), None)?.map(|slot| slot.pos);
        let tags = layout::write_slot(&mut head, tags.as_ref(), opts.tags_reserve)?;
        out.write_all(&head)?;

        Ok(Self {
            out,
            pos: head.len() as u64,
            data_start,
            info_pos,
            info_payload_len: layout::payload_len(&info),
            tracks_pos,
            attachments_pos,
            chapters,
            tags,
            tracks: states,
            cluster: None,
            clusters: Vec::new(),
            cues: Vec::new(),
            buf: Vec::new(),
            opts,
        })
    }

    /// Adds a frame. The frames of all tracks come in the order they shall have in the file, and
    /// those of one track in decoding order; timestamps may go back and forth.
    ///
    /// A negative timestamp, a BlockAddID that the MaxBlockAdditionID of the track does not cover
    /// and an unknown track index are [`Error::Invalid`].
    pub fn write_frame(&mut self, frame: Frame) -> Result<(), Error> {
        let track = self
            .tracks
            .get_mut(frame.track)
            .ok_or_else(|| Error::Invalid(format!("there is no track {}", frame.track)))?;
        let block = track.block(frame, &self.opts)?;
        let mut lace = None;
        if let Some(cluster) = &self.cluster {
            lace = cluster.lace_for(&block, track, self.opts.timestamp_scale);
            let next = NextFrame {
                tick: block.tick,
                starts_block: lace.is_none(),
                primary_video_keyframe: track.primary_video && block.keyframe,
            };
            if cluster::closes_before(&cluster.fill, &next, &self.opts) {
                self.close_cluster()?;
                lace = None;
            }
        }
        self.cluster
            .get_or_insert_with(|| OpenCluster::new(block.tick))
            .push(block, lace);
        Ok(())
    }

    /// The size of the file so far, with the frames that wait for the end of their Cluster but
    /// without the headers of their blocks and without the Cues.
    pub fn bytes_written(&self) -> u64 {
        self.pos
            + self
                .cluster
                .as_ref()
                .map_or(0, |cluster| cluster.fill.payload)
    }

    /// About the size the file would have if it was finished now, apart from the elements given to
    /// `finish`.
    pub fn expected_len(&self) -> u64 {
        // An ID, a size and a block header; and a CuePoint with everything in it.
        const BLOCK_OVERHEAD: u64 = 8;
        const CUE_LEN: u64 = 24;
        let waiting = self
            .cluster
            .as_ref()
            .map_or(0, |cluster| cluster.fill.blocks);
        self.bytes_written() + waiting as u64 * BLOCK_OVERHEAD + self.cues.len() as u64 * CUE_LEN
    }

    /// Writes the open Cluster, if there is one.
    fn close_cluster(&mut self) -> Result<(), Error> {
        let Some(cluster) = self.cluster.take() else {
            return Ok(());
        };
        let scale = self.opts.timestamp_scale;
        let position = self.pos - self.data_start;
        self.buf.clear();
        let offsets = cluster.encode(&self.tracks, scale, &mut self.buf);
        let mut header = Vec::new();
        write_id(&mut header, ids::CLUSTER);
        write_size(&mut header, self.buf.len() as u64, None);
        self.out.write_all(&header)?;
        self.out.write_all(&self.buf)?;
        self.pos += (header.len() + self.buf.len()) as u64;
        if self.opts.write_cues {
            self.cues.extend(cues::cluster_cues(
                &cluster.blocks,
                &offsets,
                &self.tracks,
                position,
                scale,
            ));
        }
        self.clusters.push(position);
        Ok(())
    }
}

/// The entry as it is written.
fn track_entry(track: OutTrack) -> Element {
    let laces = LacingRule::of(&track).is_some();
    let mut entry = track.entry;
    entry.set(Element::uint(ids::FLAG_LACING, laces.into()));
    if track.compression == Compression::Zlib {
        entry.set(layout::zlib_encodings());
    }
    entry
}

fn check_timestamp_scale(info: &Element, opts: &WriterOptions) -> Result<(), Error> {
    if opts.timestamp_scale == 0 || info::timestamp_scale(info) != opts.timestamp_scale {
        return Err(Error::Invalid(format!(
            "the segment info does not have the timestamp scale {}",
            opts.timestamp_scale
        )));
    }
    Ok(())
}

/// Refuses tracks that a WebM file must not have. [`SegmentWriter::create`] does the same, but by
/// then the output file exists.
pub(crate) fn check_webm_tracks(tracks: &[OutTrack]) -> Result<(), Error> {
    for track in tracks {
        let codec_id = track::codec_id(&track.entry);
        let allowed = matches!(
            codec_id,
            "V_VP8" | "V_VP9" | "V_AV1" | "A_VORBIS" | "A_OPUS"
        ) || codec_id.starts_with("D_WEBVTT/");
        if !allowed {
            return Err(Error::Invalid(format!(
                "WebM files cannot contain tracks with the CodecID '{codec_id}'"
            )));
        }
        // WebM has ContentEncodings for encryption only.
        if track.compression != Compression::None
            || track.entry.find(ids::CONTENT_ENCODINGS).is_some()
        {
            return Err(Error::Invalid(
                "WebM files cannot contain compressed tracks".into(),
            ));
        }
    }
    Ok(())
}
