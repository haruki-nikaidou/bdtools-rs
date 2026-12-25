//! Turning blocks and extents into bytes.
//!
//! [`BlockReader`] reads the structures of the file system while an image is
//! opened. [`RunReader`] and [`InlineReader`] are the handles to its files.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError};

use super::icb::{FileData, FileEntry, parse_continuation};
use super::tag::{Extent, ExtentKind};
use crate::error::{BdError, ScanError, ScanStage};
use crate::vfs::ReadSeek;

/// Bounds on what a malformed image can make the reader do. No Blu-ray comes
/// near them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// Files and directories in the tree.
    pub(super) max_nodes: usize,
    /// Directories inside each other below the root.
    pub(super) max_depth: usize,
    /// Bytes read of one directory.
    pub(super) max_dir_bytes: u64,
    /// Blocks that continue the extent list of one file.
    pub(super) max_continuations: usize,
    /// Extents, and separately runs, of one file.
    pub(super) max_extents: usize,
    /// Blocks searched for the file set descriptor.
    pub(super) max_file_set_blocks: u64,
}

impl Limits {
    pub(super) const DEFAULT: Self = Self {
        max_nodes: 1 << 20,
        max_depth: 1 << 10,
        max_dir_bytes: 64 << 20,
        max_continuations: 4096,
        max_extents: 1 << 16,
        max_file_set_blocks: 256,
    };
}

/// Where the blocks of a partition are in the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Partition {
    /// One after another from sector `start` on.
    Physical { start: u64 },
    /// In the extents of a file in the physical partition that starts at sector
    /// `start`. The mirror file, if usable, holds a copy of every block.
    Metadata {
        start: u64,
        main: Vec<Extent>,
        mirror: Vec<Extent>,
    },
}

/// Which of the two copies of a metadata partition to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Copy {
    Main,
    Mirror,
}

/// Consecutive bytes of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Run {
    /// Offset in the image, or `None` for zeros that are not stored.
    pub(super) source: Option<u64>,
    /// Length in bytes.
    pub(super) len: u64,
}

/// Size and data of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Body {
    /// The declared size, which may exceed what `content` covers.
    pub(super) length: u64,
    pub(super) content: Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Content {
    Embedded(Arc<[u8]>),
    Runs(Arc<[Run]>),
}

/// Reads logical blocks of an opened volume.
pub(super) struct BlockReader<'a> {
    pub(super) image: &'a mut dyn ReadSeek,
    /// Size of a logical block in bytes, not zero.
    pub(super) block_size: u64,
    /// Indexed by partition reference number.
    pub(super) partitions: Vec<Partition>,
    pub(super) limits: Limits,
}

impl BlockReader<'_> {
    /// Reads one block, or `None` when the volume has no such block.
    pub(super) fn read_block(&mut self, partition: u16, block: u64) -> io::Result<Option<Vec<u8>>> {
        let Some(runs) = self.locate(Copy::Main, partition, block, self.block_size) else {
            return Ok(None);
        };
        match read_runs(self.image, &runs) {
            Ok(data) => Ok(Some(data)),
            Err(error) => {
                let mirror = self.locate(Copy::Mirror, partition, block, self.block_size);
                self.read_mirror(mirror).ok_or(error).map(Some)
            }
        }
    }

    /// Reads an extent of a file in partition `owner`, but at most `max_len` bytes.
    fn read_extent(
        &mut self,
        owner: u16,
        extent: Extent,
        max_len: u64,
    ) -> Result<Vec<u8>, BdError> {
        // Shortened before it is located, so that a length beyond the partition
        // does no harm when the rest is not wanted.
        let max_len = u32::try_from(max_len).unwrap_or(u32::MAX);
        let extent = Extent {
            length: extent.length.min(max_len),
            ..extent
        };
        let runs = self
            .extent_runs(Copy::Main, owner, extent)
            .ok_or(BdError::StructureNotFound)?;
        read_runs(self.image, &runs).or_else(|error| {
            let mirror = self.extent_runs(Copy::Mirror, owner, extent);
            self.read_mirror(mirror).ok_or(BdError::Io(error))
        })
    }

    fn read_mirror(&mut self, runs: Option<Vec<Run>>) -> Option<Vec<u8>> {
        read_runs(self.image, &runs?).ok()
    }

    /// Collects the extents of a file in partition `owner`, following the
    /// continuations of the list.
    pub(super) fn extents_of(
        &mut self,
        entry: &FileEntry,
        owner: u16,
    ) -> Result<Vec<Extent>, BdError> {
        let FileData::Extents(form, listed) = &entry.data else {
            return Ok(Vec::new());
        };
        let max_extents = self.limits.max_extents;
        let mut extents = Vec::new();
        let mut pending: Vec<Extent> = listed.iter().copied().take(max_extents).collect();
        let mut continuations = 0;
        // Continuations append to the queue, so this is a walk by index.
        let mut next = 0;
        while let Some(&extent) = pending.get(next) {
            next += 1;
            if extent.kind != ExtentKind::Continuation {
                extents.push(extent);
                continue;
            }
            continuations += 1;
            if continuations > self.limits.max_continuations {
                break;
            }
            let block = self.read_extent(owner, extent, self.block_size)?;
            let more = parse_continuation(&block, *form).unwrap_or_default();
            let queued = pending.len() - next;
            let room = max_extents.saturating_sub(extents.len() + queued);
            pending.extend(more.into_iter().take(room));
        }
        Ok(extents)
    }

    /// Reads the data of a directory.
    pub(super) fn directory_data(
        &mut self,
        entry: &FileEntry,
        owner: u16,
    ) -> Result<Vec<u8>, BdError> {
        if let FileData::Embedded(data) = &entry.data {
            return Ok(data.clone());
        }
        let mut data = Vec::new();
        for extent in self.extents_of(entry, owner)? {
            let room = self.limits.max_dir_bytes - data.len() as u64;
            if room == 0 {
                break;
            }
            data.extend(self.read_extent(owner, extent, room)?);
        }
        Ok(data)
    }

    /// Locates the data of a file. Extents outside the volume are left out.
    pub(super) fn file_body(&mut self, entry: &FileEntry, owner: u16) -> Result<Body, BdError> {
        let content = if let FileData::Embedded(data) = &entry.data {
            Content::Embedded(data.as_slice().into())
        } else {
            let mut runs = Vec::new();
            for extent in self.extents_of(entry, owner)? {
                let located = self.extent_runs(Copy::Main, owner, extent);
                let room = self.limits.max_extents - runs.len();
                runs.extend(located.into_iter().flatten().take(room));
            }
            Content::Runs(runs.into())
        };
        Ok(Body {
            length: entry.length,
            content,
        })
    }

    /// Locates an extent of a file in partition `owner`. A continuation is located
    /// like data.
    pub(super) fn extent_runs(&self, copy: Copy, owner: u16, extent: Extent) -> Option<Vec<Run>> {
        let len = u64::from(extent.length);
        match extent.kind {
            ExtentKind::Recorded | ExtentKind::Continuation => {
                let partition = extent.partition.unwrap_or(owner);
                self.locate(copy, partition, u64::from(extent.block), len)
            }
            ExtentKind::Allocated | ExtentKind::Unallocated => {
                (copy == Copy::Main).then(|| vec![Run { source: None, len }])
            }
        }
    }

    /// Locates `len` bytes that start with a block.
    pub(super) fn locate(
        &self,
        copy: Copy,
        partition: u16,
        block: u64,
        len: u64,
    ) -> Option<Vec<Run>> {
        match (self.partitions.get(usize::from(partition))?, copy) {
            (Partition::Physical { start }, Copy::Main) => {
                let source = Some((start + block) * self.block_size);
                Some(vec![Run { source, len }])
            }
            (Partition::Physical { .. }, Copy::Mirror) => None,
            (Partition::Metadata { start, main, .. }, Copy::Main) => {
                metadata_runs(*start, main, block, len, self.block_size)
            }
            (Partition::Metadata { start, mirror, .. }, Copy::Mirror) => {
                metadata_runs(*start, mirror, block, len, self.block_size)
            }
        }
    }
}

/// Locates `len` bytes that start with a block of a metadata partition, whose
/// blocks are those of `extents` in the physical partition at sector `start`.
/// `None` unless all of them are mapped.
pub(super) fn metadata_runs(
    start: u64,
    extents: &[Extent],
    block: u64,
    len: u64,
    block_size: u64,
) -> Option<Vec<Run>> {
    let mut runs: Vec<Run> = Vec::new();
    // The range still to be located, counted from the start of the extent.
    let mut skip = block * block_size;
    let mut left = len;
    for extent in extents {
        if left == 0 {
            break;
        }
        // A partial block at the end of an extent is not mapped.
        let mapped = u64::from(extent.length) / block_size * block_size;
        if skip >= mapped {
            skip -= mapped;
            continue;
        }
        let source = (start + u64::from(extent.block)) * block_size + skip;
        let taken = left.min(mapped - skip);
        match runs.last_mut() {
            Some(last)
                if last
                    .source
                    .is_some_and(|last_source| last_source + last.len == source) =>
            {
                last.len += taken;
            }
            _ => runs.push(Run {
                source: Some(source),
                len: taken,
            }),
        }
        skip = 0;
        left -= taken;
    }
    (left == 0).then_some(runs)
}

/// Reads the bytes at `offset` of the image.
pub(super) fn read_at(image: &mut dyn ReadSeek, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    let mut data = vec![0; usize::try_from(len).map_err(io::Error::other)?];
    image.seek(SeekFrom::Start(offset))?;
    image.read_exact(&mut data)?;
    Ok(data)
}

pub(super) fn read_runs(image: &mut dyn ReadSeek, runs: &[Run]) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    for run in runs {
        match run.source {
            Some(offset) => data.extend(read_at(image, offset, run.len)?),
            None => data.resize(data.len() + run.len as usize, 0),
        }
    }
    Ok(data)
}

/// A handle to a file whose data is in runs.
///
/// Bytes that cannot be read are returned as zeros. The first failure of each
/// handle is recorded.
pub(super) struct RunReader {
    name: String,
    errors: Arc<Mutex<Vec<ScanError>>>,
    has_failed: bool,
    image: Box<dyn ReadSeek + Send>,
    runs: Arc<[Run]>,
    length: u64,
    position: u64,
    /// The run read last and the position in the file where it starts.
    current: usize,
    current_start: u64,
}

impl RunReader {
    pub(super) fn new(
        name: String,
        image: Box<dyn ReadSeek + Send>,
        runs: Arc<[Run]>,
        length: u64,
        errors: Arc<Mutex<Vec<ScanError>>>,
    ) -> Self {
        Self {
            name,
            errors,
            has_failed: false,
            image,
            runs,
            length,
            position: 0,
            current: 0,
            current_start: 0,
        }
    }

    /// Moves to the run that holds the position. `None` past the last one.
    fn find_run(&mut self) -> Option<Run> {
        if self.position < self.current_start {
            self.current = 0;
            self.current_start = 0;
        }
        loop {
            let run = *self.runs.get(self.current)?;
            if self.position < self.current_start + run.len {
                return Some(run);
            }
            self.current_start += run.len;
            self.current += 1;
        }
    }

    fn read_image(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.image.seek(SeekFrom::Start(offset))?;
        self.image.read(buf)
    }

    fn record(&mut self, error: io::Error) {
        if self.has_failed {
            return;
        }
        self.has_failed = true;
        self.errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(ScanError {
                file: format!("{} @ byte {}", self.name, self.position),
                stage: ScanStage::SectorRead,
                reason: BdError::Io(error),
            });
    }
}

impl Read for RunReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let buf = clip(buf, self.length.saturating_sub(self.position));
        if buf.is_empty() {
            return Ok(0);
        }
        let Some(run) = self.find_run() else {
            return Ok(0);
        };
        let skip = self.position - self.current_start;
        let buf = clip(buf, run.len - skip);
        let read = match run.source {
            Some(source) => self.read_image(source + skip, buf).unwrap_or_else(|error| {
                self.record(error);
                buf.fill(0);
                buf.len()
            }),
            None => {
                buf.fill(0);
                buf.len()
            }
        };
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for RunReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.position = seek_target(self.position, self.length, target)?;
        Ok(self.position)
    }
}

/// A handle to a file stored in its file entry. Zeros follow the stored bytes when
/// the declared size is larger.
pub(super) struct InlineReader {
    data: Arc<[u8]>,
    length: u64,
    position: u64,
}

impl InlineReader {
    pub(super) fn new(data: Arc<[u8]>, length: u64) -> Self {
        Self {
            data,
            length,
            position: 0,
        }
    }
}

impl Read for InlineReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let buf = clip(buf, self.length.saturating_sub(self.position));
        let stored = usize::try_from(self.position)
            .ok()
            .and_then(|position| self.data.get(position..))
            .unwrap_or_default();
        let (from_data, zeros) = buf.split_at_mut(stored.len().min(buf.len()));
        from_data.copy_from_slice(&stored[..from_data.len()]);
        zeros.fill(0);
        self.position += buf.len() as u64;
        Ok(buf.len())
    }
}

impl Seek for InlineReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.position = seek_target(self.position, self.length, target)?;
        Ok(self.position)
    }
}

/// The first `max_len` bytes of `buf`, or all of it.
fn clip(buf: &mut [u8], max_len: u64) -> &mut [u8] {
    let len = usize::try_from(max_len).map_or(buf.len(), |max_len| max_len.min(buf.len()));
    &mut buf[..len]
}

fn seek_target(position: u64, length: u64, target: SeekFrom) -> io::Result<u64> {
    let moved = match target {
        SeekFrom::Start(offset) => Some(offset),
        SeekFrom::Current(delta) => position.checked_add_signed(delta),
        SeekFrom::End(delta) => length.checked_add_signed(delta),
    };
    moved.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid udf seek"))
}

#[cfg(test)]
mod tests;
