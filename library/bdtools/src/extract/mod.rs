//! Extracts parts of Matroska files into other files.
//!
//! Every mode has one function. Output files are created only when there is something to write.

mod attachments;
mod av_out;
mod chapters;
mod cues;
mod cuesheet;
mod raw;
mod tags;
mod textst;
mod timestamps;
mod tracks;
mod vobsub;

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::ebml::{Element, ElementId};
use crate::error::Error;
use crate::matroska::cluster::{BlockRecord, ClusterReader};
use crate::matroska::index::{SegmentIndex, index_segment};
use crate::matroska::info::timestamp_scale;
use crate::matroska::load::load_merged;
use crate::matroska::schema::ids;
use crate::matroska::track;
use crate::report::Reporter;

pub use crate::matroska::index::ParseMode;
pub use attachments::{AttachmentOutput, attachments};
pub use chapters::{ChapterFormat, chapters};
pub use cues::cues;
pub use cuesheet::cuesheet;
pub use tags::tags;
pub use timestamps::timestamps_v2;
pub use tracks::{TrackJob, TrackMode, tracks};

/// Where the data of one track goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackOutput {
    /// The place of the TrackEntry in the Tracks element, from 0.
    pub tid: u64,
    pub path: PathBuf,
}

/// Where the text of the modes with a single output goes.
pub enum Destination<'a> {
    /// The file is created, or replaced.
    File(&'a Path),
    Writer(&'a mut dyn Write),
}

impl Destination<'_> {
    fn check(&self, source: &Source) -> Result<(), Error> {
        match self {
            Self::File(path) => source.check_outputs(&[path]),
            Self::Writer(_) => Ok(()),
        }
    }

    fn write(self, text: &str) -> Result<(), Error> {
        match self {
            Self::File(path) => write_file(path, text.as_bytes()),
            Self::Writer(out) => {
                out.write_all(text.as_bytes())?;
                Ok(out.flush()?)
            }
        }
    }
}

/// The opened Matroska file.
struct Source {
    path: PathBuf,
    file: File,
    index: SegmentIndex,
}

impl Source {
    fn open(path: &Path, mode: ParseMode) -> Result<Self, Error> {
        let mut file = File::open(path).map_err(|err| with_path(&err, "read", path))?;
        let index = index_segment(&mut file, mode)?;
        Ok(Self {
            path: path.to_owned(),
            file,
            index,
        })
    }

    /// The children of all elements `id` on the first level.
    fn load(&mut self, id: ElementId) -> Result<Option<Element>, Error> {
        load_merged(&mut self.file, &self.index, id)
    }

    /// The TrackEntry elements in the order of the track IDs.
    fn track_entries(&mut self) -> Result<Vec<Element>, Error> {
        let tracks = self.load(ids::TRACKS)?;
        Ok(tracks.iter().flat_map(track::entries).cloned().collect())
    }

    fn timestamp_scale(&mut self) -> Result<u64, Error> {
        let info = self.load(ids::INFO)?;
        let info = info.unwrap_or_else(|| Element::master(ids::INFO, Vec::new()));
        Ok(timestamp_scale(&info))
    }

    /// Calls `use_block` for every block of the file.
    fn for_each_block(
        &mut self,
        reporter: &mut dyn Reporter,
        mut use_block: impl FnMut(BlockRecord) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let scale = self.timestamp_scale()?;
        let mut reader = ClusterReader::new(&self.file, &self.index, scale)?;
        while let Some(block) = reader.next()? {
            reporter.progress(reader.position(), self.index.file_len);
            use_block(block)?;
        }
        reporter.progress(self.index.file_len, self.index.file_len);
        Ok(())
    }

    /// Refuses outputs that would overwrite the source or each other.
    fn check_outputs(&self, outputs: &[impl AsRef<Path>]) -> Result<(), Error> {
        let source = resolve(&self.path);
        let mut seen = HashSet::new();
        for output in outputs {
            let output = output.as_ref();
            let resolved = resolve(output);
            if resolved == source {
                return Err(Error::Invalid(format!(
                    "the output '{}' is the source file",
                    output.display()
                )));
            }
            if !seen.insert(resolved) {
                return Err(Error::Invalid(format!(
                    "the output '{}' is used more than once",
                    output.display()
                )));
            }
        }
        Ok(())
    }
}

/// The path without links, also for a file that does not exist yet.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(resolved) = path.canonicalize() {
        return resolved;
    }
    let parent = match path.parent() {
        Some(parent) if parent != Path::new("") => parent,
        _ => Path::new("."),
    };
    match (parent.canonicalize(), path.file_name()) {
        (Ok(parent), Some(name)) => parent.join(name),
        _ => path.to_owned(),
    }
}

/// Finds the TrackEntry of every output; the track IDs must be different.
fn entries_of<'a>(
    entries: &'a [Element],
    outputs: &[TrackOutput],
) -> Result<Vec<&'a Element>, Error> {
    let mut seen = HashSet::new();
    let mut found = Vec::with_capacity(outputs.len());
    for &TrackOutput { tid, .. } in outputs {
        if !seen.insert(tid) {
            return Err(Error::Invalid(format!("the track {tid} is given twice")));
        }
        let entry = usize::try_from(tid)
            .ok()
            .and_then(|index| entries.get(index))
            .ok_or_else(|| Error::Invalid(format!("there is no track with the ID {tid}")))?;
        found.push(entry);
    }
    Ok(found)
}

/// The number that blocks and cues use for a track.
fn track_number(tid: u64, entry: &Element) -> Result<u64, Error> {
    track::number(entry).ok_or_else(|| Error::Matroska(format!("track {tid} has no TrackNumber")))
}

fn create_file(path: &Path) -> Result<File, Error> {
    File::create(path).map_err(|err| with_path(&err, "write", path))
}

fn write_file(path: &Path, data: &[u8]) -> Result<(), Error> {
    create_file(path)?
        .write_all(data)
        .map_err(|err| with_path(&err, "write", path))
}

fn with_path(err: &io::Error, action: &str, path: &Path) -> Error {
    let msg = format!("cannot {action} '{}': {err}", path.display());
    io::Error::new(err.kind(), msg).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(tid: u64) -> TrackOutput {
        TrackOutput {
            tid,
            path: PathBuf::from(format!("{tid}.out")),
        }
    }

    #[test]
    fn track_ids_must_exist_and_differ() {
        let entry = |number| {
            let number = Element::uint(ids::TRACK_NUMBER, number);
            Element::master(ids::TRACK_ENTRY, vec![number])
        };
        let entries = [entry(7), entry(3)];
        let found = entries_of(&entries, &[output(1), output(0)]).unwrap();
        assert_eq!(found, [&entries[1], &entries[0]]);
        for tids in [&[0, 0][..], &[2], &[u64::MAX]] {
            let outputs: Vec<_> = tids.iter().map(|&tid| output(tid)).collect();
            assert!(entries_of(&entries, &outputs).is_err(), "{tids:?}");
        }
    }
}
