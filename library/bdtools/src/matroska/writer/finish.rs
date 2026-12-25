//! Completes a file: everything behind the Clusters, and the places in front of them that could
//! not be filled earlier.

use std::io::{Seek, SeekFrom, Write};

use super::cues::cues_element;
use super::layout::{self, SEEK_HEAD_REGION, Slot};
use super::{SegmentWriter, check_timestamp_scale};
use crate::ebml::{Element, encode, write_size};
use crate::error::Error;
use crate::matroska::schema::ids;

/// Bytes to write over an earlier part of the file.
struct Patch {
    pos: u64,
    bytes: Vec<u8>,
}

impl<W: Write + Seek> SegmentWriter<W> {
    /// Writes everything that is still missing and returns the output.
    ///
    /// `info` replaces the Info given to [`SegmentWriter::create`] in place. It may differ in any
    /// way, except in its TimestampScale, as long as its encoding is not longer than the first
    /// one; a longer one is [`Error::Invalid`]. Integers take as many bytes as their value needs,
    /// the Duration and UUIDs always the same.
    ///
    /// `chapters` and `tags` go into their reserve, or replace the element given to `create`. One
    /// that does not fit there, or that has no place yet, is written behind the last Cluster.
    /// `None`, or an element without children, leaves the file as `create` made it.
    pub fn finish(
        mut self,
        mut info: Element,
        chapters: Option<Element>,
        tags: Option<Element>,
    ) -> Result<W, Error> {
        check_timestamp_scale(&info, &self.opts)?;
        if self.opts.webm {
            layout::retain_webm(&mut info);
        }
        let info = Patch {
            pos: self.info_pos,
            bytes: layout::encode_in_place_of(&info, self.info_payload_len).ok_or_else(|| {
                Error::Invalid("the final segment info is longer than the first one".into())
            })?,
        };

        self.close_cluster()?;
        let mut patches = vec![info];
        let chapters = self.place(self.chapters, chapters, &mut patches)?;
        let tags = self.place(self.tags, tags, &mut patches)?;
        let cues = if self.cues.is_empty() {
            None
        } else {
            let cues = cues_element(std::mem::take(&mut self.cues));
            Some(self.append(&cues)?)
        };
        let cluster_seek_head = if self.opts.clusters_in_seek_head && !self.clusters.is_empty() {
            let clusters = self
                .clusters
                .iter()
                .map(|&position| (ids::CLUSTER, position));
            Some(self.append(&layout::seek_head(clusters))?)
        } else {
            None
        };

        let targets = [
            (ids::INFO, Some(self.info_pos)),
            (ids::TRACKS, self.tracks_pos),
            (ids::CHAPTERS, chapters),
            (ids::ATTACHMENTS, self.attachments_pos),
            (ids::TAGS, tags),
            (ids::CUES, cues),
            (ids::SEEK_HEAD, cluster_seek_head),
        ];
        let seek_head = layout::seek_head(
            targets
                .into_iter()
                .filter_map(|(id, pos)| Some((id, pos? - self.data_start))),
        );
        patches.push(Patch {
            pos: self.data_start,
            bytes: layout::fill(&seek_head, SEEK_HEAD_REGION)
                .expect("seven entries of at most 21 bytes fit into the region"),
        });
        patches.push(self.segment_size());

        for patch in patches {
            self.out.seek(SeekFrom::Start(patch.pos))?;
            self.out.write_all(&patch.bytes)?;
        }
        self.out.seek(SeekFrom::Start(self.pos))?;
        self.out.flush()?;
        Ok(self.out)
    }

    /// Finds the place for an element that is known only now, and returns where the element is in
    /// the file, if it is there at all.
    fn place(
        &mut self,
        slot: Option<Slot>,
        element: Option<Element>,
        patches: &mut Vec<Patch>,
    ) -> Result<Option<u64>, Error> {
        let old = slot.filter(|slot| slot.used).map(|slot| slot.pos);
        let Some(element) = layout::level1(element, self.opts.webm) else {
            return Ok(old);
        };
        if let Some(slot) = slot {
            if let Some(bytes) = layout::fill(&element, slot.len) {
                patches.push(Patch {
                    pos: slot.pos,
                    bytes,
                });
                return Ok(Some(slot.pos));
            }
            if slot.used {
                let mut bytes = Vec::new();
                layout::write_void(&mut bytes, slot.len);
                patches.push(Patch {
                    pos: slot.pos,
                    bytes,
                });
            }
        }
        self.append(&element).map(Some)
    }

    /// Writes an element at the end of the file and returns its place.
    fn append(&mut self, element: &Element) -> Result<u64, Error> {
        let pos = self.pos;
        let mut bytes = Vec::new();
        encode(element, &mut bytes);
        self.out.write_all(&bytes)?;
        self.pos += bytes.len() as u64;
        Ok(pos)
    }

    /// The size of the Segment, for the field that said "unknown" so far.
    fn segment_size(&self) -> Patch {
        let width = layout::SEGMENT_SIZE_WIDTH;
        let mut bytes = Vec::new();
        write_size(&mut bytes, self.pos - self.data_start, Some(width));
        Patch {
            pos: self.data_start - u64::from(width),
            bytes,
        }
    }
}
