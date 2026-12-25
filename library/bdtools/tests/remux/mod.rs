//! Remuxes files with the muxer of this library, and reads Matroska files back.

#![allow(dead_code, reason = "every test binary uses a part of this module")]

pub mod transcode;

use std::cell::RefCell;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use bdtools::av::PacketReader;
use bdtools::av::demux::Demuxer;
use bdtools::av::io::AvInput;
use bdtools::av::stream_info::AvStreamInfo;
use bdtools::context::{AppInfo, Context};
use bdtools::ebml::Element;
use bdtools::error::Error;
use bdtools::lang::Tables;
use bdtools::matroska::cluster::{ClusterReader, frame_times};
use bdtools::matroska::compression::{content_encodings, decode_frame};
use bdtools::matroska::index::{ParseMode, index_segment};
use bdtools::matroska::load::load_merged;
use bdtools::matroska::schema::ids;
use bdtools::matroska::track::{self, TrackKind};
use bdtools::matroska::writer::{
    Compression, CueMode, LacingMode, OutTrack, SegmentWriter, WriterOptions,
};
use bdtools::mux::merge;
use bdtools::mux::options::{InputSpec, MergeJob, TrackOptions, TrackSel};
use bdtools::packetizer::PacketizerOptions;
use bdtools::report::Reporter;
use bdtools::rng::UidSource;
use bdtools::source::av::{PacketizedSource, TrackPlan};
use bdtools::source::{ContainerInfo, Source};
use ffmpeg_next::{Packet, codec};

const SCALE: u64 = 1_000_000;

/// Keeps the warnings.
#[derive(Default)]
pub struct Warnings(pub Vec<String>);

impl Reporter for Warnings {
    fn info(&mut self, _: &str) {}
    fn warn(&mut self, msg: &str) {
        self.0.push(msg.to_owned());
    }
    fn progress(&mut self, done: u64, total: u64) {
        assert!(done <= total);
    }
}

/// Muxes one file with the same options for all tracks and returns the warnings.
pub fn remux(input: &Path, output: &Path, options: TrackOptions) -> Result<Vec<String>, Error> {
    let job = MergeJob {
        output: output.to_owned(),
        inputs: vec![InputSpec {
            paths: vec![input.to_owned()],
            tracks: vec![(TrackSel::All, options)],
            ..InputSpec::default()
        }],
        ..MergeJob::default()
    };
    remux_job(&job)
}

/// Runs a job and returns the warnings.
pub fn remux_job(job: &MergeJob) -> Result<Vec<String>, Error> {
    let mut warnings = Warnings::default();
    let langs = Tables::builtin();
    let cancel = AtomicBool::new(false);
    let mut ctx = Context {
        langs: &langs,
        uids: UidSource::Seeded(1),
        cancel: &cancel,
        now: None,
        app: AppInfo::default(),
    };
    merge(job, &mut ctx, &mut warnings)?;
    Ok(warnings.0)
}

/// Two files with one video stream each, as the layers of one stream. The layers take turns in
/// being ahead.
struct Layers<F> {
    demuxers: [Demuxer; 2],
    streams: Vec<AvStreamInfo>,
    /// Alters the data of the second layer.
    change: F,
    /// How many packets were read.
    count: usize,
}

impl<F: Fn(&mut Vec<u8>)> Layers<F> {
    /// The next packet of the second layer.
    fn next_enhancement(&mut self) -> Result<Option<Packet>, Error> {
        let Some((_, packet)) = self.demuxers[1].next()? else {
            return Ok(None);
        };
        let mut data = packet.data().unwrap().to_vec();
        (self.change)(&mut data);
        let mut changed = Packet::copy(&data);
        changed.set_pts(packet.pts());
        changed.set_dts(packet.dts());
        changed.set_duration(packet.duration());
        changed.set_flags(packet.flags());
        Ok(Some(changed))
    }
}

impl<F: Fn(&mut Vec<u8>)> PacketReader for Layers<F> {
    fn format_name(&self) -> &str {
        self.demuxers[0].format_name()
    }
    fn streams(&self) -> &[AvStreamInfo] {
        &self.streams
    }
    fn parameters(&self, stream: usize) -> codec::Parameters {
        self.demuxers[stream].parameters(0)
    }
    fn container(&self) -> &ContainerInfo {
        self.demuxers[0].container()
    }
    fn enhancement_pair(&self) -> Option<(usize, usize)> {
        Some((0, 1))
    }
    fn next(&mut self) -> Result<Option<(usize, Packet)>, Error> {
        const TURNS: [usize; 12] = [1, 1, 0, 0, 0, 1, 0, 0, 1, 1, 1, 0];
        let first = TURNS[self.count % TURNS.len()];
        self.count += 1;
        for layer in [first, 1 - first] {
            let packet = match layer {
                0 => self.demuxers[0].next()?.map(|(_, packet)| packet),
                _ => self.next_enhancement()?,
            };
            if let Some(packet) = packet {
                return Ok(Some((layer, packet)));
            }
        }
        Ok(None)
    }
    fn position(&self) -> (u64, u64) {
        self.demuxers[0].position()
    }
}

/// Writes a file with one video stream, to which the stream of another file is added as the Dolby
/// Vision enhancement layer. `change` can alter the packets of the latter. Returns the warnings.
pub fn remux_layers(
    base: &Path,
    enhancement: &Path,
    output: &Path,
    change: impl Fn(&mut Vec<u8>),
) -> Result<Vec<String>, Error> {
    bdtools::av::init(0);
    let open = |path: &Path| Demuxer::open(AvInput::Path(path.to_owned()), None, &[], true);
    let demuxers = [open(base)?, open(enhancement)?];
    let layers = Layers {
        streams: demuxers
            .iter()
            .map(|demuxer| demuxer.streams()[0].clone())
            .collect(),
        demuxers,
        change,
        count: 0,
    };
    let asked = RefCell::new(Vec::new());
    let plan = |tid, info: &AvStreamInfo| {
        asked.borrow_mut().push((tid, info.width));
        TrackPlan::Copy(PacketizerOptions::default())
    };
    let mut warnings = Warnings::default();
    let langs = Tables::builtin();
    let width = layers.streams[0].width;
    let mut source = PacketizedSource::new(layers, &plan, None, &langs, &mut warnings)?;
    // Only the base layer is a track.
    assert_eq!(asked.into_inner(), [(0, width)]);
    assert_eq!(source.tracks().len(), 1);
    write(&mut source, output)?;
    warnings.0.extend(source.take_warnings());
    Ok(warnings.0)
}

/// Writes all tracks of a source as they are.
fn write(source: &mut dyn Source, output: &Path) -> Result<(), Error> {
    let mut tracks = Vec::new();
    for track in source.tracks() {
        let mut entry = track.entry.clone();
        entry.set(Element::uint(ids::TRACK_NUMBER, track.tid + 1));
        entry.set(Element::uint(ids::TRACK_UID, track.tid + 1));
        tracks.push(OutTrack {
            entry,
            kind: track.kind,
            cue_mode: CueMode::Keyframes,
            compression: Compression::None,
            lacing: LacingMode::Off,
            primary_video: track.kind == TrackKind::Video,
        });
    }
    let info = |duration| {
        Element::master(
            ids::INFO,
            vec![
                Element::uint(ids::TIMESTAMP_SCALE, SCALE),
                Element::text(ids::MUXING_APP, "bdtools"),
                Element::text(ids::WRITING_APP, "bdtools"),
                Element::float(ids::DURATION, duration),
            ],
        )
    };
    let opts = WriterOptions {
        webm: false,
        timestamp_scale: SCALE,
        cluster_max_ns: 5_000 * SCALE,
        cluster_max_blocks: 65_535,
        write_cues: true,
        clusters_in_seek_head: false,
        enable_durations: false,
        chapters_reserve: None,
        tags_reserve: None,
    };
    let file = File::create(output)?;
    let mut writer = SegmentWriter::create(file, opts, info(0.0), tracks, None, None, None)?;
    let mut end = 0;
    while let Some(next) = source.read()? {
        let mut frame = next.frame;
        frame.track = next.tid as usize;
        end = end.max(frame.timestamp as u64 + frame.duration.unwrap_or(0));
        writer.write_frame(frame)?;
    }
    writer.finish(info(end as f64 / SCALE as f64), None, None)?;
    Ok(())
}

/// A track of a Matroska file.
pub struct ReadTrack {
    pub entry: Element,
    /// Timestamp in nanoseconds, without regard to CodecDelay, and data.
    pub frames: Vec<(i64, Vec<u8>)>,
}

/// Reads all tracks of a Matroska file.
pub fn read_tracks(path: &Path) -> Vec<ReadTrack> {
    let mut file = File::open(path).unwrap();
    let index = index_segment(&mut file, ParseMode::Fast).unwrap();
    let Some(tracks) = load_merged(&mut file, &index, ids::TRACKS).unwrap() else {
        return Vec::new();
    };
    let info = load_merged(&mut file, &index, ids::INFO).unwrap().unwrap();
    let mut read: Vec<_> = track::entries(&tracks)
        .map(|entry| ReadTrack {
            entry: entry.clone(),
            frames: Vec::new(),
        })
        .collect();
    let scale = bdtools::matroska::info::timestamp_scale(&info);
    let mut reader = ClusterReader::new(file, &index, scale).unwrap();
    while let Some(record) = reader.next().unwrap() {
        let track = read
            .iter_mut()
            .find(|track| track::number(&track.entry) == Some(record.track))
            .unwrap();
        let times = frame_times(&record, track::default_duration(&track.entry));
        let encodings = content_encodings(&track.entry).unwrap();
        let data = record.frames.into_iter();
        let data = data.map(|data| decode_frame(&encodings, data).unwrap());
        let frames = times.into_iter().map(|(time, _)| time).zip(data);
        track.frames.extend(frames);
    }
    read
}
