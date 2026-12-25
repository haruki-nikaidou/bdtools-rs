//! Prints what a Matroska file contains: the element tree, or a summary of its frames.

mod format;
mod summary;

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use crate::ebml::{Element, Span};
use crate::error::Error;
use crate::matroska::cluster::{
    BlockRecord, ClusterBounds, ClusterHead, ClusterReader, block_group_record, simple_block_record,
};
use crate::matroska::index::{Level1, ParseMode, Scanner, index_segment};
use crate::matroska::info::timestamp_scale;
use crate::matroska::load::load_merged;
use crate::matroska::schema::ids;
use crate::matroska::track::{self, TrackKind};
use format::{Scope, TrackScope, element_name, frame_text, tree_line, value_text};
use summary::{TrackTotals, frame_lines, track_line};

/// What [`info`] prints.
#[derive(Debug, Clone, Default)]
pub struct InfoOptions {
    /// Print the whole file, with the children of SeekHead and Cues.
    pub all: bool,
    /// Print the Adler-32 checksums of binary values and frames.
    pub checksums: bool,
    /// Go on after the first Cluster.
    pub continue_walk: bool,
    pub positions: Positions,
    /// Print the tracks and frames instead of the element tree.
    pub summary: bool,
    /// Print the number of blocks, the size and the bit rate of every track at the end.
    pub track_info: bool,
    /// Print the bytes of the frames; [`Hexdump::Full`] also applies to other binary values.
    pub hexdump: Hexdump,
    /// Print the sizes of the elements.
    pub sizes: bool,
}

/// Whether and how the offsets of the elements are printed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Positions {
    #[default]
    None,
    Decimal,
    Hex,
}

/// How much of the frames is printed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Hexdump {
    #[default]
    None,
    /// The first 16 bytes.
    Start,
    Full,
}

/// Prints the Matroska file at `path` to `out`.
pub fn info(path: &Path, opts: &InfoOptions, out: &mut dyn Write) -> Result<(), Error> {
    let file = File::open(path)
        .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", path.display())))?;
    print_file(file, opts, out)
}

fn print_file<R: Read + Seek>(
    mut r: R,
    opts: &InfoOptions,
    out: &mut dyn Write,
) -> Result<(), Error> {
    // Tracks and Info may be stored behind the Clusters that need them.
    let index = index_segment(&mut r, ParseMode::Fast)?;
    let info = load_merged(&mut r, &index, ids::INFO)?;
    let tracks = load_merged(&mut r, &index, ids::TRACKS)?;
    let info = info.unwrap_or_else(|| Element::master(ids::INFO, Vec::new()));
    let timestamp_scale = timestamp_scale(&info);
    let mut totals: Vec<TrackTotals> = tracks
        .iter()
        .flat_map(track::entries)
        .map(TrackTotals::new)
        .collect();
    if opts.summary {
        for (id, entry) in tracks.iter().flat_map(track::entries).enumerate() {
            writeln!(out, "{}", track_line(id, entry))?;
        }
        let mut reader = ClusterReader::new(r, &index, timestamp_scale)?;
        while let Some(block) = reader.next()? {
            let track = totals_of(&mut totals, block.track);
            for line in frame_lines(&block, track.default_duration) {
                writeln!(out, "{line}")?;
            }
            track.add(&block);
        }
    } else {
        let mut printer = TreePrinter {
            opts,
            out: &mut *out,
            timestamp_scale,
            next_track_id: 0,
            totals: &mut totals,
        };
        printer.print(&mut Scanner::new(r)?)?;
    }
    if opts.track_info {
        for track in &totals {
            writeln!(out, "{}", track.line())?;
        }
    }
    Ok(())
}

/// The totals of the track with the given number. Blocks may name a track that has no
/// TrackEntry; it is added at the end.
fn totals_of(totals: &mut Vec<TrackTotals>, number: u64) -> &mut TrackTotals {
    let index = totals
        .iter()
        .position(|track| track.number == number)
        .unwrap_or_else(|| {
            totals.push(TrackTotals::unlisted(number));
            totals.len() - 1
        });
    &mut totals[index]
}

/// Walks over a file and prints one line per element.
struct TreePrinter<'a> {
    opts: &'a InfoOptions,
    out: &'a mut dyn Write,
    timestamp_scale: u64,
    /// The track ID of the next TrackEntry.
    next_track_id: usize,
    totals: &'a mut Vec<TrackTotals>,
}

impl TreePrinter<'_> {
    /// Prints everything up to the end of the first Segment.
    fn print<R: Read + Seek>(&mut self, scanner: &mut Scanner<R>) -> Result<(), Error> {
        let end = scanner.len();
        while let Some(element) = scanner.header(end)? {
            if element.id == ids::SEGMENT {
                return self.segment(scanner, &element);
            }
            let element = scanner.load(&element, end)?;
            self.element(&element, 0, self.scope())?;
        }
        Ok(())
    }

    fn segment<R: Read + Seek>(
        &mut self,
        scanner: &mut Scanner<R>,
        segment: &Level1,
    ) -> Result<(), Error> {
        let size = match segment.size {
            Some(size) => format!("size {size}"),
            None => "size unknown".to_owned(),
        };
        self.line(0, "Segment", Some(&size), &segment.span())?;
        let end = segment.size.map_or(scanner.len(), |size| {
            (segment.data_pos() + size).min(scanner.len())
        });
        let go_on = self.opts.continue_walk || self.opts.all || self.opts.track_info;
        while let Some(child) = scanner.child(&[ids::SEGMENT], end)? {
            match child.id {
                ids::CLUSTER => {
                    self.line(1, "Cluster", None, &child.span())?;
                    if !go_on {
                        return Ok(());
                    }
                    self.cluster(scanner, &child, end)?;
                }
                ids::SEEK_HEAD | ids::CUES if !self.opts.all => {
                    let name = format!("{} (children skipped)", child.id);
                    self.line(1, &name, None, &child.span())?;
                    scanner.skip(&child, end)?;
                }
                _ => {
                    let element = scanner.load(&child, end)?;
                    self.element(&element, 1, self.scope())?;
                }
            }
        }
        Ok(())
    }

    fn cluster<R: Read + Seek>(
        &mut self,
        scanner: &mut Scanner<R>,
        cluster: &Level1,
        segment_end: u64,
    ) -> Result<(), Error> {
        let bounds = ClusterBounds::new(cluster, segment_end);
        let mut head = ClusterHead {
            pos: cluster.pos,
            timestamp: None,
            timestamp_scale: self.timestamp_scale,
        };
        while let Some(child) = bounds.child(scanner)? {
            let element = scanner.load(&child, bounds.end())?;
            let block = match element.id {
                ids::TIMESTAMP => {
                    head.timestamp = element.as_uint();
                    None
                }
                ids::SIMPLE_BLOCK => {
                    let data = element.as_binary().unwrap_or_default();
                    Some(simple_block_record(data, &child.span(), &head)?)
                }
                ids::BLOCK_GROUP => Some(block_group_record(&element, child.pos, &head)?),
                _ => None,
            };
            if let Some(block) = &block {
                totals_of(self.totals, block.track).add(block);
            }
            let scope = Scope {
                block: block.as_ref(),
                ..self.scope()
            };
            self.element(&element, 2, scope)?;
        }
        Ok(())
    }

    fn scope(&self) -> Scope<'static> {
        Scope {
            timestamp_scale: self.timestamp_scale,
            track: None,
            block: None,
        }
    }

    /// Prints an element that was read from the file, and everything below it.
    fn element(&mut self, element: &Element, level: usize, scope: Scope<'_>) -> Result<(), Error> {
        let mut scope = scope;
        if element.id == ids::TRACK_ENTRY {
            scope.track = Some(TrackScope {
                id: self.next_track_id,
                is_video: track::kind(element) == Some(TrackKind::Video),
            });
            self.next_track_id += 1;
        }
        let span = element.span.expect("elements read from a file have a span");
        let value = value_text(element, &scope, self.opts);
        self.line(level, &element_name(element.id), value.as_deref(), &span)?;
        if matches!(element.id, ids::SIMPLE_BLOCK | ids::BLOCK)
            && let Some(block) = scope.block
        {
            self.frames(block, level + 1)?;
        }
        for child in element.children() {
            self.element(child, level + 1, scope)?;
        }
        Ok(())
    }

    fn frames(&mut self, block: &BlockRecord, level: usize) -> Result<(), Error> {
        for frame in &block.frames {
            let text = frame_text(frame, self.opts);
            writeln!(
                self.out,
                "{}",
                tree_line(level, "Frame", Some(&text), None, self.opts)
            )?;
        }
        Ok(())
    }

    fn line(
        &mut self,
        level: usize,
        name: &str,
        value: Option<&str>,
        span: &Span,
    ) -> Result<(), Error> {
        writeln!(
            self.out,
            "{}",
            tree_line(level, name, value, Some(span), self.opts)
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
