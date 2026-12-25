//! Iterates over the blocks of all Clusters.

use std::io::{Read, Seek};

use crate::ebml::{Element, Span, decode_element};
use crate::error::Error;
use crate::matroska::block::{BlockHeader, parse_block};
use crate::matroska::index::{Level1, Scanner, SegmentIndex};
use crate::matroska::schema::ids;

/// One SimpleBlock or BlockGroup. All times are nanoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRecord {
    /// The TrackNumber.
    pub track: u64,
    pub timestamp: i64,
    /// The BlockDuration, which covers all frames of the block.
    pub block_duration: Option<u64>,
    /// The flag of a SimpleBlock; a BlockGroup is a keyframe when it has no ReferenceBlock.
    pub keyframe: bool,
    pub discardable: bool,
    /// The frames as stored, still compressed if the track has ContentEncodings.
    pub frames: Vec<Vec<u8>>,
    /// BlockAddID and BlockAdditional.
    pub additions: Vec<(u64, Vec<u8>)>,
    pub discard_padding: Option<i64>,
    pub codec_state: Option<Vec<u8>>,
    /// The number of ReferenceBlock elements.
    pub reference_count: u8,
    /// The block was stored as a SimpleBlock.
    pub simple: bool,
    /// The absolute offset of the SimpleBlock or BlockGroup.
    pub block_pos: u64,
    /// The absolute offset of the Cluster.
    pub cluster_pos: u64,
}

/// The timestamp and the duration of every frame in a block. The duration is an equal share of
/// the BlockDuration, else the DefaultDuration of the track, else unknown.
pub fn frame_times(record: &BlockRecord, default_duration: Option<u64>) -> Vec<(i64, Option<u64>)> {
    let count = record.frames.len() as u64;
    let duration = record
        .block_duration
        .and_then(|duration| duration.checked_div(count))
        .or(default_duration);
    (0..count)
        .map(|i| {
            let offset = i.saturating_mul(duration.unwrap_or(0));
            (record.timestamp.saturating_add_unsigned(offset), duration)
        })
        .collect()
}

/// Reads the blocks of a Segment in file order, from the first Cluster to the end.
pub struct ClusterReader<R> {
    scanner: Scanner<R>,
    segment_end: u64,
    timestamp_scale: u64,
    cluster: Option<OpenCluster>,
    finished: bool,
    /// The current element, kept to reuse the allocation.
    buf: Vec<u8>,
}

/// What the blocks of a Cluster need to know about it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClusterHead {
    /// The absolute offset of the Cluster.
    pub pos: u64,
    /// The Timestamp in Segment ticks, once it was read.
    pub timestamp: Option<u64>,
    pub timestamp_scale: u64,
}

#[derive(Clone, Copy)]
struct OpenCluster {
    head: ClusterHead,
    bounds: ClusterBounds,
}

/// Where a Cluster ends.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ClusterBounds {
    /// At this offset.
    Known(u64),
    /// Before the next element that cannot be inside a Cluster, at the latest at this offset.
    Unknown(u64),
}

impl ClusterBounds {
    pub fn new(cluster: &Level1, segment_end: u64) -> Self {
        match cluster.size {
            Some(size) => Self::Known((cluster.data_pos() + size).min(segment_end)),
            None => Self::Unknown(segment_end),
        }
    }

    /// The offset that no child reaches beyond.
    pub fn end(self) -> u64 {
        match self {
            Self::Known(end) | Self::Unknown(end) => end,
        }
    }

    /// The next child of the Cluster; `None` at its end.
    pub fn child<R: Read + Seek>(self, scanner: &mut Scanner<R>) -> Result<Option<Level1>, Error> {
        match self {
            Self::Known(end) => scanner.header(end),
            Self::Unknown(end) => scanner.child(&[ids::SEGMENT, ids::CLUSTER], end),
        }
    }
}

impl<R: Read + Seek> ClusterReader<R> {
    /// `timestamp_scale` is the TimestampScale of the Segment, see
    /// [`info::timestamp_scale`](crate::matroska::info::timestamp_scale).
    pub fn new(r: R, index: &SegmentIndex, timestamp_scale: u64) -> Result<Self, Error> {
        let mut scanner = Scanner::new(r)?;
        if let Some(pos) = index.first_cluster {
            scanner.seek(pos)?;
        }
        Ok(Self {
            scanner,
            segment_end: index.segment_end(),
            timestamp_scale,
            cluster: None,
            finished: index.first_cluster.is_none(),
            buf: Vec::new(),
        })
    }

    /// The absolute offset up to which the file was read.
    pub fn position(&self) -> u64 {
        self.scanner.pos()
    }

    /// The next block; `None` at the end of the Segment. After an error there are no more blocks.
    #[allow(clippy::should_implement_trait)] // `Result<Option<_>>` works with `?`
    pub fn next(&mut self) -> Result<Option<BlockRecord>, Error> {
        if self.finished {
            return Ok(None);
        }
        let result = self.read_block();
        self.finished = !matches!(result, Ok(Some(_)));
        result
    }

    fn read_block(&mut self) -> Result<Option<BlockRecord>, Error> {
        loop {
            let Some(cluster) = &mut self.cluster else {
                self.cluster = self.next_cluster()?;
                if self.cluster.is_none() {
                    return Ok(None);
                }
                continue;
            };
            let Some(child) = cluster.bounds.child(&mut self.scanner)? else {
                self.cluster = None;
                continue;
            };
            let end = cluster.bounds.end();
            match child.id {
                ids::TIMESTAMP => {
                    cluster.head.timestamp = self.scanner.load(&child, end)?.as_uint();
                }
                ids::SIMPLE_BLOCK => {
                    self.scanner.read_element(&child, end, &mut self.buf)?;
                    let data = &self.buf[usize::from(child.header_len)..];
                    return simple_block_record(data, &child.span(), &cluster.head).map(Some);
                }
                ids::BLOCK_GROUP => {
                    self.scanner.read_element(&child, end, &mut self.buf)?;
                    let group = decode_element(&self.buf, child.pos)?;
                    return block_group_record(&group, child.pos, &cluster.head).map(Some);
                }
                _ => self.scanner.skip(&child, end)?,
            }
        }
    }

    /// Moves into the next Cluster, over any other elements.
    fn next_cluster(&mut self) -> Result<Option<OpenCluster>, Error> {
        while let Some(element) = self.scanner.child(&[ids::SEGMENT], self.segment_end)? {
            if element.id == ids::CLUSTER {
                return Ok(Some(OpenCluster {
                    head: ClusterHead {
                        pos: element.pos,
                        timestamp: None,
                        timestamp_scale: self.timestamp_scale,
                    },
                    bounds: ClusterBounds::new(&element, self.segment_end),
                }));
            }
            self.scanner.skip(&element, self.segment_end)?;
        }
        Ok(None)
    }
}

/// Reads the payload `data` of the SimpleBlock at `span`.
pub(crate) fn simple_block_record(
    data: &[u8],
    span: &Span,
    cluster: &ClusterHead,
) -> Result<BlockRecord, Error> {
    let (header, ranges) = parse_block(data, true).map_err(|err| err.offset_by(span.data_pos()))?;
    Ok(BlockRecord {
        track: header.track,
        timestamp: timestamp(cluster, span.pos, &header)?,
        block_duration: None,
        keyframe: header.keyframe,
        discardable: header.discardable,
        frames: ranges
            .into_iter()
            .map(|range| data[range].to_vec())
            .collect(),
        additions: Vec::new(),
        discard_padding: None,
        codec_state: None,
        reference_count: 0,
        simple: true,
        block_pos: span.pos,
        cluster_pos: cluster.pos,
    })
}

/// Reads the BlockGroup that was found at `pos`.
pub(crate) fn block_group_record(
    group: &Element,
    pos: u64,
    cluster: &ClusterHead,
) -> Result<BlockRecord, Error> {
    let block = group.find(ids::BLOCK).ok_or_else(|| Error::Ebml {
        pos,
        msg: "BlockGroup has no Block".to_owned(),
    })?;
    let data = block.as_binary().unwrap_or_default();
    let data_pos = block.span.map_or(pos, |span| span.data_pos());
    let (header, ranges) = parse_block(data, false).map_err(|err| err.offset_by(data_pos))?;
    let references = group.find_all(ids::REFERENCE_BLOCK).count();
    Ok(BlockRecord {
        track: header.track,
        timestamp: timestamp(cluster, pos, &header)?,
        block_duration: group
            .uint_of(ids::BLOCK_DURATION)
            .map(|ticks| ticks.saturating_mul(cluster.timestamp_scale)),
        keyframe: references == 0,
        discardable: false,
        frames: ranges
            .into_iter()
            .map(|range| data[range].to_vec())
            .collect(),
        additions: group
            .find(ids::BLOCK_ADDITIONS)
            .map_or_else(Vec::new, additions),
        discard_padding: group.int_of(ids::DISCARD_PADDING),
        codec_state: group.binary_of(ids::CODEC_STATE).map(<[u8]>::to_vec),
        reference_count: u8::try_from(references).unwrap_or(u8::MAX),
        simple: false,
        block_pos: pos,
        cluster_pos: cluster.pos,
    })
}

/// The timestamp in nanoseconds of the block at `pos`.
fn timestamp(cluster: &ClusterHead, pos: u64, header: &BlockHeader) -> Result<i64, Error> {
    let error = |msg: &str| Error::Ebml {
        pos,
        msg: msg.to_owned(),
    };
    let base = cluster
        .timestamp
        .ok_or_else(|| error("the block comes before the Timestamp of its Cluster"))?;
    let ticks = i128::from(base) + i128::from(header.rel_timestamp);
    i64::try_from(ticks * i128::from(cluster.timestamp_scale))
        .map_err(|_| error("the timestamp of the block is out of range"))
}

fn additions(block_additions: &Element) -> Vec<(u64, Vec<u8>)> {
    block_additions
        .find_all(ids::BLOCK_MORE)
        .filter_map(|more| {
            let id = more.uint_of(ids::BLOCK_ADD_ID).unwrap_or(1);
            Some((id, more.binary_of(ids::BLOCK_ADDITIONAL)?.to_vec()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::matroska::index::{ParseMode, index_segment};
    use crate::matroska::test_segment::{Wrap, bytes, file, known, unknown};

    const SCALE: u64 = 1_000_000;

    fn read_all(data: &[u8]) -> Result<Vec<BlockRecord>, Error> {
        let index = index_segment(&mut Cursor::new(data), ParseMode::Fast)?;
        let mut reader = ClusterReader::new(Cursor::new(data), &index, SCALE)?;
        let mut records = Vec::new();
        while let Some(record) = reader.next()? {
            records.push(record);
        }
        Ok(records)
    }

    fn cluster(wrap: Wrap, timestamp: u64, blocks: &[Element]) -> Vec<u8> {
        let mut payload = bytes(&Element::uint(ids::TIMESTAMP, timestamp));
        for block in blocks {
            payload.extend(bytes(block));
        }
        wrap(ids::CLUSTER, &payload)
    }

    /// A key SimpleBlock of track 1 with two Xiph-laced frames, 2 ticks before its Cluster.
    fn simple_block() -> Element {
        Element::binary(ids::SIMPLE_BLOCK, [0x81, 0xFF, 0xFE, 0x82, 1, 1, 7, 8, 9])
    }

    fn block_group(mut others: Vec<Element>) -> Element {
        others.insert(0, Element::binary(ids::BLOCK, [0x82, 0, 5, 0, 42]));
        Element::master(ids::BLOCK_GROUP, others)
    }

    #[test]
    fn every_field_of_a_block_group_is_read() {
        let more = |children| Element::master(ids::BLOCK_MORE, children);
        let additions = Element::master(
            ids::BLOCK_ADDITIONS,
            vec![
                more(vec![Element::binary(ids::BLOCK_ADDITIONAL, [1])]),
                more(vec![
                    Element::binary(ids::BLOCK_ADDITIONAL, [2, 3]),
                    Element::uint(ids::BLOCK_ADD_ID, 4),
                ]),
            ],
        );
        let group = block_group(vec![
            additions,
            Element::uint(ids::BLOCK_DURATION, 40),
            Element::int(ids::REFERENCE_BLOCK, -40),
            Element::int(ids::REFERENCE_BLOCK, 40),
            Element::binary(ids::CODEC_STATE, [9]),
            Element::int(ids::DISCARD_PADDING, -300),
        ]);
        let data = file(known, &[&cluster(known, 100, &[group])]);
        let index = index_segment(&mut Cursor::new(&data), ParseMode::Fast).unwrap();
        let cluster_pos = index.first_cluster.unwrap();
        // The Cluster has a header of 5 or more bytes and a Timestamp of 3 bytes.
        let header_len = u64::from(index.entries[0].header_len);
        assert_eq!(
            read_all(&data).unwrap(),
            [BlockRecord {
                track: 2,
                timestamp: 105_000_000,
                block_duration: Some(40_000_000),
                keyframe: false,
                discardable: false,
                frames: vec![vec![42]],
                additions: vec![(1, vec![1]), (4, vec![2, 3])],
                discard_padding: Some(-300),
                codec_state: Some(vec![9]),
                reference_count: 2,
                simple: false,
                block_pos: cluster_pos + header_len + 3,
                cluster_pos,
            }]
        );
    }

    #[test]
    fn known_and_unknown_sizes_give_the_same_blocks() {
        let tags = bytes(&Element::master(ids::TAGS, vec![]));
        let blocks = [
            simple_block(),
            Element::uint(ids::PREV_SIZE, 3),
            block_group(vec![]),
        ];
        for segment in [known as Wrap, unknown] {
            for wrap in [known as Wrap, unknown] {
                let first = cluster(wrap, 10, &blocks);
                let second = cluster(wrap, 20, &blocks[..1]);
                let data = file(segment, &[&tags, &first, &tags, &second, &tags]);
                let summary: Vec<_> = read_all(&data)
                    .unwrap()
                    .into_iter()
                    .map(|record| {
                        (
                            record.track,
                            record.timestamp,
                            record.keyframe,
                            record.frames,
                        )
                    })
                    .collect();
                let laced = vec![vec![7], vec![8, 9]];
                assert_eq!(
                    summary,
                    [
                        (1, 8_000_000, true, laced.clone()),
                        (2, 15_000_000, true, vec![vec![42]]),
                        (1, 18_000_000, true, laced),
                    ]
                );
            }
        }
    }

    #[test]
    fn a_cut_off_block_is_an_error_after_the_complete_ones() {
        let mut data = file(
            known,
            &[&cluster(known, 0, &[simple_block(), simple_block()])],
        );
        data.pop();
        let index = index_segment(&mut Cursor::new(&data), ParseMode::Fast).unwrap();
        let mut reader = ClusterReader::new(Cursor::new(&data), &index, SCALE).unwrap();
        assert!(reader.next().unwrap().is_some());
        assert!(reader.next().is_err());
        assert!(reader.next().unwrap().is_none());
    }

    #[test]
    fn a_segment_without_clusters_has_no_blocks() {
        let tags = bytes(&Element::master(ids::TAGS, vec![]));
        assert!(read_all(&file(known, &[&tags])).unwrap().is_empty());
    }

    #[test]
    fn frame_times_prefer_the_block_duration() {
        let mut record = read_all(&file(known, &[&cluster(known, 10, &[simple_block()])]))
            .unwrap()
            .remove(0);
        assert_eq!(
            frame_times(&record, Some(5)),
            [(8_000_000, Some(5)), (8_000_005, Some(5))]
        );
        assert_eq!(
            frame_times(&record, None),
            [(8_000_000, None), (8_000_000, None)]
        );
        record.block_duration = Some(100);
        assert_eq!(
            frame_times(&record, Some(5)),
            [(8_000_000, Some(50)), (8_000_050, Some(50))]
        );
    }
}
