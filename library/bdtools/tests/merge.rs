//! `bdtools::mux::merge` as a library: how a run ends, and what happens to UIDs and tags.

mod common;

use std::cell::Cell;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use bdtools::attachment::AttachmentSpec;
use bdtools::chapters::generate::GenerateMode;
use bdtools::context::{AppInfo, Context};
use bdtools::ebml::Element;
use bdtools::error::Error;
use bdtools::lang::Tables;
use bdtools::matroska::cluster::ClusterReader;
use bdtools::matroska::index::{ParseMode, SegmentIndex, index_segment};
use bdtools::matroska::load::load_merged;
use bdtools::matroska::schema::{ElementId, ids};
use bdtools::matroska::{chapters, info, tags, track};
use bdtools::mux::options::{
    AppendMapping, InputSpec, LinkOptions, MergeJob, SplitSpec, TrackOptions, TrackSel, parse,
};
use bdtools::mux::{MergeOutcome, merge};
use bdtools::report::Reporter;
use bdtools::rng::UidSource;

/// Keeps the messages and may cancel after some calls of `progress`.
struct Recorder<'a> {
    cancel: &'a AtomicBool,
    cancel_after: Option<u32>,
    calls: Cell<u32>,
    warnings: Vec<String>,
}

impl Reporter for Recorder<'_> {
    fn info(&mut self, _: &str) {}

    fn warn(&mut self, msg: &str) {
        self.warnings.push(msg.to_owned());
    }

    fn progress(&mut self, done: u64, total: u64) {
        assert!(done <= total);
        self.calls.set(self.calls.get() + 1);
        if self.cancel_after == Some(self.calls.get()) {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }
}

struct Run {
    result: Result<MergeOutcome, Error>,
    warnings: Vec<String>,
}

fn run(job: &MergeJob, cancel_after: Option<u32>) -> Run {
    let langs = Tables::builtin();
    let cancel = AtomicBool::new(false);
    let mut ctx = Context {
        langs: &langs,
        uids: UidSource::Seeded(1),
        cancel: &cancel,
        now: None,
        app: AppInfo::default(),
    };
    let mut recorder = Recorder {
        cancel: &cancel,
        cancel_after,
        calls: Cell::new(0),
        warnings: Vec::new(),
    };
    let result = merge(job, &mut ctx, &mut recorder);
    Run {
        result,
        warnings: recorder.warnings,
    }
}

fn job(output: &str, inputs: &[&Path]) -> MergeJob {
    let inputs = inputs.iter().map(|path| InputSpec {
        paths: vec![path.to_path_buf()],
        ..InputSpec::default()
    });
    MergeJob {
        output: Path::new(env!("CARGO_TARGET_TMPDIR")).join(output),
        inputs: inputs.collect(),
        ..MergeJob::default()
    }
}

/// Runs a job that must succeed without warnings.
fn write(job: &MergeJob) -> Matroska {
    let run = run(job, None);
    assert_eq!(run.warnings, [""; 0]);
    let expected = MergeOutcome {
        files: vec![job.output.clone()],
        warnings: 0,
    };
    assert_eq!(run.result.expect("mux"), expected);
    Matroska::open(&job.output)
}

struct Matroska {
    file: File,
    index: SegmentIndex,
}

impl Matroska {
    fn open(path: &Path) -> Self {
        let mut file = File::open(path).expect("open the output");
        let index = index_segment(&mut file, ParseMode::Full).expect("index the output");
        Self { file, index }
    }

    fn get(&mut self, id: ElementId) -> Element {
        load_merged(&mut self.file, &self.index, id)
            .expect("load")
            .unwrap_or_else(|| Element::master(id, vec![]))
    }

    fn blocks(&mut self) -> usize {
        let mut reader = ClusterReader::new(&self.file, &self.index, 1_000_000).expect("clusters");
        let mut blocks = 0;
        while reader.next().expect("a block").is_some() {
            blocks += 1;
        }
        blocks
    }

    /// What a completed file has: a known size, a duration and cues.
    fn assert_complete(&mut self) {
        assert!(self.index.segment_size.is_some());
        assert!(info::duration(&self.get(ids::INFO)).expect("a duration") > 0);
        assert!(!self.get(ids::CUES).children().is_empty());
        assert!(!self.get(ids::TAGS).children().is_empty());
    }
}

fn track_option(flag: &str, text: &str) -> (TrackSel, TrackOptions) {
    parse::track_option(flag, text, &Tables::builtin(), Default::default()).expect("an option")
}

#[test]
fn a_cancelled_run_completes_its_file() {
    let job = job("cancelled.mkv", &[&common::ref_mkv()]);
    let run = run(&job, Some(100));
    assert!(matches!(run.result, Err(Error::Cancelled)));
    let mut out = Matroska::open(&job.output);
    out.assert_complete();
    assert_eq!(out.blocks(), 100);
}

#[test]
fn the_first_warning_can_end_a_run() {
    // The warning comes while frames are read: the audio starts too early.
    let mut job = job("aborted.mkv", &[&common::ref_mkv()]);
    job.inputs[0].tracks.push(track_option("sync", "1:-1000"));
    let blocks = |job: &MergeJob| {
        let run = run(job, None);
        assert_eq!(run.warnings.len(), 1, "{:?}", run.warnings);
        assert!(run.warnings[0].contains("track 1"), "{:?}", run.warnings);
        let outcome = run.result.expect("a run with a warning");
        assert_eq!(outcome.warnings, 1);
        let mut out = Matroska::open(&outcome.files[0]);
        (out.blocks(), outcome.files.len())
    };
    let (all, _) = blocks(&job);
    job.global.abort_on_warnings = true;
    let (aborted, files) = blocks(&job);
    assert_eq!(files, 1);
    assert!(aborted < all / 2, "{aborted} of {all}");

    // A warning before there is an output.
    let mut job = self::job("never.mkv", &[&common::ref_mkv()]);
    let _ = std::fs::remove_file(&job.output);
    job.global.abort_on_warnings = true;
    job.inputs[0]
        .tracks
        .push(track_option("track-name", "7:none"));
    let run = run(&job, None);
    let outcome = run.result.expect("a run with a warning");
    assert_eq!((outcome.files.len(), outcome.warnings), (0, 1));
    assert!(!job.output.exists());
}

#[test]
fn a_cut_off_input_is_used_as_far_as_it_goes() {
    let data = std::fs::read(common::ref_mkv()).expect("read the sample");
    let cut = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cut-off.mkv");
    // Without its end the file has no cues, so it is cut in the middle of the frames.
    std::fs::write(&cut, &data[..data.len() / 2]).expect("write the part");
    let job = job("from-cut-off.mkv", &[&cut]);
    let run = run(&job, None);
    assert_eq!(run.warnings.len(), 1, "{:?}", run.warnings);
    assert_eq!(run.result.expect("mux").warnings, 1);
    let mut out = Matroska::open(&job.output);
    out.assert_complete();
    let all = Matroska::open(&common::ref_mkv()).blocks();
    let blocks = out.blocks();
    assert!(
        blocks > all / 4 && blocks < all * 3 / 4,
        "{blocks} of {all}"
    );
}

#[test]
fn uids_that_occur_twice_are_replaced_with_their_references() {
    // The same file twice: every UID collides.
    let rich = common::rich_mkv();
    let mut job = job("twice.mkv", &[&rich, &rich]);
    job.attachments.push(AttachmentSpec {
        path: common::subs_srt(),
        ..AttachmentSpec::default()
    });
    let mut out = write(&job);
    let distinct = |uids: Vec<u64>, count: usize| {
        let mut sorted = uids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!((uids.len(), sorted.len()), (count, count), "{uids:?}");
        uids
    };
    let tracks = out.get(ids::TRACKS);
    let track_uids = distinct(track::entries(&tracks).filter_map(track::uid).collect(), 4);
    let numbers: Vec<_> = track::entries(&tracks).filter_map(track::number).collect();
    assert_eq!(numbers, [1, 2, 3, 4]);
    let all_chapters = out.get(ids::CHAPTERS);
    let editions = chapters::editions(&all_chapters);
    distinct(editions.filter_map(chapters::edition_uid).collect(), 2);
    let files = out.get(ids::ATTACHMENTS);
    let files = files.find_all(ids::ATTACHED_FILE);
    distinct(
        files
            .filter_map(|file| file.uint_of(ids::FILE_UID))
            .collect(),
        3,
    );
    // One statistics tag per track, made for this file.
    let all_tags = out.get(ids::TAGS);
    let targets: Vec<u64> = tags::entries(&all_tags)
        .flat_map(tags::track_uids)
        .collect();
    let mut statistics = distinct(targets, 4);
    let mut expected = track_uids;
    statistics.sort_unstable();
    expected.sort_unstable();
    assert_eq!(statistics, expected);
}

#[test]
fn tags_that_share_a_tag_with_statistics_are_kept() {
    let xml = common::text_file(
        "mixed_tags.xml",
        "<?xml version=\"1.0\"?>\n<Tags><Tag>\
         <Simple><Name>BPS</Name><String>1</String></Simple>\
         <Simple><Name>MOOD</Name><String>calm</String></Simple>\
         <Simple><Name>_STATISTICS_TAGS</Name><String>BPS</String></Simple>\
         </Tag></Tags>\n",
    );
    let mut first = job("mixed-1.mkv", &[&common::ref_mkv()]);
    first.global.disable_track_statistics_tags = true;
    first.inputs[0].tracks.push((
        TrackSel::Id(0),
        TrackOptions {
            tags: Some(xml),
            ..TrackOptions::default()
        },
    ));
    write(&first);
    let values = |job: &MergeJob| {
        let all = write(job).get(ids::TAGS);
        let find = |name: &str| -> Vec<String> {
            let found = tags::entries(&all).filter_map(|tag| tags::string_of(tag, name));
            found.map(str::to_owned).collect()
        };
        (find("MOOD"), find("BPS"))
    };
    let mut second = job("mixed-2.mkv", &[&first.output]);
    let (mood, bps) = values(&second);
    assert_eq!(mood, ["calm"]);
    assert!(bps.len() == 2 && !bps.contains(&"1".to_owned()), "{bps:?}");
    second.global.disable_track_statistics_tags = true;
    let (mood, bps) = values(&second);
    assert_eq!(mood, ["calm"]);
    assert!(bps.contains(&"1".to_owned()), "{bps:?}");
}

#[test]
fn generated_chapters_follow_the_ones_from_the_input() {
    let mut job = job("generated.mkv", &[&common::rich_mkv()]);
    job.global.generate_chapters = Some(GenerateMode::Interval(1_500_000_000));
    job.global.generate_chapters_name_template = Some("<NUM>: <START:%S>".to_owned());
    let all = write(&job).get(ids::CHAPTERS);
    let editions: Vec<&Element> = chapters::editions(&all).collect();
    assert_eq!(editions.len(), 2);
    let names: Vec<&str> = chapters::atoms(editions[1])
        .flat_map(chapters::displays)
        .filter_map(chapters::display_name)
        .collect();
    assert_eq!(names, ["1: 00", "2: 01", "3: 03"]);
}

#[test]
fn the_headers_are_in_front_of_the_frames() {
    let out = write(&job("order.mkv", &[&common::rich_mkv()]));
    let first_cluster = out.index.first_cluster.expect("frames");
    for id in [ids::TRACKS, ids::CHAPTERS, ids::ATTACHMENTS, ids::TAGS] {
        let entry = out.index.entries.iter().find(|entry| entry.id == id);
        assert!(entry.expect("an entry").pos < first_cluster, "{id}");
    }
}

#[test]
fn jobs_that_cannot_work_are_refused_before_there_is_an_output() {
    let refuse = |change: fn(&mut MergeJob)| -> Error {
        let mut job = job("refused.mkv", &[&common::ref_mkv()]);
        let _ = std::fs::remove_file(&job.output);
        change(&mut job);
        let output: PathBuf = job.output.clone();
        let error = run(&job, None).result.expect_err("a refusal");
        assert!(!output.ends_with("refused.mkv") || !output.exists());
        error
    };
    let unsupported: [fn(&mut MergeJob); 4] = [
        |job| job.split = Some(SplitSpec::Size(1)),
        |job| {
            job.link = LinkOptions {
                link: true,
                ..LinkOptions::default()
            }
        },
        |job| {
            let mut second = job.inputs[0].clone();
            second.append = true;
            job.inputs.push(second);
        },
        |job| {
            job.append_to.push(AppendMapping {
                src_input: 1,
                src_tid: 0,
                dst_input: 0,
                dst_tid: 0,
            });
        },
    ];
    for change in unsupported {
        assert!(matches!(refuse(change), Error::Unsupported(_)));
    }
    let invalid: [fn(&mut MergeJob); 3] = [
        |job| job.inputs.clear(),
        |job| job.output.clone_from(&job.inputs[0].paths[0]),
        // AVC is not part of WebM.
        |job| job.global.webm = true,
    ];
    for change in invalid {
        assert!(matches!(refuse(change), Error::Invalid(_)));
    }
}
