//! The open Cluster: when it ends, which frames share a block, and how its blocks are stored.
//! Nothing here does IO.

use super::{Compression, CueMode, Frame, LacingMode, OutTrack, WriterOptions};
use crate::ebml::{Element, encode, size_len, write_id, write_size};
use crate::error::Error;
use crate::matroska::block::{BlockHeader, Lacing, build_block};
use crate::matroska::compression::{Algorithm, ContentEncoding, encode_frame};
use crate::matroska::schema::ids;
use crate::matroska::track::{self, TrackKind};

/// The most frames that are laced into one block.
const MAX_LACED_FRAMES: usize = 8;

/// A keyframe of the primary video track starts a new Cluster once this many bytes wait.
const MIN_PAYLOAD_BEFORE_KEYFRAME: u64 = 4096;

/// The largest TrackNumber that fits into a block header.
const MAX_TRACK_NUMBER: u64 = (1 << 56) - 2;

/// Converts nanoseconds to Segment ticks, rounded to the nearest one.
pub fn ticks(ns: u64, timestamp_scale: u64) -> u64 {
    ns / timestamp_scale + u64::from(ns % timestamp_scale >= timestamp_scale.div_ceil(2))
}

/// How the frames of a track are laced. Tracks that never lace have no rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LacingRule {
    mode: LacingMode,
    /// Nanoseconds. A reader derives the times of all frames but the first from it.
    default_duration: u64,
}

impl LacingRule {
    pub fn of(track: &OutTrack) -> Option<Self> {
        if track.lacing == LacingMode::Off || track.kind != TrackKind::Audio {
            return None;
        }
        Some(Self {
            mode: track.lacing,
            default_duration: track::default_duration(&track.entry)?,
        })
    }

    fn lacing(self, frames: &[Vec<u8>]) -> Lacing {
        match self.mode {
            _ if frames.len() == 1 => Lacing::None,
            LacingMode::Off => Lacing::None,
            LacingMode::Xiph => Lacing::Xiph,
            LacingMode::Ebml => Lacing::Ebml,
            LacingMode::Fixed => Lacing::Fixed,
            LacingMode::Auto if frames.iter().all(|frame| frame.len() == frames[0].len()) => {
                Lacing::Fixed
            }
            LacingMode::Auto => Lacing::Ebml,
        }
    }

    /// Whether the single frame of `next` can be added to `block`, both of the same track.
    ///
    /// The tick of the frame may differ by one from the time a reader derives. Timestamps that
    /// come from another file were rounded there, and without the tolerance frames whose duration
    /// is not a whole number of ticks would hardly ever share a block.
    fn extends(self, block: &PendingBlock, next: &PendingBlock, timestamp_scale: u64) -> bool {
        let count = block.frames.len();
        let expected = ticks(
            block
                .timestamp
                .saturating_add(self.default_duration.saturating_mul(count as u64)),
            timestamp_scale,
        );
        count < MAX_LACED_FRAMES
            && block.is_laceable()
            && next.is_laceable()
            && block.discardable == next.discardable
            && block.frame_duration == next.frame_duration
            && next.tick.abs_diff(expected) <= 1
            && (self.mode != LacingMode::Fixed || block.frames[0].len() == next.frames[0].len())
    }
}

/// What the writer has to know about a track while it writes frames.
pub(super) struct Track {
    pub number: u64,
    pub kind: TrackKind,
    pub cue_mode: CueMode,
    pub primary_video: bool,
    lacing: Option<LacingRule>,
    encodings: Vec<ContentEncoding>,
    max_block_addition_id: u64,
    /// The tick of the newest frame.
    last_tick: Option<u64>,
}

impl Track {
    pub fn new(track: &OutTrack) -> Result<Self, Error> {
        let number = track::number(&track.entry)
            .filter(|number| (1..=MAX_TRACK_NUMBER).contains(number))
            .ok_or_else(|| Error::Invalid("a track has no valid TrackNumber".into()))?;
        let encodings = match track.compression {
            Compression::None => Vec::new(),
            Compression::Zlib => vec![ContentEncoding {
                algorithm: Algorithm::Zlib,
                frames: true,
                codec_private: false,
            }],
        };
        Ok(Self {
            number,
            kind: track.kind,
            cue_mode: track.cue_mode,
            primary_video: track.primary_video,
            lacing: LacingRule::of(track),
            encodings,
            max_block_addition_id: track::max_block_addition_id(&track.entry),
            last_tick: None,
        })
    }

    /// Turns the next frame of the track into a block of its own.
    pub fn block(&mut self, frame: Frame, opts: &WriterOptions) -> Result<PendingBlock, Error> {
        let timestamp = u64::try_from(frame.timestamp).map_err(|_| {
            Error::Invalid(format!(
                "track {}: negative timestamp {} ns",
                self.number, frame.timestamp
            ))
        })?;
        let valid_ids = 1..=self.max_block_addition_id;
        if let Some((id, _)) = frame
            .additions
            .iter()
            .find(|(id, _)| !valid_ids.contains(id))
        {
            return Err(Error::Invalid(format!(
                "track {}: BlockAddID {id} is not in the range up to the MaxBlockAdditionID {}",
                self.number, self.max_block_addition_id
            )));
        }
        let data = encode_frame(&self.encodings, frame.data)?;
        let tick = ticks(timestamp, opts.timestamp_scale);
        // 0 is the value for "depends on a block that is not known".
        let previous = self.last_tick.replace(tick).unwrap_or(tick);
        let stores_duration = self.kind == TrackKind::Subtitle || opts.enable_durations;
        Ok(PendingBlock {
            track: frame.track,
            timestamp,
            tick,
            keyframe: frame.keyframe,
            discardable: frame.discardable,
            reference: previous.cast_signed() - tick.cast_signed(),
            frame_duration: frame.duration.filter(|_| stores_duration),
            additions: frame.additions,
            discard_padding: frame.discard_padding,
            // Not part of WebM.
            codec_state: frame.codec_state.filter(|_| !opts.webm),
            frames: vec![data],
        })
    }
}

/// A block of the open Cluster.
pub(super) struct PendingBlock {
    /// The index of the track.
    pub track: usize,
    /// Nanoseconds.
    timestamp: u64,
    pub tick: u64,
    pub keyframe: bool,
    discardable: bool,
    /// The tick of the previous frame in the track relative to this one.
    reference: i64,
    /// The duration of each frame in nanoseconds; only set when it has to be stored.
    frame_duration: Option<u64>,
    additions: Vec<(u64, Vec<u8>)>,
    discard_padding: Option<i64>,
    codec_state: Option<Vec<u8>>,
    /// The frames as they are stored.
    frames: Vec<Vec<u8>>,
}

impl PendingBlock {
    /// The BlockDuration in ticks.
    pub fn duration(&self, timestamp_scale: u64) -> Option<u64> {
        let duration = self
            .frame_duration?
            .saturating_mul(self.frames.len() as u64);
        Some(ticks(duration, timestamp_scale))
    }

    fn is_laceable(&self) -> bool {
        self.keyframe
            && self.additions.is_empty()
            && self.discard_padding.is_none()
            && self.codec_state.is_none()
    }

    /// Whether it has something that a SimpleBlock cannot store.
    fn needs_group(&self) -> bool {
        !self.additions.is_empty()
            || self.discard_padding.is_some()
            || self.codec_state.is_some()
            || self.frame_duration.is_some()
    }

    fn encode(&self, track: &Track, rel_timestamp: i16, timestamp_scale: u64, out: &mut Vec<u8>) {
        let simple = !self.needs_group();
        let lacing = track
            .lacing
            .map_or(Lacing::None, |rule| rule.lacing(&self.frames));
        let header = BlockHeader {
            track: track.number,
            rel_timestamp,
            keyframe: self.keyframe,
            invisible: false,
            discardable: self.discardable,
            lacing,
        };
        // A single frame can be large, so it is copied straight to `out` behind a block that was
        // built without it. Laced frames are small.
        let mut block = Vec::new();
        let data: &[u8] = if lacing == Lacing::None {
            build_block(&header, simple, &[&[]], &mut block);
            &self.frames[0]
        } else {
            let frames: Vec<&[u8]> = self.frames.iter().map(Vec::as_slice).collect();
            build_block(&header, simple, &frames, &mut block);
            &[]
        };
        let block_len = (block.len() + data.len()) as u64;
        let mut others = Vec::new();
        if simple {
            write_id(out, ids::SIMPLE_BLOCK);
        } else {
            for element in self.group_elements(timestamp_scale) {
                encode(&element, &mut others);
            }
            let id_len = 1;
            let group_len =
                id_len + u64::from(size_len(block_len)) + block_len + others.len() as u64;
            write_id(out, ids::BLOCK_GROUP);
            write_size(out, group_len, None);
            write_id(out, ids::BLOCK);
        }
        write_size(out, block_len, None);
        out.extend_from_slice(&block);
        out.extend_from_slice(data);
        out.extend_from_slice(&others);
    }

    /// The children of the BlockGroup behind the Block.
    fn group_elements(&self, timestamp_scale: u64) -> Vec<Element> {
        let mut elements = Vec::new();
        if !self.additions.is_empty() {
            let more = self
                .additions
                .iter()
                .map(|(id, data)| {
                    Element::master(
                        ids::BLOCK_MORE,
                        vec![
                            Element::uint(ids::BLOCK_ADD_ID, *id),
                            Element::binary(ids::BLOCK_ADDITIONAL, data.as_slice()),
                        ],
                    )
                })
                .collect();
            elements.push(Element::master(ids::BLOCK_ADDITIONS, more));
        }
        if let Some(duration) = self.duration(timestamp_scale) {
            elements.push(Element::uint(ids::BLOCK_DURATION, duration));
        }
        if !self.keyframe {
            elements.push(Element::int(ids::REFERENCE_BLOCK, self.reference));
        }
        if let Some(state) = &self.codec_state {
            elements.push(Element::binary(ids::CODEC_STATE, state.as_slice()));
        }
        if let Some(padding) = self.discard_padding {
            elements.push(Element::int(ids::DISCARD_PADDING, padding));
        }
        elements
    }
}

/// How full a Cluster is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Fill {
    pub min_tick: u64,
    pub max_tick: u64,
    pub blocks: usize,
    /// The bytes of all stored frames.
    pub payload: u64,
}

/// What decides whether a frame still goes into the open Cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NextFrame {
    pub tick: u64,
    /// It is not laced to a block that is already there.
    pub starts_block: bool,
    pub primary_video_keyframe: bool,
}

/// Whether the Cluster has to end before the next frame.
pub(super) fn closes_before(fill: &Fill, next: &NextFrame, opts: &WriterOptions) -> bool {
    // The Timestamp of the Cluster is its smallest tick, so the span is the largest offset.
    let span = fill.max_tick.max(next.tick) - fill.min_tick.min(next.tick);
    i16::try_from(span).is_err()
        || span.saturating_mul(opts.timestamp_scale) > opts.cluster_max_ns
        || (next.starts_block && fill.blocks as u64 >= opts.cluster_max_blocks.into())
        || (next.primary_video_keyframe && fill.payload >= MIN_PAYLOAD_BEFORE_KEYFRAME)
}

/// The frames that wait until their Cluster is complete.
pub(super) struct OpenCluster {
    /// In the order the frames arrived; a laced block is at the place of its first frame.
    pub blocks: Vec<PendingBlock>,
    pub fill: Fill,
}

impl OpenCluster {
    pub fn new(first_tick: u64) -> Self {
        Self {
            blocks: Vec::new(),
            fill: Fill {
                min_tick: first_tick,
                max_tick: first_tick,
                blocks: 0,
                payload: 0,
            },
        }
    }

    /// The index of the block that the frame of `next` can be laced to.
    pub fn lace_for(
        &self,
        next: &PendingBlock,
        track: &Track,
        timestamp_scale: u64,
    ) -> Option<usize> {
        let rule = track.lacing?;
        let last = self
            .blocks
            .iter()
            .rposition(|block| block.track == next.track)?;
        rule.extends(&self.blocks[last], next, timestamp_scale)
            .then_some(last)
    }

    /// Adds a frame, as a new block or to the block with the index `lace`.
    pub fn push(&mut self, mut block: PendingBlock, lace: Option<usize>) {
        self.fill.min_tick = self.fill.min_tick.min(block.tick);
        self.fill.max_tick = self.fill.max_tick.max(block.tick);
        self.fill.payload += block
            .frames
            .iter()
            .map(|frame| frame.len() as u64)
            .sum::<u64>();
        match lace {
            Some(index) => self.blocks[index].frames.append(&mut block.frames),
            None => self.blocks.push(block),
        }
        self.fill.blocks = self.blocks.len();
    }

    /// Appends the payload of the Cluster and returns the offset of every block in it.
    pub fn encode(&self, tracks: &[Track], timestamp_scale: u64, out: &mut Vec<u8>) -> Vec<u64> {
        let start = out.len();
        encode(&Element::uint(ids::TIMESTAMP, self.fill.min_tick), out);
        let mut offsets = Vec::with_capacity(self.blocks.len());
        for block in &self.blocks {
            offsets.push((out.len() - start) as u64);
            let rel_timestamp = i16::try_from(block.tick - self.fill.min_tick)
                .expect("the Cluster ends before the offsets become too large");
            block.encode(&tracks[block.track], rel_timestamp, timestamp_scale, out);
        }
        offsets
    }
}
