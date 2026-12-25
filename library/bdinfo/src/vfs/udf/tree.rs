//! Opening a volume and reading its directories.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::SeekFrom;

use super::descriptor::{
    Avdp, Lvd, MetadataMap, PartitionDescriptor, PartitionMap, parse_file_set,
    parse_primary_volume, parse_sequence_pointer,
};
use super::fid::parse_directory;
use super::icb::FileEntry;
use super::reader::{BlockReader, Body, Limits, Partition, read_at};
use super::tag::{Extent, ExtentAd, LbAddr, TAG_TERMINATING, tag_identifier};
use crate::bytes::read_u32_le;
use crate::error::BdError;
use crate::vfs::{ReadSeek, find_named};

/// The sector size of all discs, assumed until the volume states its block size.
const SECTOR_SIZE: u64 = 2048;
/// Where the anchor is.
const ANCHOR_SECTOR: u64 = 256;
/// The most sectors of a volume descriptor sequence that are read.
const MAX_SEQUENCE_SECTORS: u32 = 256;
/// The largest accepted block size. Blu-ray discs have 2048 bytes; the cap keeps
/// the buffers for hostile images small.
const MAX_BLOCK_SIZE: u64 = 32 << 10;

/// File types of the two files that hold a metadata partition (UDF 2.2.13).
const FILE_TYPE_METADATA: u8 = 250;
const FILE_TYPE_METADATA_MIRROR: u8 = 251;

/// An opened volume.
pub(super) struct Volume<'a> {
    pub(super) blocks: BlockReader<'a>,
    pub(super) label: String,
    /// Where the file entry of the root directory is.
    pub(super) root: LbAddr,
}

impl<'a> Volume<'a> {
    pub(super) fn open(image: &'a mut dyn ReadSeek, limits: Limits) -> Result<Self, BdError> {
        let anchor = find_anchor(image)?;
        let descriptors = match read_sequence(image, anchor.main) {
            Ok(main) if main.is_usable() => main,
            main => match read_sequence(image, anchor.reserve) {
                Ok(reserve) if reserve.is_usable() => reserve,
                _ => main?,
            },
        };
        let (_, volume) = descriptors
            .logical_volume
            .ok_or(BdError::StructureNotFound)?;
        let block_size = u64::from(volume.block_size);
        if block_size == 0 || block_size > MAX_BLOCK_SIZE {
            return Err(BdError::StructureNotFound);
        }
        let mut blocks = BlockReader {
            image,
            block_size,
            partitions: Vec::new(),
            limits,
        };
        let starts = descriptors
            .partitions
            .into_iter()
            .map(|(number, (_, start))| (number, start))
            .collect();
        map_partitions(&mut blocks, &volume.partition_maps, &starts)?;
        let root = find_file_set(&mut blocks, volume.file_set)?;
        let label = if volume.identifier.is_empty() {
            descriptors
                .volume_identifier
                .map_or_else(String::new, |(_, identifier)| identifier)
        } else {
            volume.identifier
        };
        Ok(Self {
            blocks,
            label,
            root,
        })
    }
}

/// Reads the anchor from sector 256, else from one of the two places at the end
/// of the image that may hold a copy (UDF 2.2.3).
fn find_anchor(image: &mut dyn ReadSeek) -> Result<Avdp, BdError> {
    let error = match read_anchor(image, ANCHOR_SECTOR) {
        Ok(anchor) => return Ok(anchor),
        Err(error) => error,
    };
    let Ok(size) = image.seek(SeekFrom::End(0)) else {
        return Err(error);
    };
    let sectors = size / SECTOR_SIZE;
    [1, 257]
        .into_iter()
        .find_map(|from_end| read_anchor(image, sectors.saturating_sub(from_end)).ok())
        .ok_or(error)
}

fn read_anchor(image: &mut dyn ReadSeek, sector: u64) -> Result<Avdp, BdError> {
    let data = read_at(image, sector * SECTOR_SIZE, SECTOR_SIZE)?;
    Avdp::parse(&data).ok_or(BdError::StructureNotFound)
}

/// The descriptors of a sequence, each with its sequence number.
#[derive(Default)]
struct Descriptors {
    logical_volume: Option<(u32, Lvd)>,
    volume_identifier: Option<(u32, String)>,
    /// First sectors by partition number.
    partitions: BTreeMap<u16, (u32, u32)>,
}

impl Descriptors {
    fn is_usable(&self) -> bool {
        self.logical_volume.is_some() && !self.partitions.is_empty()
    }
}

/// Reads a volume descriptor sequence. Of descriptors that occur more than once
/// the one with the highest sequence number prevails, then the last (3/8.4.3).
fn read_sequence(image: &mut dyn ReadSeek, extent: ExtentAd) -> Result<Descriptors, BdError> {
    let sectors_of = |extent: ExtentAd| extent.length / SECTOR_SIZE as u32;
    let mut found = Descriptors::default();
    let mut sector = u64::from(extent.location);
    let mut left = sectors_of(extent);
    // Pointers can lead in circles, so the limit is on all extents together.
    for _ in 0..MAX_SEQUENCE_SECTORS {
        if left == 0 {
            break;
        }
        let data = read_at(image, sector * SECTOR_SIZE, SECTOR_SIZE)?;
        sector += 1;
        left -= 1;
        let number = read_u32_le(&data, 16).unwrap_or(0);
        if let Some(volume) = Lvd::parse(&data) {
            keep_prevailing(&mut found.logical_volume, number, volume);
        } else if let Some(partition) = PartitionDescriptor::parse(&data) {
            let kept = found
                .partitions
                .entry(partition.number)
                .or_insert((number, partition.start));
            if number >= kept.0 {
                *kept = (number, partition.start);
            }
        } else if let Some(identifier) = parse_primary_volume(&data) {
            keep_prevailing(&mut found.volume_identifier, number, identifier);
        } else if let Some(next) = parse_sequence_pointer(&data) {
            sector = u64::from(next.location);
            left = sectors_of(next);
        } else if tag_identifier(&data, 0) == Some(TAG_TERMINATING) {
            break;
        }
    }
    Ok(found)
}

fn keep_prevailing<T>(kept: &mut Option<(u32, T)>, number: u32, value: T) {
    if kept
        .as_ref()
        .is_none_or(|(previous, _)| number >= *previous)
    {
        *kept = Some((number, value));
    }
}

/// Locates the partitions of a volume. `starts` holds the first sectors by
/// partition number.
pub(super) fn map_partitions(
    blocks: &mut BlockReader<'_>,
    maps: &[PartitionMap],
    starts: &BTreeMap<u16, u32>,
) -> Result<(), BdError> {
    let start_of = |number: u16| {
        starts
            .get(&number)
            .map(|&start| u64::from(start))
            .ok_or(BdError::StructureNotFound)
    };
    for map in maps {
        let partition = match map {
            PartitionMap::Physical(number) => Partition::Physical {
                start: start_of(*number)?,
            },
            PartitionMap::Metadata(metadata) => {
                let start = start_of(metadata.partition_number)?;
                // Extents name partitions by the index of their map, not by number.
                let owner = maps
                    .iter()
                    .position(|map| *map == PartitionMap::Physical(metadata.partition_number))
                    .and_then(|index| u16::try_from(index).ok())
                    .ok_or(BdError::StructureNotFound)?;
                open_metadata_partition(blocks, *metadata, start, owner)?
            }
            // Nothing on a Blu-ray lies in such a partition.
            PartitionMap::Other => Partition::Physical { start: 0 },
        };
        blocks.partitions.push(partition);
    }
    Ok(())
}

fn open_metadata_partition(
    blocks: &mut BlockReader<'_>,
    map: MetadataMap,
    start: u64,
    owner: u16,
) -> Result<Partition, BdError> {
    let main = metadata_extents(
        blocks,
        start + u64::from(map.main_file),
        FILE_TYPE_METADATA,
        owner,
    );
    let mirror = metadata_extents(
        blocks,
        start + u64::from(map.mirror_file),
        FILE_TYPE_METADATA_MIRROR,
        owner,
    );
    let (main, mirror) = match (main, mirror) {
        (Some(main), mirror) => (main, mirror.unwrap_or_default()),
        (None, Some(mirror)) => (mirror, Vec::new()),
        (None, None) => return Err(BdError::StructureNotFound),
    };
    Ok(Partition::Metadata {
        start,
        main,
        mirror,
    })
}

/// Reads the extents of the metadata file whose file entry is at `sector`. `None`
/// when that is not such a file or it has no extents.
fn metadata_extents(
    blocks: &mut BlockReader<'_>,
    sector: u64,
    file_type: u8,
    owner: u16,
) -> Option<Vec<Extent>> {
    let data = read_at(blocks.image, sector * blocks.block_size, blocks.block_size).ok()?;
    let entry = FileEntry::parse(&data).filter(|entry| entry.file_type == file_type)?;
    let extents = blocks.extents_of(&entry, owner).ok()?;
    (!extents.is_empty()).then_some(extents)
}

/// Searches an extent for the file set descriptor and returns the root directory
/// it names. The descriptor is in the first block of all known discs.
fn find_file_set(blocks: &mut BlockReader<'_>, extent: Extent) -> Result<LbAddr, BdError> {
    let partition = extent.partition.ok_or(BdError::StructureNotFound)?;
    let count = u64::from(extent.length)
        .div_ceil(blocks.block_size)
        .clamp(1, blocks.limits.max_file_set_blocks);
    for index in 0..count {
        let data = blocks
            .read_block(partition, u64::from(extent.block) + index)?
            .ok_or(BdError::StructureNotFound)?;
        if let Some(root) = parse_file_set(&data) {
            return Ok(root);
        }
        if tag_identifier(&data, 0) == Some(TAG_TERMINATING) {
            break;
        }
    }
    Err(BdError::StructureNotFound)
}

/// All files and directories of a volume.
#[derive(Debug)]
pub(super) struct Tree {
    /// The root directory is the first.
    nodes: Vec<Node>,
}

#[derive(Debug)]
struct Node {
    /// Empty for the root directory.
    name: String,
    kind: NodeKind,
}

#[derive(Debug)]
enum NodeKind {
    /// Indices of the children, in the order of the directory.
    Dir(Vec<usize>),
    File(Body),
}

impl Tree {
    /// Reads all directories of a volume.
    ///
    /// Entries that lead nowhere are left out. A failure to read a directory
    /// itself is an error. Every file entry is visited once, which also ends
    /// directories that contain themselves.
    pub(super) fn read(volume: &mut Volume<'_>) -> Result<Self, BdError> {
        let limits = volume.blocks.limits;
        let mut nodes = vec![Node {
            name: String::new(),
            kind: NodeKind::Dir(Vec::new()),
        }];
        let mut visited = BTreeSet::from([volume.root]);
        let mut queue = VecDeque::from([(0, volume.root, 0)]);
        while let Some((parent, entry, depth)) = queue.pop_front() {
            for child in read_directory(&mut volume.blocks, entry)? {
                if nodes.len() >= limits.max_nodes {
                    break;
                }
                let is_too_deep = child.body.is_none() && depth >= limits.max_depth;
                if is_too_deep || !visited.insert(child.entry) {
                    continue;
                }
                let index = nodes.len();
                if let NodeKind::Dir(children) = &mut nodes[parent].kind {
                    children.push(index);
                }
                if child.body.is_none() {
                    queue.push_back((index, child.entry, depth + 1));
                }
                nodes.push(Node {
                    name: child.name,
                    kind: child
                        .body
                        .map_or_else(|| NodeKind::Dir(Vec::new()), NodeKind::File),
                });
            }
        }
        Ok(Self { nodes })
    }

    /// Lists a directory as names with the body of each file. `None` when there is
    /// no such directory.
    pub(super) fn directory(
        &self,
        path: &[&str],
    ) -> Option<impl Iterator<Item = (&str, Option<&Body>)> + Clone> {
        let mut index = 0;
        for wanted in path {
            let directories = self
                .children(index)
                .filter(|&child| matches!(self.nodes[child].kind, NodeKind::Dir(_)))
                .map(|child| (self.nodes[child].name.as_str(), child));
            index = find_named(directories, |directory| directory.0, wanted)?.1;
        }
        Some(self.children(index).map(|child| {
            let node = &self.nodes[child];
            let body = match &node.kind {
                NodeKind::Dir(_) => None,
                NodeKind::File(body) => Some(body),
            };
            (node.name.as_str(), body)
        }))
    }

    /// Finds a file and returns its name as stored and its body.
    pub(super) fn file(&self, path: &[&str]) -> Option<(&str, &Body)> {
        let (wanted, dir) = path.split_last()?;
        let files = self
            .directory(dir)?
            .filter_map(|(name, body)| Some((name, body?)));
        find_named(files, |file| file.0, wanted)
    }

    fn children(&self, directory: usize) -> impl Iterator<Item = usize> + Clone {
        let children = match &self.nodes[directory].kind {
            NodeKind::Dir(children) => children.as_slice(),
            NodeKind::File(_) => &[],
        };
        children.iter().copied()
    }
}

/// A named entry of a directory.
pub(super) struct Child {
    pub(super) name: String,
    pub(super) entry: LbAddr,
    /// `None` for a directory.
    pub(super) body: Option<Body>,
}

/// Reads the directory whose file entry is at `address`. It is empty when there is
/// no file entry of a directory there.
pub(super) fn read_directory(
    blocks: &mut BlockReader<'_>,
    address: LbAddr,
) -> Result<Vec<Child>, BdError> {
    let entry = blocks
        .read_block(address.partition, u64::from(address.block))?
        .and_then(|data| FileEntry::parse(&data))
        .filter(FileEntry::is_directory);
    let Some(entry) = entry else {
        return Ok(Vec::new());
    };
    let mut children = Vec::new();
    for fid in parse_directory(&blocks.directory_data(&entry, address.partition)?) {
        if fid.is_parent() || fid.is_deleted() {
            continue;
        }
        let LbAddr { partition, block } = fid.entry;
        let Ok(Some(data)) = blocks.read_block(partition, u64::from(block)) else {
            continue;
        };
        let Some(entry) = FileEntry::parse(&data) else {
            continue;
        };
        let body = if entry.is_directory() {
            None
        } else {
            Some(blocks.file_body(&entry, partition)?)
        };
        children.push(Child {
            name: fid.name,
            entry: fid.entry,
            body,
        });
    }
    Ok(children)
}

#[cfg(test)]
mod tests;
