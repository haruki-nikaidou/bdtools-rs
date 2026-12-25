//! Muxing: combining the tracks of several inputs into Matroska files.
//!
//! [`merge`] prepares everything that can fail before it creates the output, then moves frames
//! from the inputs to the output until all inputs end.

mod interleave;
mod metadata;
pub mod options;
mod output;
mod sync;
mod tracks;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::track::TrackKind;
use crate::matroska::writer::{WriterOptions, check_webm_tracks};
use crate::report::Reporter;
use crate::rng::UidSource;
use crate::source::{self, OpenPurpose, Source, SourceTrack};
use interleave::{Chain, Feed, Interleaver};
use metadata::{CopiedTrack, InfoTemplate, MetadataSource};
use options::{ClusterLength, GlobalOptions, InputSpec, MergeJob};
use output::{OutputFile, OutputPlan, StatisticsPlan};
use sync::Timeline;
use tracks::{Selected, TrackRole, UsedUids};

const DEFAULT_CLUSTER_NS: u64 = 5_000_000_000;
const DEFAULT_CLUSTER_BLOCKS: u32 = 65_535;

/// What a run has done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeOutcome {
    /// The files that were written, in order. Empty when `--abort-on-warnings` stopped the run
    /// before there was one.
    pub files: Vec<PathBuf>,
    pub warnings: usize,
}

/// Muxes the inputs of `job` into its output.
///
/// When `ctx.cancel` becomes true, the output is completed with what it has so far and the result
/// is [`Error::Cancelled`]. With `abort_on_warnings`, the first warning stops the run in the same
/// way, but that is a success with one warning.
pub fn merge(
    job: &MergeJob,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<MergeOutcome, Error> {
    check(job)?;
    if let Some(seed) = job.global.deterministic {
        ctx.uids = UidSource::Seeded(seed);
    }
    let mut monitor = Monitor {
        reporter,
        cancel: ctx.cancel,
        warnings: 0,
        abort_on_warnings: job.global.abort_on_warnings,
    };
    let mut files = Vec::new();
    if let Some(prepared) = prepare(job, ctx, &mut monitor)? {
        files = run(job, prepared, ctx, &mut monitor)?;
    }
    if ctx.cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(MergeOutcome {
        files,
        warnings: monitor.warnings,
    })
}

/// Counts the warnings on their way to the front-end and knows when to stop.
struct Monitor<'a> {
    reporter: &'a mut dyn Reporter,
    cancel: &'a AtomicBool,
    warnings: usize,
    abort_on_warnings: bool,
}

impl Monitor<'_> {
    fn should_stop(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || (self.abort_on_warnings && self.warnings > 0)
    }
}

impl Reporter for Monitor<'_> {
    fn info(&mut self, msg: &str) {
        self.reporter.info(msg);
    }

    fn warn(&mut self, msg: &str) {
        self.warnings += 1;
        self.reporter.warn(msg);
    }

    fn progress(&mut self, done: u64, total: u64) {
        self.reporter.progress(done, total);
    }
}

/// Refuses jobs that cannot work, before anything is opened.
fn check(job: &MergeJob) -> Result<(), Error> {
    let unsupported = [
        ("--split", job.split.is_some()),
        ("linking files", job.link != options::LinkOptions::default()),
        (
            "appending files",
            !job.append_to.is_empty() || job.inputs.iter().any(|input| input.append),
        ),
    ];
    if let Some((what, _)) = unsupported.into_iter().find(|&(_, wanted)| wanted) {
        return Err(Error::Unsupported(format!("{what} is not possible yet")));
    }
    for input in &job.inputs {
        input.file.check()?;
        if input.paths.iter().any(|path| is_same(path, &job.output)) {
            return Err(Error::Invalid(format!(
                "{} is both an input and the output",
                job.output.display()
            )));
        }
    }
    Ok(())
}

/// Whether two paths lead to the same existing file.
fn is_same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// An input with its reader.
struct OpenInput {
    /// The input in messages.
    name: String,
    spec: InputSpec,
    source: Box<dyn Source>,
}

impl OpenInput {
    fn track(&self, tid: u64) -> &SourceTrack {
        let mut tracks = self.source.tracks().iter();
        tracks
            .find(|track| track.tid == tid)
            .expect("only tracks of the source are selected")
    }
}

/// Everything that is known before the first frame.
struct Prepared {
    chains: Vec<Chain>,
    plan: OutputPlan,
    info: InfoTemplate,
    /// A Chapters element, maybe without children.
    chapters: Element,
    /// The chain whose end ends the run.
    stop_after: Option<usize>,
}

/// Opens the inputs and plans the output. `None` when the run has to stop.
fn prepare(
    job: &MergeJob,
    ctx: &mut Context,
    monitor: &mut Monitor<'_>,
) -> Result<Option<Prepared>, Error> {
    let mut inputs = Vec::with_capacity(job.inputs.len());
    let mut selected = Vec::new();
    for (index, spec) in job.inputs.iter().enumerate() {
        let mut input = open(spec, &job.global, ctx, monitor)?;
        let tids = tracks::select(&input.name, spec, input.source.tracks(), monitor)?;
        input.source.select(&tids)?;
        selected.extend(tids.into_iter().map(|tid| Selected {
            input: index,
            tid,
            kind: input.track(tid).kind,
        }));
        inputs.push(input);
        if monitor.should_stop() {
            return Ok(None);
        }
    }
    for (input, tid) in &job.track_order {
        let is_copied = |track: &Selected| track.input == *input && track.tid == *tid;
        if !selected.iter().any(is_copied) {
            monitor.warn(&format!(
                "the track order names track {tid} of input {input}, which is not copied"
            ));
        }
    }
    tracks::sort(&mut selected, &job.track_order);
    let first_of = |kind| selected.iter().position(|track| track.kind == kind);
    let first_video = first_of(TrackKind::Video);
    let first_audio = first_of(TrackKind::Audio);

    let mut uids = UsedUids::default();
    let mut out_tracks = Vec::with_capacity(selected.len());
    let mut track_uids = Vec::with_capacity(selected.len());
    let mut feeds: Vec<HashMap<u64, Feed>> = inputs.iter().map(|_| HashMap::new()).collect();
    let mut copied: Vec<Vec<CopiedTrack>> = inputs.iter().map(|_| Vec::new()).collect();
    for (index, &Selected { input, tid, .. }) in selected.iter().enumerate() {
        let of = &inputs[input];
        let track = of.track(tid);
        let options = of.spec.track_options(tid);
        let wanted = track.uid.filter(|_| !of.spec.file.regenerate_track_uids);
        let role = TrackRole {
            number: index as u64 + 1,
            uid: uids.take(wanted, &mut ctx.uids),
            primary_video: first_video == Some(index),
            leads_cues: first_video.is_none() && first_audio == Some(index),
        };
        out_tracks.push(tracks::out_track(
            track,
            &options,
            &job.global,
            role,
            ctx.langs,
        ));
        track_uids.push(role.uid);
        copied[input].push(CopiedTrack {
            tid,
            source_uid: track.uid,
            uid: role.uid,
            with_tags: of
                .spec
                .file
                .selects_track_tags(tid, track.language.as_ref()),
        });
        let timeline = Timeline::load(track, &options)?;
        feeds[input].insert(tid, Feed::new(index, timeline));
        if job.global.verbose > 0 {
            monitor.info(&format!(
                "{}: track {tid} ({}) becomes track {}",
                of.name, track.codec_label, role.number
            ));
        }
    }
    // Tracks may refer to each other.
    for (track, &Selected { input, .. }) in out_tracks.iter_mut().zip(&selected) {
        let references = [ids::TRACK_PLANE_UID, ids::TRACK_JOIN_UID];
        track
            .entry
            .remap(&references, &CopiedTrack::changes(&copied[input]));
    }

    let sources: Vec<MetadataSource> = inputs
        .iter()
        .zip(copied)
        .map(|(input, tracks)| MetadataSource {
            name: &input.name,
            spec: &input.spec,
            container: input.source.container(),
            tracks,
        })
        .collect();
    let metadata = metadata::collect(job, &sources, ctx, monitor)?;
    let has_content = !metadata.chapters.children().is_empty()
        || !metadata.tags.is_empty()
        || !metadata.attachments.is_empty();
    if out_tracks.is_empty() && !has_content {
        return Err(Error::Invalid("there is nothing to write".into()));
    }
    if job.is_webm() {
        check_webm_tracks(&out_tracks)?;
    }
    let timestamp_scale = metadata::timestamp_scale(&job.global, &out_tracks);
    let title = inputs
        .first()
        .and_then(|input| input.source.container().title.as_deref());
    let info = InfoTemplate::new(&job.global, title, timestamp_scale, ctx)?;
    if monitor.should_stop() {
        return Ok(None);
    }

    let plan = OutputPlan {
        writer: writer_options(job, timestamp_scale),
        tracks: out_tracks,
        track_uids,
        tags: metadata.tags,
        attachments: metadata.attachments,
        statistics: (!job.global.disable_track_statistics_tags).then(|| StatisticsPlan {
            writing_app: ctx.app.writing_app.clone(),
            date: ctx.now.filter(|_| job.global.deterministic.is_none()),
        }),
        flush_on_close: job.global.flush_on_close,
    };
    let chains = inputs
        .into_iter()
        .zip(feeds)
        .map(|(input, feeds)| Chain {
            name: input.name,
            source: input.source,
            feeds,
        })
        .collect();
    Ok(Some(Prepared {
        chains,
        plan,
        info,
        chapters: metadata.chapters,
        stop_after: first_video
            .filter(|_| job.global.stop_after_video_ends)
            .map(|index| selected[index].input),
    }))
}

fn open(
    spec: &InputSpec,
    global: &GlobalOptions,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<OpenInput, Error> {
    let mut spec = spec.clone();
    spec.file.probe_range_percentage = global.probe_range_percentage;
    spec.file
        .default_language
        .clone_from(&global.default_language);
    let source = source::open(&spec, OpenPurpose::Mux, ctx, reporter)?;
    let names: Vec<String> = spec
        .paths
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    Ok(OpenInput {
        name: names.join(" + "),
        spec,
        source,
    })
}

fn writer_options(job: &MergeJob, timestamp_scale: u64) -> WriterOptions {
    let global = &job.global;
    let (cluster_max_ns, cluster_max_blocks) = match global.cluster_length {
        None => (DEFAULT_CLUSTER_NS, DEFAULT_CLUSTER_BLOCKS),
        Some(ClusterLength::Blocks(blocks)) => (DEFAULT_CLUSTER_NS, blocks),
        Some(ClusterLength::Duration(ns)) => (ns, DEFAULT_CLUSTER_BLOCKS),
    };
    WriterOptions {
        webm: job.is_webm(),
        timestamp_scale,
        cluster_max_ns,
        cluster_max_blocks,
        write_cues: !global.no_cues,
        clusters_in_seek_head: global.clusters_in_meta_seek,
        enable_durations: global.enable_durations,
        chapters_reserve: None,
        tags_reserve: None,
    }
}

/// Moves the frames to the output and returns the files that were written.
fn run(
    job: &MergeJob,
    prepared: Prepared,
    ctx: &mut Context,
    monitor: &mut Monitor<'_>,
) -> Result<Vec<PathBuf>, Error> {
    let Prepared {
        chains,
        plan,
        info,
        chapters,
        stop_after,
    } = prepared;
    let mut frames = Interleaver::new(chains, monitor)?;
    let generate = job.global.generate_chapters;
    // Generated chapters are known only at the end, and there is one Chapters element.
    let early_chapters = generate.is_none().then(|| chapters.clone());
    let info = info.info(0, ctx);
    let mut output = OutputFile::create(&job.output, &plan, 0, info, early_chapters)?;
    while !monitor.should_stop() {
        let Some(next) = frames.next(monitor)? else {
            break;
        };
        output.write(next.frame)?;
        let (done, total) = frames.position();
        monitor.progress(done, total);
        if stop_after.is_some_and(|chain| frames.has_ended(chain)) {
            break;
        }
    }
    let late_chapters = match generate {
        Some(mode) => {
            let duration = output.duration();
            let mut generated = metadata::generated_chapters(mode, duration, &job.global, ctx)?;
            let mut all = chapters;
            all.children_mut().append(generated.children_mut());
            Some(all)
        }
        None => None,
    };
    let path = output.finish(&plan, late_chapters)?;
    if !monitor.should_stop() {
        monitor.progress(1, 1);
    }
    Ok(vec![path])
}
