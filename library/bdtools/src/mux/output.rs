//! The output files: what they have in common, one of them, and the changes from one to the next.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};

use super::metadata::{InfoTemplate, InputStart, generated_chapters};
use super::naming;
use super::options::{AttachmentScope, GlobalOptions};
use super::split::{Part, Target};
use crate::chapters::ops::{clip, cut_out, shift_scale};
use crate::context::Context;
use crate::ebml::{Element, encoded_len};
use crate::error::Error;
use crate::matroska::chapters::{atoms, display_name, displays, editions, time_start};
use crate::matroska::schema::ids;
use crate::matroska::writer::{Frame, OutTrack, SegmentWriter, WriterOptions};
use crate::report::Reporter;
use crate::tags::statistics::{TrackStatistics, placeholder_tag};

/// Free bytes in a reserve, for the size fields and small changes.
const RESERVE_MARGIN: u64 = 16;

/// What all output files of a run have in common.
#[derive(Debug)]
pub(super) struct OutputPlan {
    /// The name of the output, or the pattern for the names when it is split.
    pub path: PathBuf,
    pub is_split: bool,
    /// Without reserves.
    pub writer: WriterOptions,
    pub tracks: Vec<OutTrack>,
    /// The TrackUIDs in the order of `tracks`.
    pub track_uids: Vec<u64>,
    /// Tag elements without statistics.
    pub tags: Vec<Element>,
    /// AttachedFile elements.
    pub attachments: Vec<(Element, AttachmentScope)>,
    /// `None` when no statistics are written.
    pub statistics: Option<StatisticsPlan>,
    /// The input files, which must not be overwritten.
    pub inputs: Vec<PathBuf>,
    pub global: GlobalOptions,
}

#[derive(Debug)]
pub(super) struct StatisticsPlan {
    pub writing_app: String,
    pub date: Option<jiff::Timestamp>,
}

/// An output file that is being written.
struct OutputFile {
    path: PathBuf,
    writer: SegmentWriter<File>,
    /// The Info it was created with.
    info: Element,
    /// The chapters are in front of the frames already.
    has_chapters: bool,
    statistics: Vec<TrackStatistics>,
}

impl OutputFile {
    /// Creates the file with the index `file` and writes everything in front of the frames.
    fn create(
        path: PathBuf,
        plan: &OutputPlan,
        file: usize,
        info: Element,
        chapters: Option<Element>,
        chapters_reserve: Option<u64>,
    ) -> Result<Self, Error> {
        if plan.inputs.iter().any(|input| is_same(input, &path)) {
            return Err(Error::Invalid(format!(
                "{} is both an input and an output",
                path.display()
            )));
        }
        let attachments = plan
            .attachments
            .iter()
            .filter(|(_, scope)| file == 0 || *scope == AttachmentScope::All)
            .map(|(attachment, _)| attachment.clone())
            .collect();
        let opts = WriterOptions {
            chapters_reserve,
            tags_reserve: plan.tags_reserve(),
            ..plan.writer.clone()
        };
        let has_chapters = chapters.is_some();
        let out = File::create(&path).map_err(|err| named(&err, "create", &path))?;
        let writer = SegmentWriter::create(
            out,
            opts,
            info.clone(),
            plan.tracks.clone(),
            chapters,
            Some(Element::master(ids::ATTACHMENTS, attachments)),
            None,
        )?;
        Ok(Self {
            path,
            writer,
            info,
            has_chapters,
            statistics: vec![TrackStatistics::default(); plan.tracks.len()],
        })
    }

    fn write(&mut self, frame: Frame) -> Result<(), Error> {
        let bytes = frame.data.len() as u64;
        self.statistics[frame.track].add(frame.timestamp, frame.duration, bytes);
        self.writer.write_frame(frame)
    }

    /// The end of the frame that ends last, in nanoseconds.
    fn duration(&self) -> u64 {
        let durations = self.statistics.iter().map(|track| track.duration);
        durations.max().unwrap_or(0)
    }

    /// Completes the file and returns its path. `chapters` replaces the ones from the start.
    fn finish(mut self, plan: &OutputPlan, chapters: Option<Element>) -> Result<PathBuf, Error> {
        let ticks = self.duration() as f64 / plan.writer.timestamp_scale as f64;
        self.info.set(Element::float(ids::DURATION, ticks));
        let tags = plan.tags(&self.statistics);
        let out = self.writer.finish(self.info, chapters, Some(tags))?;
        if plan.global.flush_on_close {
            out.sync_all()?;
        }
        Ok(self.path)
    }
}

impl OutputPlan {
    /// The bytes that the tags will need at most.
    fn tags_reserve(&self) -> Option<u64> {
        let mut tags = self.tags.clone();
        if let Some(statistics) = &self.statistics {
            tags.extend(
                self.track_uids
                    .iter()
                    .map(|&uid| placeholder_tag(uid, &statistics.writing_app, statistics.date)),
            );
        }
        (!tags.is_empty()).then(|| encoded_len(&Element::master(ids::TAGS, tags)) + RESERVE_MARGIN)
    }

    /// The Tags element of a file with the given statistics.
    fn tags(&self, tracks: &[TrackStatistics]) -> Element {
        let mut tags = self.tags.clone();
        if let Some(statistics) = &self.statistics {
            for (track, &uid) in tracks.iter().zip(&self.track_uids) {
                tags.push(track.to_tag(uid, &statistics.writing_app, statistics.date));
            }
        }
        Element::master(ids::TAGS, tags)
    }
}

/// The part of the inputs that a file has.
#[derive(Debug, Default)]
struct Extent {
    /// All times are those of the inputs, in nanoseconds.
    start: u64,
    /// Subtracted from the timestamps.
    shift: u64,
    /// What was left out in between.
    gaps: Vec<(u64, u64)>,
    /// Since when frames are left out.
    paused: Option<u64>,
}

impl Extent {
    /// Goes on with frames from `start`, without a gap in the file.
    fn resume(&mut self, start: u64) {
        if let Some(from) = self.paused.take()
            && start > from
        {
            self.shift += start - from;
            self.gaps.push((from, start));
        }
    }

    /// The chapters of the part, with the times they have in the file.
    fn chapters(&self, chapters: Element, end: Option<u64>, rebase: bool) -> Element {
        let base = if rebase { self.start } else { 0 };
        let mut chapters = clip(chapters, self.start, end, rebase);
        // From the back, so that the places of the others stay.
        for &(from, to) in self.gaps.iter().rev() {
            chapters = cut_out(chapters, from - base, to - base);
        }
        chapters
    }
}

/// Writes the frames to one output file after the other.
pub(super) struct Outputs {
    plan: OutputPlan,
    info: InfoTemplate,
    /// A Chapters element with the times of the inputs, maybe without children.
    chapters: Element,
    /// The chapters of inputs that were not reached yet, with the times of the input.
    later_chapters: BTreeMap<usize, Element>,
    /// The inputs that were reached in the chain that generated chapters are for.
    inputs: Vec<InputStart>,
    current: Option<(OutputFile, Extent)>,
    files: Vec<PathBuf>,
    /// Tracks with a frame that did not fit into the file it came to.
    dropped: HashSet<usize>,
}

impl Outputs {
    pub fn new(
        plan: OutputPlan,
        info: InfoTemplate,
        chapters: Element,
        later_chapters: BTreeMap<usize, Element>,
    ) -> Self {
        Self {
            plan,
            info,
            chapters,
            later_chapters,
            inputs: Vec::new(),
            current: None,
            files: Vec::new(),
            dropped: HashSet::new(),
        }
    }

    /// Moves the chapters of an appended input to where it begins and returns them.
    pub fn add_chapters(&mut self, input: usize, start: u64) -> Option<Element> {
        let chapters = self.later_chapters.remove(&input)?;
        let start = i64::try_from(start).unwrap_or(i64::MAX);
        let chapters = shift_scale(chapters, start, 1, 1);
        let all = self.chapters.children_mut();
        all.extend_from_slice(chapters.children());
        Some(chapters)
    }

    /// Notes where an input begins, for generated chapters.
    pub fn begin_input(&mut self, input: InputStart) {
        self.inputs.push(input);
    }

    /// Whether timestamps begin at 0 in every file. Linked files are one timeline.
    fn rebases(&self) -> bool {
        !self.info.links_files()
    }

    /// Creates the next file for frames from `start`, a time of the inputs.
    pub fn open(&mut self, start: u64, ctx: &mut Context) -> Result<(), Error> {
        let file = self.files.len();
        let path = if self.plan.is_split {
            self.unused_path(file, start)
        } else {
            self.plan.path.clone()
        };
        // What is only known at the end is written there, as there is one Chapters element.
        let will_be_generated = self.plan.global.generate_chapters.is_some();
        let (chapters, reserve) = if will_be_generated {
            (None, None)
        } else if self.plan.is_split {
            let all = std::iter::once(&self.chapters).chain(self.later_chapters.values());
            let len = all
                .filter(|chapters| !chapters.children().is_empty())
                .map(encoded_len)
                .reduce(|sum, len| sum + len);
            (None, len.map(|len| len + RESERVE_MARGIN))
        } else if self.later_chapters.is_empty() {
            (Some(self.chapters.clone()), None)
        } else {
            (None, None)
        };
        let info = self.info.info(file, ctx);
        let output = OutputFile::create(path, &self.plan, file, info, chapters, reserve)?;
        let extent = Extent {
            start,
            shift: if self.rebases() { start } else { 0 },
            ..Extent::default()
        };
        self.current = Some((output, extent));
        Ok(())
    }

    /// The name for a file of a split output. Chapters may have the same name, so a number is
    /// added when the name was used before.
    fn unused_path(&self, file: usize, start: u64) -> PathBuf {
        let rest = clip(self.chapters.clone(), start, None, false);
        let first = editions(&rest)
            .flat_map(atoms)
            .min_by_key(|atom| time_start(atom));
        let name = first.and_then(|atom| displays(atom).find_map(display_name));
        let path = naming::output_path(&self.plan.path, file + 1, name.unwrap_or_default());
        if self.files.contains(&path) {
            naming::numbered(&path, file + 1)
        } else {
            path
        }
    }

    /// Changes over to another part. `start` is the first timestamp in it.
    pub fn change(&mut self, part: Part, start: u64, ctx: &mut Context) -> Result<(), Error> {
        match (part.target, &mut self.current) {
            (Target::Nothing, current) => {
                if let Some((_, extent)) = current {
                    extent.paused = Some(part.start);
                }
                Ok(())
            }
            (Target::SameFile, Some((_, extent))) => {
                extent.resume(start);
                Ok(())
            }
            (Target::NewFile | Target::SameFile, _) => {
                self.close(Some(part.start), ctx)?;
                self.open(start, ctx)
            }
        }
    }

    /// The size of the current file.
    pub fn size(&self) -> u64 {
        self.current
            .as_ref()
            .map_or(0, |(file, _)| file.writer.expected_len())
    }

    /// Writes a frame with the timestamp of the inputs to the current file.
    pub fn write(&mut self, mut frame: Frame, reporter: &mut dyn Reporter) -> Result<(), Error> {
        let Some((file, extent)) = &mut self.current else {
            return Ok(());
        };
        if extent.paused.is_some() {
            return Ok(());
        }
        frame.timestamp = frame.timestamp.saturating_sub_unsigned(extent.shift);
        if frame.timestamp < 0 {
            if self.dropped.insert(frame.track) {
                reporter.warn(&format!(
                    "frames of track {} come too late for their output file and are left out",
                    frame.track + 1
                ));
            }
            return Ok(());
        }
        file.write(frame)
    }

    /// Completes the current file. `next_start` is where the next one begins.
    fn close(&mut self, next_start: Option<u64>, ctx: &mut Context) -> Result<(), Error> {
        let Some((mut file, extent)) = self.current.take() else {
            return Ok(());
        };
        self.info.complete(&mut file.info, next_start.is_none());
        let end = extent.paused.or(next_start);
        let chapters = self.late_chapters(&file, &extent, end, ctx)?;
        let path = file.finish(&self.plan, chapters)?;
        self.files.push(path);
        Ok(())
    }

    /// The chapters that a file gets when it is completed; `None` when it has them already.
    fn late_chapters(
        &self,
        file: &OutputFile,
        extent: &Extent,
        end: Option<u64>,
        ctx: &mut Context,
    ) -> Result<Option<Element>, Error> {
        if file.has_chapters {
            return Ok(None);
        }
        let global = &self.plan.global;
        let mut chapters = self.chapters.clone();
        if let Some(mode) = global.generate_chapters {
            let duration = end.unwrap_or(file.duration() + extent.shift);
            let mut generated = generated_chapters(mode, duration, &self.inputs, global, ctx)?;
            chapters.children_mut().append(generated.children_mut());
        }
        Ok(Some(if self.plan.is_split {
            extent.chapters(chapters, end, self.rebases())
        } else {
            chapters
        }))
    }

    /// Completes the last file and returns all of them.
    pub fn finish(mut self, ctx: &mut Context) -> Result<Vec<PathBuf>, Error> {
        self.close(None, ctx)?;
        Ok(self.files)
    }
}

/// Whether two paths lead to the same existing file.
pub(super) fn is_same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Adds the name of the file to an error of the operating system.
fn named(err: &std::io::Error, action: &str, path: &Path) -> Error {
    std::io::Error::new(
        err.kind(),
        format!("cannot {action} {}: {err}", path.display()),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extent_closes_its_gaps() {
        let mut extent = Extent {
            start: 10,
            shift: 10,
            ..Extent::default()
        };
        // Without a pause nothing changes.
        extent.resume(15);
        assert_eq!(extent.shift, 10);
        extent.paused = Some(20);
        extent.resume(30);
        extent.paused = Some(40);
        extent.resume(45);
        assert_eq!(extent.shift, 25);

        let list = [0, 12, 25, 33, 42, 47, 60].map(|start| {
            let start = Element::uint(ids::CHAPTER_TIME_START, start);
            Element::master(ids::CHAPTER_ATOM, vec![start])
        });
        let edition = Element::master(ids::EDITION_ENTRY, list.to_vec());
        let chapters = Element::master(ids::CHAPTERS, vec![edition]);
        let starts = |rebase| -> Vec<u64> {
            let chapters = extent.chapters(chapters.clone(), Some(50), rebase);
            let all = editions(&chapters).flat_map(atoms);
            all.filter_map(time_start).collect()
        };
        assert_eq!(starts(true), [0, 2, 10, 13, 20, 22]);
        assert_eq!(starts(false), [10, 12, 20, 23, 30, 32]);
    }
}
