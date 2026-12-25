//! Files are written to memory and read back with the reader of this crate.

mod clusters;
mod places;

use std::io::Cursor;

use super::*;
use crate::ebml::{decode_element, read_id};
use crate::matroska::block::{Lacing, parse_block};
use crate::matroska::cluster::{BlockRecord, ClusterReader, frame_times};
use crate::matroska::compression::{content_encodings, decode_frame};
use crate::matroska::cues as cue_values;
use crate::matroska::index::{Level1, ParseMode, SegmentIndex, index_segment};
use crate::matroska::load::load_merged;
use crate::matroska::schema::ElementId;

type Buffer = Cursor<Vec<u8>>;

const MS: i64 = 1_000_000;
const SCALE: u64 = 1_000_000;

fn options() -> WriterOptions {
    WriterOptions {
        webm: false,
        timestamp_scale: SCALE,
        cluster_max_ns: 5_000 * SCALE,
        cluster_max_blocks: 65_535,
        write_cues: true,
        clusters_in_seek_head: false,
        enable_durations: false,
        chapters_reserve: None,
        tags_reserve: None,
    }
}

fn info() -> Element {
    Element::master(
        ids::INFO,
        vec![
            Element::uint(ids::TIMESTAMP_SCALE, SCALE),
            Element::text(ids::MUXING_APP, "bdtools"),
            Element::text(ids::WRITING_APP, "bdtools"),
            Element::float(ids::DURATION, 0.0),
        ],
    )
}

fn out_track(number: u64, kind: TrackKind, codec_id: &str) -> OutTrack {
    OutTrack {
        entry: Element::master(
            ids::TRACK_ENTRY,
            vec![
                Element::uint(ids::TRACK_NUMBER, number),
                Element::uint(ids::TRACK_UID, 1000 + number),
                Element::uint(ids::TRACK_TYPE, kind.track_type()),
                Element::text(ids::CODEC_ID, codec_id),
            ],
        ),
        kind,
        cue_mode: CueMode::None,
        compression: Compression::None,
        lacing: LacingMode::Off,
        primary_video: false,
    }
}

fn video() -> OutTrack {
    OutTrack {
        primary_video: true,
        cue_mode: CueMode::Keyframes,
        ..out_track(1, TrackKind::Video, "V_VP9")
    }
}

fn audio() -> OutTrack {
    out_track(2, TrackKind::Audio, "A_OPUS")
}

fn subtitle() -> OutTrack {
    OutTrack {
        cue_mode: CueMode::All,
        ..out_track(3, TrackKind::Subtitle, "S_TEXT/UTF8")
    }
}

/// An audio track with 20 ms per frame.
fn laced(lacing: LacingMode) -> OutTrack {
    let mut track = OutTrack { lacing, ..audio() };
    track
        .entry
        .set(Element::uint(ids::DEFAULT_DURATION, 20 * SCALE));
    track
}

fn frame(track: usize, ms: i64, size: usize) -> Frame {
    Frame {
        track,
        timestamp: ms * MS,
        duration: None,
        keyframe: true,
        discardable: false,
        data: (0..size).map(|i| (i as i64 + ms) as u8).collect(),
        additions: Vec::new(),
        discard_padding: None,
        codec_state: None,
    }
}

fn delta_frame(track: usize, ms: i64, size: usize) -> Frame {
    Frame {
        keyframe: false,
        ..frame(track, ms, size)
    }
}

fn create(opts: WriterOptions, tracks: Vec<OutTrack>) -> SegmentWriter<Buffer> {
    SegmentWriter::create(Buffer::default(), opts, info(), tracks, None, None, None).unwrap()
}

fn mux(opts: WriterOptions, tracks: Vec<OutTrack>, frames: &[Frame]) -> File {
    let mut writer = create(opts, tracks);
    for frame in frames {
        writer.write_frame(frame.clone()).unwrap();
    }
    File::parse(writer.finish(info(), None, None).unwrap())
}

/// A finished file with everything the reader finds in it.
struct File {
    data: Vec<u8>,
    index: SegmentIndex,
    records: Vec<BlockRecord>,
}

impl File {
    /// Also checks what holds for every file: the sizes add up and all positions are right.
    fn parse(out: Buffer) -> Self {
        let data = out.into_inner();
        let mut r = Cursor::new(&data);
        let index = index_segment(&mut r, ParseMode::Full).unwrap();
        let mut reader = ClusterReader::new(&mut r, &index, SCALE).unwrap();
        let mut records = Vec::new();
        while let Some(record) = reader.next().unwrap() {
            records.push(record);
        }
        let file = Self {
            data,
            index,
            records,
        };
        assert_eq!(
            file.index.segment_size,
            Some(file.data.len() as u64 - file.index.data_start)
        );
        let mut end = file.index.data_start;
        for entry in &file.index.entries {
            assert_eq!(entry.pos, end);
            end = entry.data_pos() + entry.size.unwrap();
        }
        assert_eq!(end, file.data.len() as u64);
        for (id, pos) in file.seek_targets(file.index.data_start) {
            assert!(
                file.index
                    .entries
                    .iter()
                    .any(|entry| entry.id == id && entry.pos == pos),
                "no {id} at {pos}"
            );
        }
        file
    }

    /// The IDs and absolute positions in the SeekHead at `pos`.
    fn seek_targets(&self, pos: u64) -> Vec<(ElementId, u64)> {
        let seek_head = decode_element(&self.data[pos as usize..], pos).unwrap();
        assert_eq!(seek_head.id, ids::SEEK_HEAD);
        seek_head
            .children()
            .iter()
            .map(|seek| {
                let id = seek.binary_of(ids::SEEK_ID).unwrap();
                let (id, _) = read_id(&mut &*id).unwrap().unwrap();
                let pos = seek.uint_of(ids::SEEK_POSITION).unwrap();
                (id, self.index.data_start + pos)
            })
            .collect()
    }

    fn seek_target(&self, id: ElementId) -> Option<u64> {
        let targets = self.seek_targets(self.index.data_start);
        let mut positions = targets.iter().filter(|(target, _)| *target == id);
        let pos = positions.next().map(|&(_, pos)| pos);
        assert!(positions.next().is_none());
        pos
    }

    /// The IDs below the Segment in file order.
    fn ids(&self) -> Vec<ElementId> {
        self.index.entries.iter().map(|entry| entry.id).collect()
    }

    fn all(&self, id: ElementId) -> Vec<Level1> {
        let entries = self.index.entries.iter();
        entries.copied().filter(|entry| entry.id == id).collect()
    }

    fn get(&self, id: ElementId) -> Option<Element> {
        load_merged(&mut Cursor::new(&self.data), &self.index, id).unwrap()
    }

    fn entry(&self, index: usize) -> Element {
        let tracks = self.get(ids::TRACKS).unwrap();
        track::entries(&tracks).nth(index).unwrap().clone()
    }

    fn cues(&self) -> Vec<Cue> {
        self.get(ids::CUES)
            .map_or_else(Vec::new, |cues| cue_values::list(&cues))
    }

    /// Follows a cue to its block.
    fn cued_block(&self, cue: &Cue) -> &BlockRecord {
        let cluster_pos = self.index.data_start + cue.cluster_position;
        let cluster = self
            .all(ids::CLUSTER)
            .into_iter()
            .find(|cluster| cluster.pos == cluster_pos)
            .unwrap();
        let block_pos = cluster.data_pos() + cue.relative_position.unwrap();
        self.records
            .iter()
            .find(|record| record.block_pos == block_pos)
            .unwrap()
    }

    /// The timestamps of the blocks in milliseconds, Cluster by Cluster.
    fn clusters(&self) -> Vec<Vec<i64>> {
        self.all(ids::CLUSTER)
            .iter()
            .map(|cluster| {
                self.records
                    .iter()
                    .filter(|record| record.cluster_pos == cluster.pos)
                    .map(|record| record.timestamp / MS)
                    .collect()
            })
            .collect()
    }

    /// The lacing and the relative timestamp in the header of a stored block.
    fn block_header(&self, record: &BlockRecord) -> (Lacing, i16) {
        let element =
            decode_element(&self.data[record.block_pos as usize..], record.block_pos).unwrap();
        let block = element.find(ids::BLOCK).unwrap_or(&element);
        let (header, _) = parse_block(block.as_binary().unwrap(), record.simple).unwrap();
        (header.lacing, header.rel_timestamp)
    }

    /// The frames of all blocks. `tracks` is needed to undo the compression.
    fn frames(&self) -> Vec<Frame> {
        let tracks = self.get(ids::TRACKS).unwrap();
        let entries: Vec<&Element> = track::entries(&tracks).collect();
        let mut frames = Vec::new();
        for record in &self.records {
            let track = entries
                .iter()
                .position(|entry| track::number(entry) == Some(record.track))
                .unwrap();
            let encodings = content_encodings(entries[track]).unwrap();
            let times = frame_times(record, track::default_duration(entries[track]));
            for (data, (timestamp, _)) in record.frames.iter().zip(times) {
                frames.push(Frame {
                    track,
                    timestamp,
                    duration: record.block_duration,
                    keyframe: record.keyframe,
                    discardable: record.discardable,
                    data: decode_frame(&encodings, data.clone()).unwrap(),
                    additions: record.additions.clone(),
                    discard_padding: record.discard_padding,
                    codec_state: record.codec_state.clone(),
                });
            }
        }
        frames
    }
}

#[test]
fn ticks_are_rounded_to_the_nearest() {
    for (ns, expected) in [(0, 0), (499_999, 0), (500_000, 1), (1_499_999, 1)] {
        assert_eq!(ticks(ns, SCALE), expected);
    }
    assert_eq!(ticks(7, 1), 7);
    assert_eq!((ticks(4, 3), ticks(5, 3)), (1, 2));
    assert_eq!(ticks(u64::MAX, u64::MAX), 1);
}

#[test]
fn a_file_without_frames_is_complete() {
    let file = mux(options(), vec![], &[]);
    assert_eq!(
        file.ids(),
        [ids::SEEK_HEAD, ids::VOID, ids::INFO, ids::VOID]
    );
}

#[test]
fn a_cut_off_file_is_still_readable() {
    let mut writer = create(options(), vec![video()]);
    writer.write_frame(frame(0, 0, 10)).unwrap();
    writer.close_cluster().unwrap();
    let data = writer.out.into_inner();
    let index = index_segment(&mut Cursor::new(&data), ParseMode::Full).unwrap();
    assert_eq!(index.segment_size, None);
    assert!(index.first_cluster.is_some());
}

#[test]
fn simple_blocks_keep_their_frames() {
    let frames = [
        frame(0, 0, 100),
        frame(1, 0, 20),
        delta_frame(0, 120, 30),
        Frame {
            discardable: true,
            ..delta_frame(0, 40, 10)
        },
        frame(1, 20, 0),
    ];
    let file = mux(options(), vec![video(), audio()], &frames);
    assert_eq!(file.frames(), frames);
    assert!(file.records.iter().all(|record| record.simple));
}

#[test]
fn block_groups_keep_what_simple_blocks_cannot_store() {
    let mut track = video();
    track
        .entry
        .set(Element::uint(ids::MAX_BLOCK_ADDITION_ID, 200));
    let frames = [
        Frame {
            additions: vec![(1, vec![7; 300]), (200, vec![])],
            ..frame(0, 1000, 20_000)
        },
        Frame {
            codec_state: Some(vec![1, 2, 3]),
            ..delta_frame(0, 1120, 5)
        },
        Frame {
            discard_padding: Some(-13_500_000),
            ..frame(1, 1000, 126)
        },
        Frame {
            duration: Some(2500 * SCALE),
            ..frame(2, 1000, 6)
        },
        Frame {
            duration: Some(0),
            ..frame(2, 1040, 6)
        },
        frame(2, 1060, 6),
    ];
    let file = mux(options(), vec![track, audio(), subtitle()], &frames);
    assert_eq!(file.frames(), frames);
    let simple: Vec<bool> = file.records.iter().map(|record| record.simple).collect();
    assert_eq!(simple, [false, false, false, false, false, true]);
}

#[test]
fn references_are_relative_to_the_previous_frame_of_the_track() {
    // The codec state forces BlockGroups. The second Cluster continues the chain of the first.
    let group = |frame: Frame| Frame {
        codec_state: Some(vec![0]),
        ..frame
    };
    let frames = [
        group(delta_frame(0, 40, 1)),
        frame(1, 0, 1),
        group(delta_frame(0, 160, 1)),
        group(delta_frame(0, 80, 1)),
        group(delta_frame(0, 6000, 1)),
    ];
    let file = mux(options(), vec![video(), audio()], &frames);
    assert_eq!(file.clusters().len(), 2);
    let references: Vec<Option<i64>> = file
        .records
        .iter()
        .map(|record| {
            let bytes = &file.data[record.block_pos as usize..];
            decode_element(bytes, 0)
                .unwrap()
                .int_of(ids::REFERENCE_BLOCK)
        })
        .collect();
    // Without a previous frame it is 0, which stands for an unknown block.
    assert_eq!(
        references,
        [Some(0), None, Some(-120), Some(80), Some(-5920)]
    );
}

#[test]
fn durations_are_written_for_subtitles_or_on_request() {
    let frames = [
        Frame {
            duration: Some(40 * SCALE),
            ..frame(0, 0, 10)
        },
        frame(0, 40, 10),
        Frame {
            duration: Some(40 * SCALE),
            ..frame(1, 0, 10)
        },
    ];
    let tracks = || vec![video(), subtitle()];
    let durations = |file: File| -> Vec<Option<u64>> {
        let records = file.records.iter();
        records.map(|record| record.block_duration).collect()
    };
    let duration = Some(40 * SCALE);
    assert_eq!(
        durations(mux(options(), tracks(), &frames)),
        [None, None, duration]
    );
    let opts = WriterOptions {
        enable_durations: true,
        ..options()
    };
    assert_eq!(
        durations(mux(opts, tracks(), &frames)),
        [duration, None, duration]
    );
}

#[test]
fn frames_that_cannot_be_stored_are_refused() {
    let mut track = video();
    track
        .entry
        .set(Element::uint(ids::MAX_BLOCK_ADDITION_ID, 4));
    let addition = |id| Frame {
        additions: vec![(1, vec![]), (id, vec![])],
        ..frame(0, 0, 1)
    };
    let mut writer = create(options(), vec![track, audio()]);
    writer.write_frame(addition(4)).unwrap();
    let bad = [
        addition(5),
        addition(0),
        Frame {
            track: 1,
            ..addition(1)
        },
        Frame {
            timestamp: -1,
            ..frame(0, 0, 1)
        },
        frame(2, 0, 1),
    ];
    for frame in bad {
        let result = writer.write_frame(frame.clone());
        assert!(matches!(result, Err(Error::Invalid(_))), "{frame:?}");
    }
}

#[test]
fn tracks_need_distinct_numbers() {
    let mut without = video();
    without.entry.remove_all(ids::TRACK_NUMBER);
    for tracks in [vec![without], vec![video(), video()]] {
        let result = SegmentWriter::create(
            Buffer::default(),
            options(),
            info(),
            tracks,
            None,
            None,
            None,
        );
        assert!(matches!(result, Err(Error::Invalid(_))));
    }
}

#[test]
fn every_lacing_mode_keeps_its_frames() {
    let sizes_differ: Vec<Frame> = (0..20)
        .map(|i| frame(0, 20 * i, 100 + 37 * i as usize))
        .collect();
    let sizes_equal: Vec<Frame> = (0..20).map(|i| frame(0, 20 * i, 300)).collect();
    let cases = [
        (LacingMode::Xiph, &sizes_differ, Lacing::Xiph),
        (LacingMode::Ebml, &sizes_differ, Lacing::Ebml),
        (LacingMode::Auto, &sizes_differ, Lacing::Ebml),
        (LacingMode::Auto, &sizes_equal, Lacing::Fixed),
        (LacingMode::Fixed, &sizes_equal, Lacing::Fixed),
    ];
    for (mode, frames, lacing) in cases {
        let file = mux(options(), vec![laced(mode)], frames);
        assert_eq!(file.frames(), **frames, "{mode:?}");
        let counts: Vec<usize> = file.records.iter().map(|r| r.frames.len()).collect();
        assert_eq!(counts, [8, 8, 4], "{mode:?}");
        for record in &file.records {
            assert_eq!(file.block_header(record).0, lacing, "{mode:?}");
        }
        assert_eq!(file.entry(0).uint_of(ids::FLAG_LACING), Some(1));
    }
    // Fixed lacing cannot hold frames of different sizes.
    let file = mux(options(), vec![laced(LacingMode::Fixed)], &sizes_differ);
    assert_eq!(file.frames(), sizes_differ);
    assert_eq!(file.records.len(), 20);
    assert_eq!(file.block_header(&file.records[0]).0, Lacing::None);
}

#[test]
fn only_audio_with_a_default_duration_laces() {
    let mut video = laced(LacingMode::Auto);
    video.kind = TrackKind::Video;
    let no_duration = OutTrack {
        lacing: LacingMode::Auto,
        ..audio()
    };
    for track in [video, no_duration, laced(LacingMode::Off)] {
        let frames = [frame(0, 0, 10), frame(0, 20, 10)];
        let file = mux(options(), vec![track], &frames);
        assert_eq!(file.records.len(), 2);
        assert_eq!(file.entry(0).uint_of(ids::FLAG_LACING), Some(0));
    }
}

#[test]
fn a_lace_ends_where_frames_do_not_fit_together() {
    let counts = |frames: &[Frame]| -> Vec<usize> {
        let mut track = laced(LacingMode::Auto);
        track
            .entry
            .set(Element::uint(ids::MAX_BLOCK_ADDITION_ID, 1));
        let file = mux(options(), vec![track], frames);
        file.records.iter().map(|r| r.frames.len()).collect()
    };
    let run = [frame(0, 0, 9), frame(0, 20, 9), frame(0, 40, 9)];
    assert_eq!(counts(&run), [3]);
    // One tick of rounding is accepted, a gap is not.
    let rounded = [frame(0, 0, 9), frame(0, 21, 9), frame(0, 39, 9)];
    assert_eq!(counts(&rounded), [3]);
    let gap = [frame(0, 0, 9), frame(0, 20, 9), frame(0, 42, 9)];
    assert_eq!(counts(&gap), [2, 1]);

    let changes: [fn(&mut Frame); 5] = [
        |frame| frame.keyframe = false,
        |frame| frame.discardable = true,
        |frame| frame.additions = vec![(1, vec![1])],
        |frame| frame.discard_padding = Some(1),
        |frame| frame.codec_state = Some(vec![1]),
    ];
    for change in changes {
        let mut frames = run.clone();
        change(&mut frames[1]);
        assert_eq!(counts(&frames), [1, 1, 1]);
    }
}

#[test]
fn lacing_reaches_over_blocks_of_other_tracks() {
    let frames = [
        frame(1, 0, 10),
        frame(0, 0, 50),
        frame(1, 20, 10),
        delta_frame(0, 40, 50),
        frame(1, 40, 10),
    ];
    let file = mux(options(), vec![video(), laced(LacingMode::Auto)], &frames);
    let blocks: Vec<(u64, usize)> = file
        .records
        .iter()
        .map(|record| (record.track, record.frames.len()))
        .collect();
    assert_eq!(blocks, [(2, 3), (1, 1), (1, 1)]);
}

#[test]
fn laced_blocks_store_the_sum_of_the_durations() {
    let frames: Vec<Frame> = (0..5)
        .map(|i| Frame {
            // The last frame is shorter, so it has to stand alone.
            duration: Some(if i == 4 { 7 * SCALE } else { 20 * SCALE }),
            ..frame(0, 20 * i, 10)
        })
        .collect();
    let opts = WriterOptions {
        enable_durations: true,
        ..options()
    };
    let file = mux(opts, vec![laced(LacingMode::Auto)], &frames);
    let times: Vec<_> = file
        .records
        .iter()
        .flat_map(|record| frame_times(record, None))
        .collect();
    let expected: Vec<_> = frames.iter().map(|f| (f.timestamp, f.duration)).collect();
    assert_eq!(times, expected);
    assert_eq!(file.records.len(), 2);
}

#[test]
fn zlib_frames_are_smaller_and_unchanged() {
    let mut track = laced(LacingMode::Auto);
    track.compression = Compression::Zlib;
    let frames: Vec<Frame> = (0..4)
        .map(|i| Frame {
            data: vec![i as u8; 1000 + 500 * i as usize],
            ..frame(0, 20 * i, 0)
        })
        .collect();
    let file = mux(options(), vec![track, subtitle()], &frames);
    assert_eq!(file.frames(), frames);
    assert_eq!(file.records.len(), 1);
    assert!(file.records[0].frames.iter().all(|data| data.len() < 100));
    let entry = file.entry(0);
    let encoding = entry
        .find(ids::CONTENT_ENCODINGS)
        .and_then(|encodings| encodings.find(ids::CONTENT_ENCODING))
        .unwrap();
    assert_eq!(encoding.uint_of(ids::CONTENT_ENCODING_SCOPE), Some(1));
    assert!(file.entry(1).find(ids::CONTENT_ENCODINGS).is_none());
}

#[test]
fn bytes_written_counts_waiting_frames() {
    let mut writer = create(options(), vec![video()]);
    let head = writer.bytes_written();
    assert_eq!(head, writer.out.get_ref().len() as u64);
    writer.write_frame(frame(0, 0, 5000)).unwrap();
    assert_eq!(writer.bytes_written(), head + 5000);
    // The next keyframe closes the Cluster.
    writer.write_frame(frame(0, 40, 7)).unwrap();
    let file_len = writer.out.get_ref().len() as u64;
    assert!(file_len > head + 5000);
    assert_eq!(writer.bytes_written(), file_len + 7);
}
