//! Replaces elements directly below the Segment without rewriting the file.
//!
//! [`plan_replace`] decides everything on the map of the file and touches nothing; [`apply`] then
//! writes. Clusters, Cues and all other elements keep their place, so the positions in the Cues
//! stay valid. Old elements turn into Voids, and new ones are placed into Voids or appended.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use crate::ebml::{
    Element, Value, encode, encode_with_size_width, encoded_len, read_header, size_len, write_id,
    write_size,
};
use crate::error::Error;
use crate::matroska::index::{Level1, SeekHead, SegmentIndex};
use crate::matroska::schema::{self, ElementId, ids};

/// The elements that may move behind the Clusters to make room for a SeekHead, in this order.
const MOVABLE: [ElementId; 3] = [ids::ATTACHMENTS, ids::TRACKS, ids::INFO];

/// The changes to a file that replace one element, made by [`plan_replace`].
#[derive(Debug, Clone)]
pub struct RewritePlan {
    /// The map the plan was made for.
    before: Vec<Level1>,
    /// The map of the changed file.
    after: SegmentIndex,
    /// Sorted by position, without overlaps.
    operations: Vec<Operation>,
}

impl RewritePlan {
    /// Whether the file already is as it should be.
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty() && self.after.entries == self.before
    }

    /// The index of the changed file. Planning the next change on it, before anything is written,
    /// makes a series of plans that can be applied in the same order.
    pub fn after(&self) -> &SegmentIndex {
        &self.after
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Operation {
    Write {
        pos: u64,
        data: Vec<u8>,
    },
    /// Write a Void of `len` bytes, header included.
    Blank {
        pos: u64,
        len: u64,
    },
    /// Copy an element to a place behind the Clusters.
    Copy {
        pos: u64,
        from: u64,
        len: u64,
    },
}

impl Operation {
    fn pos(&self) -> u64 {
        match *self {
            Self::Write { pos, .. } | Self::Blank { pos, .. } | Self::Copy { pos, .. } => pos,
        }
    }
}

/// Plans how to replace all elements `id` directly below the Segment by `new`, or how to remove
/// them.
///
/// `index` should be made with [`ParseMode::Full`](super::index::ParseMode::Full). An index made
/// with [`ParseMode::Fast`](super::index::ParseMode::Fast) works too, but whatever it does not
/// know behind the first Cluster stays as it is, including elements `id` that no SeekHead points
/// to. An index with other gaps, or one that does not fit the file, is [`Error::Invalid`].
///
/// SeekHead, Cluster, Void and CRC-32 cannot be replaced.
pub fn plan_replace(
    index: &SegmentIndex,
    id: ElementId,
    new: Option<&Element>,
) -> Result<RewritePlan, Error> {
    let structural = [ids::SEEK_HEAD, ids::CLUSTER, ids::VOID, ids::CRC_32];
    if structural.contains(&id) || new.is_some_and(|new| new.id != id) {
        return Err(Error::Invalid(format!("{id} cannot be replaced")));
    }
    let mut layout = Layout::new(index)?;
    if new.is_none() && !index.entries.iter().any(|entry| entry.id == id) {
        return Ok(RewritePlan {
            before: index.entries.clone(),
            after: index.clone(),
            operations: Vec::new(),
        });
    }

    layout.blank_all(id)?;
    // A checksum over the whole Segment does not survive any change.
    layout.blank_all(ids::CRC_32)?;
    let mut links = layout.take_links(index, id);
    layout.merge_voids();
    layout.drop_trailing_voids();

    let placed = match new {
        Some(new) => Some(layout.insert(new)?),
        None => None,
    };
    // Without a list to go by, link everything; only a new element behind the Clusters needs it.
    let must_link = if links.is_empty() {
        links = placed.map_or_else(Vec::new, |_| layout.linkable());
        placed.is_some_and(|pos| layout.is_behind_first_cluster(pos))
    } else {
        links.extend(placed.map(|pos| (id, pos)));
        links
            .iter()
            .any(|&(_, pos)| layout.is_behind_first_cluster(pos))
    };
    layout.write_seek_head(links, must_link)?;
    layout.merge_voids();
    layout.drop_trailing_voids();
    layout.finish(index, new)
}

/// Performs a plan and updates `index` to match the changed file. `file` must be open for reading
/// and writing.
///
/// Nothing is written when the plan was made for another index or the file has another length
/// than `index` says. When a write fails the file is in an undefined state; `index` then still
/// describes the old one.
pub fn apply(file: &mut File, index: &mut SegmentIndex, plan: RewritePlan) -> Result<(), Error> {
    if plan.before != index.entries || file.metadata()?.len() != index.file_len {
        return Err(Error::Invalid(
            "the file is not the one the change was planned for".into(),
        ));
    }
    perform(file, &plan.operations)?;
    if plan.after.file_len != index.file_len {
        file.set_len(plan.after.file_len)?;
    }
    *index = plan.after;
    Ok(())
}

fn perform<F: Read + Write + Seek>(file: &mut F, operations: &[Operation]) -> Result<(), Error> {
    // The old places of copied elements get overwritten, so the copies come first. They all go
    // behind the Clusters, where no other copy reads.
    let copies = |operation: &&Operation| matches!(operation, Operation::Copy { .. });
    let others = |operation: &&Operation| !copies(operation);
    for operation in operations
        .iter()
        .filter(copies)
        .chain(operations.iter().filter(others))
    {
        match *operation {
            Operation::Write { pos, ref data } => {
                file.seek(SeekFrom::Start(pos))?;
                file.write_all(data)?;
            }
            Operation::Blank { pos, len } => {
                let header = void_header(len);
                file.seek(SeekFrom::Start(pos))?;
                file.write_all(&header)?;
                let payload = len - header.len() as u64;
                std::io::copy(&mut std::io::repeat(0).take(payload), file)?;
            }
            Operation::Copy { pos, from, len } => copy_within(file, from, pos, len)?,
        }
    }
    file.flush()?;
    Ok(())
}

fn copy_within<F: Read + Write + Seek>(
    file: &mut F,
    from: u64,
    to: u64,
    len: u64,
) -> Result<(), Error> {
    const CHUNK: u64 = 1 << 20;
    let mut buf = Vec::new();
    let mut done = 0;
    while done < len {
        buf.resize((len - done).min(CHUNK) as usize, 0);
        file.seek(SeekFrom::Start(from + done))?;
        file.read_exact(&mut buf)?;
        file.seek(SeekFrom::Start(to + done))?;
        file.write_all(&buf)?;
        done += buf.len() as u64;
    }
    Ok(())
}

/// A part of the Segment payload. The items of a [`Layout`] follow each other without gaps.
#[derive(Debug)]
struct Item {
    pos: u64,
    /// The length with the header.
    len: u64,
    content: Content,
}

#[derive(Debug)]
enum Content {
    /// Something behind the first Cluster that the index does not know.
    Unknown,
    /// Unused space: a Void as it is stored, or one that has yet to be written.
    Void(Option<Level1>),
    Element {
        entry: Level1,
        source: Source,
    },
}

/// Where the bytes of an element are now.
#[derive(Debug)]
enum Source {
    InPlace,
    /// In the file at this offset.
    Elsewhere(u64),
    New(Vec<u8>),
}

impl Item {
    fn void(pos: u64, len: u64) -> Self {
        Self {
            pos,
            len,
            content: Content::Void(None),
        }
    }

    /// An encoded element.
    fn new(pos: u64, data: Vec<u8>) -> Self {
        Self {
            pos,
            len: data.len() as u64,
            content: Content::Element {
                entry: level1_at(pos, &data),
                source: Source::New(data),
            },
        }
    }

    fn end(&self) -> u64 {
        self.pos + self.len
    }

    fn is_void(&self) -> bool {
        matches!(self.content, Content::Void(_))
    }

    /// The ID of the element; `None` for unused and unknown space.
    fn id(&self) -> Option<ElementId> {
        match &self.content {
            Content::Element { entry, .. } => Some(entry.id),
            Content::Unknown | Content::Void(_) => None,
        }
    }
}

/// The content of a Segment while a plan is being made.
struct Layout {
    items: Vec<Item>,
    /// The SeekHeads that are in place.
    seek_heads: Vec<SeekHead>,
    data_start: u64,
    first_cluster: Option<u64>,
    /// The offset of the end of the Segment.
    end: u64,
    /// Whether the Segment ends with the file, so that it can grow and shrink.
    resizable: bool,
}

impl Layout {
    fn new(index: &SegmentIndex) -> Result<Self, Error> {
        let mismatch = |pos: u64, what: &str| {
            Error::Invalid(format!("the file cannot be changed: {what} at byte {pos}"))
        };
        let end = index.segment_end();
        let mut items: Vec<Item> = Vec::with_capacity(index.entries.len());
        let mut pos = index.data_start;
        for (i, entry) in index.entries.iter().enumerate() {
            if entry.pos < pos {
                return Err(mismatch(entry.pos, "overlapping elements"));
            }
            if entry.pos > pos {
                items.push(
                    Self::unknown(index, pos, entry.pos)
                        .ok_or_else(|| mismatch(pos, "unknown data"))?,
                );
            }
            let next = index.entries.get(i + 1).map_or(end, |next| next.pos);
            let entry_end = entry.size.map_or(next, |size| entry.data_pos() + size);
            if entry_end > end {
                return Err(mismatch(entry.pos, "a cut-off element"));
            }
            let content = match entry.id {
                ids::VOID => Content::Void(Some(*entry)),
                _ => Content::Element {
                    entry: *entry,
                    source: Source::InPlace,
                },
            };
            items.push(Item {
                pos: entry.pos,
                len: entry_end - entry.pos,
                content,
            });
            pos = entry_end;
        }
        if pos < end {
            items
                .push(Self::unknown(index, pos, end).ok_or_else(|| mismatch(pos, "unknown data"))?);
        }
        Ok(Self {
            items,
            seek_heads: index.seek_heads.clone(),
            data_start: index.data_start,
            first_cluster: index.first_cluster,
            end,
            resizable: end == index.file_len,
        })
    }

    /// The gap from `pos` to `end`, which only a fast index may have, behind the first Cluster.
    fn unknown(index: &SegmentIndex, pos: u64, end: u64) -> Option<Item> {
        index
            .first_cluster
            .is_some_and(|cluster| cluster < pos)
            .then_some(Item {
                pos,
                len: end - pos,
                content: Content::Unknown,
            })
    }

    fn is_behind_first_cluster(&self, pos: u64) -> bool {
        self.first_cluster.is_some_and(|cluster| cluster < pos)
    }

    /// Turns all elements `id` into Voids of the same size.
    fn blank_all(&mut self, id: ElementId) -> Result<(), Error> {
        for i in 0..self.items.len() {
            let Content::Element { entry, .. } = &self.items[i].content else {
                continue;
            };
            if entry.id != id {
                continue;
            }
            // Behind the first Cluster a fast index cannot tell where such an element ends.
            if entry.size.is_none() && self.is_behind_first_cluster(entry.pos) {
                return Err(Error::Unsupported(format!(
                    "replacing {id} of unknown size behind the Clusters"
                )));
            }
            self.blank(i);
        }
        Ok(())
    }

    fn blank(&mut self, i: usize) {
        self.items[i].content = Content::Void(None);
    }

    /// Joins neighbouring Voids.
    fn merge_voids(&mut self) {
        let mut merged: Vec<Item> = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            match merged.last_mut() {
                Some(last) if last.is_void() && item.is_void() => {
                    last.len += item.len;
                    last.content = Content::Void(None);
                }
                _ => merged.push(item),
            }
        }
        self.items = merged;
    }

    /// Cuts off a Void at the end of the file.
    fn drop_trailing_voids(&mut self) {
        while self.resizable
            && let Some(last) = self.items.pop_if(|last| last.is_void())
        {
            self.end = last.pos;
        }
    }

    /// Takes over what the SeekHeads point to, without the elements `id`. The first SeekHead stays
    /// in place to be rewritten. Another one becomes a Void, unless it lists only Clusters.
    fn take_links(&mut self, index: &SegmentIndex, id: ElementId) -> Vec<(ElementId, u64)> {
        let mut links = Vec::new();
        let mut kept = Vec::new();
        for (i, seek_head) in std::mem::take(&mut self.seek_heads).into_iter().enumerate() {
            if i > 0
                && seek_head
                    .targets
                    .iter()
                    .all(|target| target.0 == ids::CLUSTER)
            {
                kept.push(seek_head);
                continue;
            }
            links.extend(seek_head.targets);
            if i > 0 {
                let item = self.items.iter().position(|item| item.pos == seek_head.pos);
                self.blank(item.expect("a SeekHead has an entry in the index"));
            }
        }
        links.retain(|&(target, pos)| {
            let exists = index
                .entries
                .iter()
                .any(|entry| (entry.id, entry.pos) == (target, pos));
            let is_kept = kept.iter().any(|seek_head| seek_head.pos == pos);
            exists && target != id && (target != ids::SEEK_HEAD || is_kept)
        });
        links.sort_unstable_by_key(|link| link.1);
        links.dedup();
        self.seek_heads = kept;
        links
    }

    /// Everything that a SeekHead should list.
    fn linkable(&self) -> Vec<(ElementId, u64)> {
        let kept = |pos| self.seek_heads.iter().any(|seek_head| seek_head.pos == pos);
        self.items
            .iter()
            .filter_map(|item| Some((item.id()?, item.pos)))
            .filter(|&(id, pos)| id != ids::CLUSTER && (id != ids::SEEK_HEAD || kept(pos)))
            .collect()
    }

    /// Places an element into the first Void that can hold it, else at the end, and returns its
    /// position. Tags go into a Void only when nothing follows it: they are what changes most.
    fn insert(&mut self, element: &Element) -> Result<u64, Error> {
        let first = match element.id {
            ids::TAGS => self.items.len().saturating_sub(1),
            _ => 0,
        };
        for i in first..self.items.len() {
            if self.items[i].is_void()
                && let Some(data) = encode_to_fit(element, self.items[i].len)
            {
                let pos = self.items[i].pos;
                self.replace(i..i + 1, data);
                return Ok(pos);
            }
        }
        self.append(element)
    }

    /// Writes `data` over neighbouring items; the rest of their space becomes a Void.
    fn replace(&mut self, range: Range<usize>, data: Vec<u8>) {
        let end = self.items[range.end - 1].end();
        let item = Item::new(self.items[range.start].pos, data);
        let rest = Item::void(item.end(), end - item.end());
        let rest = (rest.len > 0).then_some(rest);
        self.items.splice(range, std::iter::once(item).chain(rest));
    }

    fn append(&mut self, element: &Element) -> Result<u64, Error> {
        let mut data = Vec::new();
        encode(element, &mut data);
        let item = Item::new(self.end, data);
        self.push(item)
    }

    /// Adds an item at the end and returns its position.
    fn push(&mut self, item: Item) -> Result<u64, Error> {
        if !self.resizable {
            return Err(Error::Invalid(
                "the Segment cannot grow, because the file goes on behind it".into(),
            ));
        }
        let pos = item.pos;
        self.end = item.end();
        self.items.push(item);
        Ok(pos)
    }

    /// Writes a SeekHead with the given links and removes the old one. When there is no room for
    /// it, elements move to the end, or, unless `required`, the file goes without a SeekHead.
    fn write_seek_head(
        &mut self,
        mut links: Vec<(ElementId, u64)>,
        required: bool,
    ) -> Result<(), Error> {
        let kept = |pos| self.seek_heads.iter().any(|seek_head| seek_head.pos == pos);
        let old = self
            .items
            .iter()
            .position(|item| item.id() == Some(ids::SEEK_HEAD) && !kept(item.pos));
        if let Some(i) = old {
            self.blank(i);
            // Together with a Void behind it, but at the old position.
            let has_void = self.items.get(i + 1).is_some_and(Item::is_void);
            let space = i..i + 1 + usize::from(has_void);
            if !links.is_empty()
                && (self.place_seek_head(space.clone(), &links)
                    || self.place_linked_seek_head(space, &links)?)
            {
                return Ok(());
            }
            self.merge_voids();
        }
        if links.is_empty() {
            return Ok(());
        }
        loop {
            let voids: Vec<usize> = (0..self.items.len())
                .filter(|&i| {
                    self.items[i].is_void() && !self.is_behind_first_cluster(self.items[i].pos)
                })
                .collect();
            for &i in &voids {
                if self.place_seek_head(i..i + 1, &links) {
                    return Ok(());
                }
            }
            if !required {
                return Ok(());
            }
            for &i in &voids {
                if self.place_linked_seek_head(i..i + 1, &links)? {
                    return Ok(());
                }
            }
            self.move_to_end(&mut links)?;
        }
    }

    /// Writes a SeekHead over neighbouring items, if it fits.
    fn place_seek_head(&mut self, space: Range<usize>, links: &[(ElementId, u64)]) -> bool {
        let pos = self.items[space.start].pos;
        let len = self.items[space.end - 1].end() - pos;
        let Some(data) = encode_to_fit(&seek_head(links, self.data_start), len) else {
            return false;
        };
        self.replace(space, data);
        self.seek_heads.push(SeekHead {
            pos,
            targets: links.to_vec(),
        });
        true
    }

    /// Writes a SeekHead at the end and one that points to it over neighbouring items, if that
    /// fits.
    fn place_linked_seek_head(
        &mut self,
        space: Range<usize>,
        links: &[(ElementId, u64)],
    ) -> Result<bool, Error> {
        if !self.resizable || !self.place_seek_head(space, &[(ids::SEEK_HEAD, self.end)]) {
            return Ok(false);
        }
        let pos = self.append(&seek_head(links, self.data_start))?;
        self.seek_heads.push(SeekHead {
            pos,
            targets: links.to_vec(),
        });
        Ok(true)
    }

    /// Moves one element from in front of the first Cluster to the end and corrects its link.
    fn move_to_end(&mut self, links: &mut Vec<(ElementId, u64)>) -> Result<(), Error> {
        let i = MOVABLE
            .iter()
            .find_map(|&id| {
                self.items.iter().position(|item| {
                    item.id() == Some(id) && !self.is_behind_first_cluster(item.pos)
                })
            })
            .ok_or_else(|| Error::Invalid("no space for a seek head".into()))?;
        let (old, len) = (self.items[i].pos, self.items[i].len);
        let hole = Item::void(old, len);
        let mut item = std::mem::replace(&mut self.items[i], hole);
        item.pos = self.end;
        if let Content::Element { entry, source } = &mut item.content {
            entry.pos = self.end;
            if matches!(source, Source::InPlace) {
                *source = Source::Elsewhere(old);
            }
            links.retain(|&(_, pos)| pos != old);
            links.push((entry.id, entry.pos));
        }
        self.push(item)?;
        self.merge_voids();
        Ok(())
    }

    /// Lists the operations and describes the changed file.
    fn finish(mut self, index: &SegmentIndex, new: Option<&Element>) -> Result<RewritePlan, Error> {
        let mut after = index.clone();
        let mut operations = Vec::new();
        if let Some(new) = new {
            operations.extend(raise_doc_type_version(&mut after.ebml_header, new)?);
        }
        if self.end != index.segment_end() {
            after.file_len = self.end;
            if index.segment_size.is_some() {
                let size = self.end - self.data_start;
                after.segment_size = Some(size);
                operations.push(segment_size_field(index, size)?);
            }
        }
        after.entries.clear();
        for item in self.items {
            let pos = item.pos;
            match item.content {
                Content::Unknown => {}
                Content::Void(Some(entry)) => after.entries.push(entry),
                Content::Void(None) => {
                    after.entries.push(level1_at(pos, &void_header(item.len)));
                    operations.push(Operation::Blank { pos, len: item.len });
                }
                Content::Element { entry, source } => {
                    after.entries.push(entry);
                    match source {
                        Source::InPlace => {}
                        Source::Elsewhere(from) => operations.push(Operation::Copy {
                            pos,
                            from,
                            len: item.len,
                        }),
                        Source::New(data) => operations.push(Operation::Write { pos, data }),
                    }
                }
            }
        }
        self.seek_heads
            .sort_unstable_by_key(|seek_head| seek_head.pos);
        after.seek_heads = self.seek_heads;
        operations.sort_by_key(Operation::pos);
        Ok(RewritePlan {
            before: index.entries.clone(),
            after,
            operations,
        })
    }
}

/// Encodes an element for a space of `space` bytes, so that nothing or a Void fits behind it;
/// `None` when the space is too small.
fn encode_to_fit(element: &Element, space: u64) -> Option<Vec<u8>> {
    let len = encoded_len(element);
    let rest = space.checked_sub(len)?;
    let mut data = Vec::new();
    if rest != 1 {
        encode(element, &mut data);
        return Some(data);
    }
    // No Void is that small; a wider size field takes the byte.
    encode(element, &mut data);
    let width = read_header(&mut data.as_slice())
        .ok()??
        .size
        .map(size_len)?;
    if width == 8 {
        return None;
    }
    data.clear();
    encode_with_size_width(element, width + 1, &mut data);
    Some(data)
}

/// The header of a Void that takes `len` bytes in total; `len` is at least 2.
fn void_header(len: u64) -> Vec<u8> {
    let mut header = Vec::new();
    write_id(&mut header, ids::VOID);
    // The shortest size field that can hold what remains. At 129 bytes, for example, one byte is
    // too short for 127, but two bytes leave 126.
    let width = (1..=8)
        .find(|&width| size_len(len - 1 - u64::from(width)) <= width)
        .expect("8 bytes can hold every size");
    write_size(&mut header, len - 1 - u64::from(width), Some(width));
    header
}

/// The index entry for an element that starts with `data`.
fn level1_at(pos: u64, data: &[u8]) -> Level1 {
    let header = read_header(&mut &*data)
        .ok()
        .flatten()
        .expect("the data starts with the header of an element");
    Level1 {
        id: header.id,
        pos,
        header_len: header.len,
        size: header.size,
    }
}

fn seek_head(links: &[(ElementId, u64)], data_start: u64) -> Element {
    let seeks = links
        .iter()
        .map(|&(id, pos)| {
            let mut id_bytes = Vec::new();
            write_id(&mut id_bytes, id);
            Element::master(
                ids::SEEK,
                vec![
                    Element::binary(ids::SEEK_ID, id_bytes),
                    Element::uint(ids::SEEK_POSITION, pos - data_start),
                ],
            )
        })
        .collect();
    Element::master(ids::SEEK_HEAD, seeks)
}

/// Writes `size` into the existing size field of the Segment.
fn segment_size_field(index: &SegmentIndex, size: u64) -> Result<Operation, Error> {
    let mut id = Vec::new();
    write_id(&mut id, ids::SEGMENT);
    let width = index.segment_header_len - id.len() as u8;
    if size_len(size) > width {
        return Err(Error::Invalid("segment size field too small".into()));
    }
    let mut data = Vec::new();
    write_size(&mut data, size, Some(width));
    Ok(Operation::Write {
        pos: index.segment_pos + id.len() as u64,
        data,
    })
}

/// Raises the DocTypeVersion in the EBML header to what `new` needs.
fn raise_doc_type_version(header: &mut Element, new: &Element) -> Result<Vec<Operation>, Error> {
    let needed = min_version(new);
    if header.uint_of(ids::DOC_TYPE_VERSION).unwrap_or(1) >= needed {
        return Ok(Vec::new());
    }
    let mut operations = Vec::new();
    for child in header.children_mut() {
        let Some(span) = child.span else {
            continue;
        };
        let size = span.size.unwrap_or(0);
        if child.id == ids::DOC_TYPE_VERSION && size > 0 {
            let mut data = vec![0; size as usize - 1];
            data.push(needed as u8);
            child.value = Value::Uint(needed);
            operations.push(Operation::Write {
                pos: span.data_pos(),
                data,
            });
        } else if child.id == ids::CRC_32 {
            // The checksum no longer holds.
            operations.push(Operation::Blank {
                pos: span.pos,
                len: u64::from(span.header_len) + size,
            });
        }
    }
    header.remove_all(ids::CRC_32);
    if header.uint_of(ids::DOC_TYPE_VERSION) != Some(needed) {
        return Err(Error::Invalid(format!(
            "the EBML header has no room for DocTypeVersion {needed}"
        )));
    }
    Ok(operations)
}

/// The Matroska version that has all elements in the tree.
fn min_version(element: &Element) -> u64 {
    let own = schema::def(element.id).map_or(0, |def| def.min_version.into());
    element
        .children()
        .iter()
        .map(min_version)
        .fold(own, u64::max)
}

#[cfg(test)]
mod tests;
