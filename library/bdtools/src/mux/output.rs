//! One output file.

use std::fs::File;
use std::path::{Path, PathBuf};

use super::options::AttachmentScope;
use crate::ebml::{Element, encoded_len};
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::writer::{Frame, OutTrack, SegmentWriter, WriterOptions};
use crate::tags::statistics::{TrackStatistics, placeholder_tag};

/// Free bytes in the reserve for the tags, for the size fields and small changes.
const RESERVE_MARGIN: u64 = 16;

/// What all output files of a run have in common.
#[derive(Debug)]
pub(super) struct OutputPlan {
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
    /// Wait until the file is on the disk before going on.
    pub flush_on_close: bool,
}

#[derive(Debug)]
pub(super) struct StatisticsPlan {
    pub writing_app: String,
    pub date: Option<jiff::Timestamp>,
}

/// An output file that is being written.
pub(super) struct OutputFile {
    path: PathBuf,
    writer: SegmentWriter<File>,
    /// The Info it was created with.
    info: Element,
    statistics: Vec<TrackStatistics>,
}

impl OutputFile {
    /// Creates the file with the index `file` and writes everything in front of the frames.
    pub fn create(
        path: &Path,
        plan: &OutputPlan,
        file: usize,
        info: Element,
        chapters: Option<Element>,
    ) -> Result<Self, Error> {
        let attachments = plan
            .attachments
            .iter()
            .filter(|(_, scope)| file == 0 || *scope == AttachmentScope::All)
            .map(|(attachment, _)| attachment.clone())
            .collect();
        let opts = WriterOptions {
            tags_reserve: plan.tags_reserve(),
            ..plan.writer.clone()
        };
        let out = File::create(path).map_err(|err| named(&err, "create", path))?;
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
            path: path.to_owned(),
            writer,
            info,
            statistics: vec![TrackStatistics::default(); plan.tracks.len()],
        })
    }

    pub fn write(&mut self, frame: Frame) -> Result<(), Error> {
        let bytes = frame.data.len() as u64;
        self.statistics[frame.track].add(frame.timestamp, frame.duration, bytes);
        self.writer.write_frame(frame)
    }

    /// The end of the frame that ends last, in nanoseconds.
    pub fn duration(&self) -> u64 {
        let durations = self.statistics.iter().map(|track| track.duration);
        durations.max().unwrap_or(0)
    }

    /// Completes the file and returns its path. `chapters` replaces the ones from the start.
    pub fn finish(
        mut self,
        plan: &OutputPlan,
        chapters: Option<Element>,
    ) -> Result<PathBuf, Error> {
        let ticks = self.duration() as f64 / plan.writer.timestamp_scale as f64;
        self.info.set(Element::float(ids::DURATION, ticks));
        let tags = plan.tags(&self.statistics);
        let out = self.writer.finish(self.info, chapters, Some(tags))?;
        if plan.flush_on_close {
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

/// Adds the name of the file to an error of the operating system.
fn named(err: &std::io::Error, action: &str, path: &Path) -> Error {
    std::io::Error::new(
        err.kind(),
        format!("cannot {action} {}: {err}", path.display()),
    )
    .into()
}
