//! The map of the elements directly below the Segment.

use std::collections::HashSet;
use std::io::{BufReader, Read, Seek, SeekFrom};

use crate::ebml::{Element, Span, decode_element, read_header};
use crate::error::Error;
use crate::matroska::schema::{self, ElementId, Kind, ids};

/// The place of an element directly below the Segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level1 {
    pub id: ElementId,
    /// The absolute offset of the ID.
    pub pos: u64,
    /// Bytes of the ID and the size field together.
    pub header_len: u8,
    /// `None` when the size is stored as unknown.
    pub size: Option<u64>,
}

impl Level1 {
    /// The same place as the span of a decoded element.
    pub fn span(&self) -> Span {
        Span {
            pos: self.pos,
            header_len: self.header_len,
            size: self.size,
        }
    }

    /// The absolute offset of the payload.
    pub fn data_pos(&self) -> u64 {
        self.span().data_pos()
    }
}

/// Where everything in a Matroska file is.
#[derive(Debug, Clone)]
pub struct SegmentIndex {
    pub ebml_header: Element,
    /// The absolute offset of the Segment.
    pub segment_pos: u64,
    pub segment_header_len: u8,
    /// `None` when the size is stored as unknown; the Segment then ends with the file.
    pub segment_size: Option<u64>,
    /// The absolute offset of the Segment payload, which SeekPosition and CueClusterPosition
    /// count from.
    pub data_start: u64,
    /// The absolute offset of the first Cluster.
    pub first_cluster: Option<u64>,
    /// The known elements directly below the Segment, sorted by position.
    pub entries: Vec<Level1>,
    /// The content of the SeekHeads in `entries`, in the same order.
    pub seek_heads: Vec<SeekHead>,
    pub file_len: u64,
}

/// What a SeekHead points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeekHead {
    /// The absolute offset of the SeekHead.
    pub pos: u64,
    /// The IDs and the absolute offsets of the elements, as stored; a damaged file may name wrong
    /// ones. Empty when the SeekHead cannot be decoded.
    pub targets: Vec<(ElementId, u64)>,
}

impl SegmentIndex {
    /// The absolute offset of the end of the Segment, at most the end of the file.
    pub fn segment_end(&self) -> u64 {
        segment_end(self.data_start, self.segment_size, self.file_len)
    }
}

/// How thoroughly [`index_segment`] looks for elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseMode {
    /// Everything up to and including the first Cluster, and whatever the SeekHeads point to.
    Fast,
    /// The whole Segment.
    Full,
}

/// Reads the EBML header and finds the elements below the first Segment.
pub fn index_segment<R: Read + Seek>(r: &mut R, mode: ParseMode) -> Result<SegmentIndex, Error> {
    let mut scanner = Scanner::new(r)?;
    let file_len = scanner.len();
    let header = scanner
        .header(file_len)?
        .filter(|header| header.id == ids::EBML)
        .ok_or_else(|| Error::Matroska("the file does not start with an EBML header".into()))?;
    let ebml_header = scanner.load(&header, file_len)?;
    let segment = find_segment(&mut scanner)?;
    let data_start = segment.data_pos();
    let end = segment_end(data_start, segment.size, file_len);

    let mut entries = Vec::new();
    let mut first_cluster = None;
    while let Some(entry) = scanner.child(&[ids::SEGMENT], end)? {
        entries.push(entry);
        if entry.id == ids::CLUSTER {
            first_cluster.get_or_insert(entry.pos);
            if mode == ParseMode::Fast {
                break;
            }
        }
        scanner.skip(&entry, end)?;
    }
    let seek_heads = match mode {
        ParseMode::Fast => follow_seek_heads(&mut scanner, &mut entries, data_start, end)?,
        ParseMode::Full => read_seek_heads(&mut scanner, &entries, data_start, end)?,
    };
    Ok(SegmentIndex {
        ebml_header,
        segment_pos: segment.pos,
        segment_header_len: segment.header_len,
        segment_size: segment.size,
        data_start,
        first_cluster,
        entries,
        seek_heads,
        file_len,
    })
}

fn segment_end(data_start: u64, size: Option<u64>, file_len: u64) -> u64 {
    size.map_or(file_len, |size| (data_start + size).min(file_len))
}

fn find_segment<R: Read + Seek>(scanner: &mut Scanner<R>) -> Result<Level1, Error> {
    let end = scanner.len();
    while let Some(header) = scanner.header(end)? {
        if header.id == ids::SEGMENT {
            return Ok(header);
        }
        scanner.skip(&header, end)?;
    }
    Err(Error::Matroska("the file has no Segment".into()))
}

/// Adds the elements that the SeekHeads in `entries` point to, directly or through other
/// SeekHeads, and returns the SeekHeads. Targets that are something else than they should be are
/// not added.
fn follow_seek_heads<R: Read + Seek>(
    scanner: &mut Scanner<R>,
    entries: &mut Vec<Level1>,
    data_start: u64,
    end: u64,
) -> Result<Vec<SeekHead>, Error> {
    let is_seek_head = |entry: &Level1| entry.id == ids::SEEK_HEAD;
    let mut seen: HashSet<u64> = entries.iter().map(|entry| entry.pos).collect();
    let mut pending: Vec<Level1> = entries.iter().copied().filter(is_seek_head).collect();
    let mut seek_heads = Vec::new();
    while let Some(entry) = pending.pop() {
        let targets = seek_targets(&scanner.load(&entry, end)?, data_start);
        for &(id, pos) in &targets {
            if pos >= end || !seen.insert(pos) {
                continue;
            }
            scanner.seek(pos)?;
            let target = match scanner.header(end) {
                Ok(Some(target)) if target.id == id => target,
                Ok(_) | Err(Error::Ebml { .. }) => continue,
                Err(err) => return Err(err),
            };
            entries.push(target);
            if is_seek_head(&target) {
                pending.push(target);
            }
        }
        seek_heads.push(SeekHead {
            pos: entry.pos,
            targets,
        });
    }
    entries.sort_unstable_by_key(|entry| entry.pos);
    seek_heads.sort_unstable_by_key(|seek_head| seek_head.pos);
    Ok(seek_heads)
}

/// Reads the SeekHeads in `entries`. The walk over the whole Segment does not depend on them, so
/// a damaged one is not an error.
fn read_seek_heads<R: Read + Seek>(
    scanner: &mut Scanner<R>,
    entries: &[Level1],
    data_start: u64,
    end: u64,
) -> Result<Vec<SeekHead>, Error> {
    let mut seek_heads = Vec::new();
    for entry in entries.iter().filter(|entry| entry.id == ids::SEEK_HEAD) {
        let targets = match scanner.load(entry, end) {
            Ok(seek_head) => seek_targets(&seek_head, data_start),
            Err(Error::Ebml { .. }) => Vec::new(),
            Err(err) => return Err(err),
        };
        seek_heads.push(SeekHead {
            pos: entry.pos,
            targets,
        });
    }
    Ok(seek_heads)
}

/// The IDs and absolute offsets in a SeekHead.
fn seek_targets(seek_head: &Element, data_start: u64) -> Vec<(ElementId, u64)> {
    seek_head
        .find_all(ids::SEEK)
        .filter_map(seek_target)
        .filter_map(|(id, position)| Some((id, data_start.checked_add(position)?)))
        .collect()
}

/// The ID and the relative position in a Seek element.
fn seek_target(seek: &Element) -> Option<(ElementId, u64)> {
    let id = seek.binary_of(ids::SEEK_ID)?;
    if id.len() > 4 {
        return None;
    }
    let id = id
        .iter()
        .fold(0, |value, &byte| value << 8 | u32::from(byte));
    Some((ElementId(id), seek.uint_of(ids::SEEK_POSITION)?))
}

/// Reads element headers and payloads from a file and keeps track of the position.
///
/// After an error the position is undefined until the next [`Scanner::seek`].
pub(crate) struct Scanner<R> {
    r: BufReader<R>,
    pos: u64,
    len: u64,
}

impl<R: Read + Seek> Scanner<R> {
    /// Starts at the beginning of the file.
    pub fn new(mut r: R) -> Result<Self, Error> {
        let len = r.seek(SeekFrom::End(0))?;
        r.seek(SeekFrom::Start(0))?;
        Ok(Self {
            r: BufReader::new(r),
            pos: 0,
            len,
        })
    }

    /// The length of the file.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn pos(&self) -> u64 {
        self.pos
    }

    pub fn seek(&mut self, pos: u64) -> Result<(), Error> {
        // A relative seek keeps the buffer when the target is inside it.
        match pos.checked_signed_diff(self.pos) {
            Some(delta) => self.r.seek_relative(delta)?,
            None => {
                self.r.seek(SeekFrom::Start(pos))?;
            }
        }
        self.pos = pos;
        Ok(())
    }

    /// Reads the element header at the current position and moves to the payload; `None` at
    /// `end`, the end of the enclosing element.
    pub fn header(&mut self, end: u64) -> Result<Option<Level1>, Error> {
        let pos = self.pos;
        if pos >= end {
            return Ok(None);
        }
        let header = read_header(&mut self.r).map_err(|err| err.offset_by(pos))?;
        let Some(header) = header else {
            return Ok(None);
        };
        self.pos += u64::from(header.len);
        if self.pos > end {
            return Err(Error::Ebml {
                pos,
                msg: format!("the header of {} is cut off", header.id),
            });
        }
        Ok(Some(Level1 {
            id: header.id,
            pos,
            header_len: header.len,
            size: header.size,
        }))
    }

    /// Like [`Scanner::header`] for the next child of an element of unknown size, which also ends
    /// before an element that cannot be inside it. `path` lists the open elements, outermost
    /// first.
    pub fn child(&mut self, path: &[ElementId], end: u64) -> Result<Option<Level1>, Error> {
        let child = self.header(end)?;
        if let Some(child) = child
            && schema::ends_unknown_size(child.id, path)
        {
            self.seek(child.pos)?;
            return Ok(None);
        }
        Ok(child)
    }

    /// Moves behind `element`, or to `end` when it claims to be longer than that.
    pub fn skip(&mut self, element: &Level1, end: u64) -> Result<(), Error> {
        match element.size {
            Some(size) => self.seek((element.data_pos() + size).min(end)),
            None => self.skip_unknown_size(element, end),
        }
    }

    /// Moves behind an element of unknown size, by walking over its children.
    fn skip_unknown_size(&mut self, element: &Level1, end: u64) -> Result<(), Error> {
        self.seek(element.data_pos())?;
        let mut path = schema::ancestors(element.id);
        let outer = path.len();
        let mut open = *element;
        loop {
            if schema::def(open.id).is_none_or(|def| def.kind != Kind::Master) {
                return Err(Error::Ebml {
                    pos: open.pos,
                    msg: format!("{} has an unknown size", open.id),
                });
            }
            path.push(open.id);
            open = loop {
                let Some(child) = self.header(end)? else {
                    return Ok(());
                };
                while schema::ends_unknown_size(child.id, &path) {
                    path.pop();
                    if path.len() == outer {
                        return self.seek(child.pos);
                    }
                }
                match child.size {
                    Some(_) => self.skip(&child, end)?,
                    None => break child,
                }
            };
        }
    }

    /// Reads `element` with its header into `buf`, replacing the old content, and moves behind
    /// it. It must not reach beyond `end`.
    pub fn read_element(
        &mut self,
        element: &Level1,
        end: u64,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let element_end = match element.size {
            Some(size) => element.data_pos() + size,
            None => {
                self.skip_unknown_size(element, end)?;
                self.pos
            }
        };
        let cut_off = || Error::Ebml {
            pos: element.pos,
            msg: format!("{} is cut off", element.id),
        };
        if element_end > end {
            return Err(cut_off());
        }
        self.seek(element.pos)?;
        let len = element_end - element.pos;
        buf.clear();
        buf.reserve(usize::try_from(len).map_err(|_| cut_off())?);
        if self.r.by_ref().take(len).read_to_end(buf)? as u64 != len {
            return Err(cut_off());
        }
        self.pos = element_end;
        Ok(())
    }

    /// Reads and decodes `element`, which must not reach beyond `end`, and moves behind it.
    pub fn load(&mut self, element: &Level1, end: u64) -> Result<Element, Error> {
        let mut data = Vec::new();
        self.read_element(element, end, &mut data)?;
        decode_element(&data, element.pos)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::matroska::test_segment::{bytes, ebml_header, file, known, seek_head, unknown};

    fn index(data: &[u8], mode: ParseMode) -> SegmentIndex {
        index_segment(&mut Cursor::new(data), mode).unwrap()
    }

    fn ids_of(index: &SegmentIndex) -> Vec<ElementId> {
        index.entries.iter().map(|entry| entry.id).collect()
    }

    fn info() -> Vec<u8> {
        let title = Element::text(ids::TITLE, "x");
        bytes(&Element::master(ids::INFO, vec![title]))
    }

    fn cluster_children() -> Vec<u8> {
        let mut children = bytes(&Element::uint(ids::TIMESTAMP, 7));
        children.extend(bytes(&Element::binary(
            ids::SIMPLE_BLOCK,
            [0x81, 0, 0, 0x80, 1],
        )));
        children
    }

    #[test]
    fn full_mode_lists_every_element() {
        let cluster = known(ids::CLUSTER, &cluster_children());
        let tags = bytes(&Element::master(ids::TAGS, vec![]));
        let data = file(known, &[&info(), &cluster, &cluster, &tags]);
        let index = index(&data, ParseMode::Full);
        assert_eq!(
            ids_of(&index),
            [ids::INFO, ids::CLUSTER, ids::CLUSTER, ids::TAGS]
        );
        assert_eq!(index.first_cluster, Some(index.entries[1].pos));
        assert_eq!(index.data_start, index.entries[0].pos);
        assert_eq!(
            index.data_start + index.segment_size.unwrap(),
            data.len() as u64
        );
        assert_eq!(index.ebml_header.text_of(ids::DOC_TYPE), Some("matroska"));
        for entry in &index.entries {
            let pos = usize::try_from(entry.pos).unwrap();
            let header = read_header(&mut &data[pos..]).unwrap().unwrap();
            assert_eq!((header.id, header.size), (entry.id, entry.size));
        }
    }

    #[test]
    fn unknown_sizes_end_at_the_next_sibling_and_at_the_end_of_the_file() {
        let mut children = cluster_children();
        // An element the schema does not know does not end the Cluster.
        children.extend(bytes(&Element::binary(ElementId(0x4DBC), [1])));
        // Neither does a child of unknown size, nor anything inside it.
        let block = bytes(&Element::binary(ids::BLOCK, [0x81, 0, 0, 0, 1]));
        children.extend(unknown(ids::BLOCK_GROUP, &block));
        children.extend(bytes(&Element::uint(ids::PREV_SIZE, 1)));
        let cluster = unknown(ids::CLUSTER, &children);
        let tags = bytes(&Element::master(ids::TAGS, vec![]));
        let data = file(unknown, &[&info(), &cluster, &cluster, &tags]);
        let index = index(&data, ParseMode::Full);
        assert_eq!(
            ids_of(&index),
            [ids::INFO, ids::CLUSTER, ids::CLUSTER, ids::TAGS]
        );
        let [_, first, second, tags] = index.entries[..] else {
            unreachable!()
        };
        assert_eq!(second.pos, first.pos + cluster.len() as u64);
        assert_eq!(tags.pos, second.pos + cluster.len() as u64);
        assert_eq!((first.size, index.segment_size), (None, None));
        assert_eq!(index.segment_end(), data.len() as u64);
    }

    #[test]
    fn an_appended_file_is_not_part_of_an_unknown_size_segment() {
        let cluster = unknown(ids::CLUSTER, &cluster_children());
        let one = file(unknown, &[&info(), &cluster]);
        let index = index(&[&one[..], &one[..]].concat(), ParseMode::Full);
        assert_eq!(ids_of(&index), [ids::INFO, ids::CLUSTER]);
    }

    #[test]
    fn fast_mode_follows_linked_seek_heads() {
        let info = info();
        let cluster = known(ids::CLUSTER, &cluster_children());
        let cues = bytes(&Element::master(ids::CUES, vec![]));
        let tags = bytes(&Element::master(ids::TAGS, vec![]));
        let head_len = seek_head(&[(ids::INFO, 0), (ids::SEEK_HEAD, 0)]).len();
        let second_len = seek_head(&[(ids::TAGS, 0); 4]).len();
        let info_pos = head_len;
        let second_pos = info_pos + info.len() + 2 * cluster.len();
        let cues_pos = second_pos + second_len;
        let tags_pos = cues_pos + cues.len();
        let first = seek_head(&[(ids::INFO, info_pos), (ids::SEEK_HEAD, second_pos)]);
        let second = seek_head(&[
            (ids::TAGS, tags_pos),
            // A link back, a stale entry and one behind the end of the file.
            (ids::SEEK_HEAD, 0),
            (ids::CHAPTERS, cues_pos),
            (ids::ATTACHMENTS, 60_000),
        ]);
        let data = file(
            known,
            &[&first, &info, &cluster, &cluster, &second, &cues, &tags],
        );
        let index = index(&data, ParseMode::Fast);
        // The second Cluster and the Cues are not linked.
        assert_eq!(
            ids_of(&index),
            [
                ids::SEEK_HEAD,
                ids::INFO,
                ids::CLUSTER,
                ids::SEEK_HEAD,
                ids::TAGS
            ]
        );
        let absolute = |pos: usize| index.data_start + u64::try_from(pos).unwrap();
        assert_eq!(index.entries[4].pos, absolute(tags_pos));
        let first = SeekHead {
            pos: absolute(0),
            targets: vec![
                (ids::INFO, absolute(info_pos)),
                (ids::SEEK_HEAD, absolute(second_pos)),
            ],
        };
        assert_eq!(index.seek_heads[0], first);
        assert_eq!(index.seek_heads[1].targets.len(), 4);
        let full = self::index(&data, ParseMode::Full);
        assert_eq!(full.seek_heads, index.seek_heads);
    }

    #[test]
    fn a_cut_off_file_can_still_be_indexed() {
        let cluster = known(ids::CLUSTER, &cluster_children());
        let mut data = file(known, &[&info(), &cluster]);
        data.truncate(data.len() - 3);
        let index = index(&data, ParseMode::Full);
        assert_eq!(ids_of(&index), [ids::INFO, ids::CLUSTER]);
        assert_eq!(index.segment_end(), data.len() as u64);
    }

    #[test]
    fn files_without_a_segment_are_rejected() {
        for data in [&b""[..], b"RIFF....WAVE", &ebml_header()] {
            assert!(index_segment(&mut Cursor::new(data), ParseMode::Fast).is_err());
        }
    }
}
