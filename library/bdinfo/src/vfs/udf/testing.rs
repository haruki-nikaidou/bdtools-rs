//! Builders for descriptors and images. A descriptor fills one sector.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::Arc;

use super::IsoReader;
use crate::vfs::ReadSeek;

/// The sector size of every built image.
pub(super) const SECTOR: usize = 2048;

/// Overwrites the bytes from `offset` on.
pub(super) fn put(buf: &mut [u8], offset: usize, data: &[u8]) {
    buf[offset..offset + data.len()].copy_from_slice(data);
}

/// Corrects the checksum of the tag at `offset`.
pub(super) fn fix_tag(buf: &mut [u8], offset: usize) {
    let tag = &mut buf[offset..offset + 16];
    tag[4] = 0;
    tag[4] = tag.iter().fold(0, |sum, &byte| sum.wrapping_add(byte));
}

fn tagged(identifier: u16, len: usize) -> Vec<u8> {
    let mut buf = vec![0; len];
    put(&mut buf, 0, &identifier.to_le_bytes());
    put(&mut buf, 2, &3_u16.to_le_bytes());
    fix_tag(&mut buf, 0);
    buf
}

/// An otherwise empty descriptor.
pub(super) fn descriptor(identifier: u16) -> Vec<u8> {
    tagged(identifier, SECTOR)
}

/// A `short_ad`; `kind` is the extent type.
pub(super) fn sad(kind: u32, len: u32, block: u32) -> Vec<u8> {
    [(kind << 30 | len).to_le_bytes(), block.to_le_bytes()].concat()
}

/// A `long_ad`.
pub(super) fn lad(kind: u32, len: u32, block: u32, partition: u16) -> Vec<u8> {
    let mut ad = sad(kind, len, block);
    ad.extend(partition.to_le_bytes());
    ad.extend([0; 6]);
    ad
}

/// A file entry (261) or extended file entry (266) with the ICB `flags` and the
/// allocation descriptors or embedded data `ad`.
pub(super) fn fe(identifier: u16, file_type: u8, flags: u16, length: u64, ad: &[u8]) -> Vec<u8> {
    let mut buf = descriptor(identifier);
    put(&mut buf, 20, &4_u16.to_le_bytes());
    put(&mut buf, 27, &[file_type]);
    put(&mut buf, 34, &flags.to_le_bytes());
    put(&mut buf, 56, &length.to_le_bytes());
    let area = if identifier == 266 { 216 } else { 176 };
    put(&mut buf, area - 4, &(ad.len() as u32).to_le_bytes());
    put(&mut buf, area, ad);
    buf
}

/// A file identifier descriptor with a Latin-1 name.
pub(super) fn fid(characteristics: u8, name: &str, block: u32, partition: u16) -> Vec<u8> {
    let mut cs0 = Vec::new();
    if !name.is_empty() {
        cs0.push(8);
        cs0.extend(name.as_bytes());
    }
    fid_bytes(characteristics, &cs0, 0, block, partition)
}

/// A file identifier descriptor with an encoded name behind `implementation_use`
/// zero bytes.
pub(super) fn fid_bytes(
    characteristics: u8,
    name: &[u8],
    implementation_use: u16,
    block: u32,
    partition: u16,
) -> Vec<u8> {
    let name_start = 38 + usize::from(implementation_use);
    let mut buf = tagged(257, (name_start + name.len()).next_multiple_of(4));
    put(&mut buf, 18, &[characteristics, name.len() as u8]);
    put(&mut buf, 20, &lad(0, 0x800, block, partition));
    put(&mut buf, 36, &implementation_use.to_le_bytes());
    put(&mut buf, name_start, name);
    buf
}

/// An allocation extent descriptor that holds `ads`.
pub(super) fn aed(ads: &[u8]) -> Vec<u8> {
    let mut buf = tagged(258, 24 + ads.len());
    put(&mut buf, 20, &(ads.len() as u32).to_le_bytes());
    put(&mut buf, 24, ads);
    buf
}

/// Joins the entries of a directory.
pub(super) fn dir_data(fids: &[Vec<u8>]) -> Vec<u8> {
    fids.concat()
}

/// An anchor whose main descriptor sequence is `len` bytes at sector `location`.
pub(super) fn avdp(location: u32, len: u32) -> Vec<u8> {
    avdp_full(location, len, 0, 0)
}

/// An anchor with a reserve sequence too.
pub(super) fn avdp_full(location: u32, len: u32, reserve: u32, reserve_len: u32) -> Vec<u8> {
    let mut buf = descriptor(2);
    put(&mut buf, 16, &sad(0, len, location));
    put(&mut buf, 24, &sad(0, reserve_len, reserve));
    buf
}

/// A pointer to the next extent of the descriptor sequence.
pub(super) fn vdp(location: u32, len: u32) -> Vec<u8> {
    let mut buf = descriptor(3);
    put(&mut buf, 20, &sad(0, len, location));
    buf
}

/// Writes a Latin-1 string into a field of `size` bytes.
fn put_dstring(buf: &mut [u8], offset: usize, size: usize, text: &str) {
    buf[offset] = 8;
    put(buf, offset + 1, text.as_bytes());
    buf[offset + size - 1] = text.len() as u8 + 1;
}

/// A primary volume descriptor.
pub(super) fn pvd(label: &str) -> Vec<u8> {
    let mut buf = descriptor(1);
    put_dstring(&mut buf, 24, 32, label);
    buf
}

/// A terminating descriptor.
pub(super) fn term() -> Vec<u8> {
    descriptor(8)
}

/// Sets the sequence number of a volume descriptor.
pub(super) fn with_vdsn(mut volume_descriptor: Vec<u8>, number: u32) -> Vec<u8> {
    put(&mut volume_descriptor, 16, &number.to_le_bytes());
    volume_descriptor
}

/// A partition descriptor.
pub(super) fn pd(number: u16, start: u32) -> Vec<u8> {
    let mut buf = descriptor(5);
    put(&mut buf, 22, &number.to_le_bytes());
    put(&mut buf, 188, &start.to_le_bytes());
    buf
}

/// The map of a physical partition.
pub(super) fn phys_map(number: u16) -> Vec<u8> {
    let mut map = vec![1, 6, 0, 0];
    map.extend(number.to_le_bytes());
    map
}

/// The map of a metadata partition.
pub(super) fn meta_map(number: u16, main_file: u32, mirror_file: u32) -> Vec<u8> {
    let mut map = vec![0; 64];
    put(&mut map, 0, &[2, 64]);
    put(&mut map, 5, b"*UDF Metadata Partition");
    put(&mut map, 38, &number.to_le_bytes());
    put(&mut map, 40, &main_file.to_le_bytes());
    put(&mut map, 44, &mirror_file.to_le_bytes());
    map
}

/// A logical volume descriptor. `file_set` is a `long_ad`.
pub(super) fn lvd(label: &str, block_size: u32, file_set: &[u8], maps: &[Vec<u8>]) -> Vec<u8> {
    let table = maps.concat();
    let mut buf = descriptor(6);
    put_dstring(&mut buf, 84, 128, label);
    put(&mut buf, 212, &block_size.to_le_bytes());
    put(&mut buf, 248, file_set);
    put(&mut buf, 264, &(table.len() as u32).to_le_bytes());
    put(&mut buf, 268, &(maps.len() as u32).to_le_bytes());
    put(&mut buf, 440, &table);
    buf
}

/// A logical volume with 2048-byte blocks, one physical partition of number 0 and
/// the file set descriptor in block 1.
pub(super) fn simple_lvd(label: &str) -> Vec<u8> {
    lvd(label, 2048, &lad(0, 0x800, 1, 0), &[phys_map(0)])
}

/// A file set descriptor.
pub(super) fn fsd(partition: u16, block: u32) -> Vec<u8> {
    let mut buf = descriptor(256);
    put(&mut buf, 400, &lad(0, 0x800, block, partition));
    buf
}

/// An image that is written sector by sector.
pub(super) struct Iso {
    pub(super) bytes: Vec<u8>,
}

impl Iso {
    pub(super) fn new(sectors: usize) -> Self {
        Self {
            bytes: vec![0; sectors * SECTOR],
        }
    }

    pub(super) fn write(&mut self, sector: usize, data: &[u8]) {
        put(&mut self.bytes, sector * SECTOR, data);
    }

    /// Writes a directory whose entries are in the block after its file entry.
    /// `sector` holds block `block` of the partition.
    fn write_directory(&mut self, sector: usize, block: u32, fids: &[Vec<u8>]) {
        let data = dir_data(fids);
        let len = data.len();
        let entry = fe(261, 4, 0, len as u64, &sad(0, len as u32, block + 1));
        self.write(sector, &entry);
        self.write(sector + 1, &data);
    }
}

/// An image with the partition at sector 260 and the root directory at block 2,
/// which is sector 262.
pub(super) fn iso_with_root(sectors: usize, label: &str, fids: &[Vec<u8>]) -> Iso {
    let mut iso = Iso::new(sectors);
    iso.write(256, &avdp(257, 2 * 2048));
    iso.write(257, &pd(0, 260));
    iso.write(258, &simple_lvd(label));
    iso.write(261, &fsd(0, 2));
    iso.write_directory(262, 2, fids);
    iso
}

/// An image with every way to store a file: `data.bin` in two extents, `tiny.txt`
/// and `SUB/leaf.txt` embedded, `hide.x` hidden, `sparse.bin` not recorded. There
/// is also a deleted file and a second name for `data.bin`.
pub(super) fn physical_iso() -> Vec<u8> {
    let mut iso = iso_with_root(
        300,
        "",
        &[
            fid(0x0A, "", 2, 0),
            fid(0x02, "SUB", 5, 0),
            fid(0x00, "data.bin", 6, 0),
            fid(0x00, "tiny.txt", 7, 0),
            fid(0x05, "gone", 9, 0),
            fid(0x01, "hide.x", 8, 0),
            fid(0x00, "dup", 6, 0),
            fid(0x00, "sparse.bin", 10, 0),
        ],
    );
    // The sequence also has a map of unknown type and an empty sector.
    iso.write(256, &avdp(257, 3 * 2048));
    let maps = [phys_map(0), vec![9, 6, 0, 0, 0, 0]];
    iso.write(258, &lvd("VOLPHYS", 2048, &lad(0, 0x800, 1, 0), &maps));
    let sub = dir_data(&[fid(0x0A, "", 5, 0), fid(0x00, "leaf.txt", 11, 0)]);
    iso.write(265, &fe(266, 4, 3, sub.len() as u64, &sub));
    let extents = [sad(0, 2048, 20), sad(0, 100, 21)].concat();
    iso.write(266, &fe(261, 5, 0, 2148, &extents));
    iso.write(280, &[0xAB; SECTOR]);
    iso.write(281, &[0xCD; SECTOR]);
    iso.write(267, &fe(261, 5, 3, 5, b"hello"));
    iso.write(268, &fe(261, 5, 0, 10, &sad(0, 10, 22)));
    iso.write(282, b"0123456789");
    iso.write(269, &fe(261, 5, 3, 4, b"gone"));
    iso.write(270, &fe(261, 5, 0, 16, &sad(1, 16, 99)));
    iso.write(271, &fe(261, 5, 3, 4, b"leaf"));
    iso.bytes
}

/// The content of `FILE.BIN` in the images with a metadata partition.
pub(super) const PAYLOAD: &[u8; 64] =
    b"physical-partition-data-bytes-payload-0123456789ABCDEF0123456789";

/// An image whose directories are in a metadata partition. The physical partition
/// starts at sector 300 and has the number `number`; blocks 0 to 5 of the metadata
/// partition are at sector 310.
fn metadata_volume(sectors: usize, label: &str, number: u16) -> Iso {
    let mut iso = Iso::new(sectors);
    iso.write(256, &avdp(257, 2 * 2048));
    iso.write(257, &pd(number, 300));
    let maps = [phys_map(number), meta_map(number, 2, 3)];
    iso.write(258, &lvd(label, 2048, &lad(0, 0x800, 1, 1), &maps));
    iso.write(302, &fe(261, 250, 0, 6 * 2048, &sad(0, 6 * 2048, 10)));
    write_metadata(&mut iso, 310);
    iso.write(320, PAYLOAD);
    iso
}

/// Writes the blocks of the metadata partition from sector `base` on.
fn write_metadata(iso: &mut Iso, base: usize) {
    iso.write(base + 1, &fsd(1, 2));
    let fids = [fid(0x0A, "", 2, 1), fid(0x00, "FILE.BIN", 4, 1)];
    iso.write_directory(base + 2, 2, &fids);
    iso.write(base + 4, &fe(261, 5, 1, 64, &lad(0, 64, 20, 0)));
}

/// An image with a metadata partition that has no mirror.
pub(super) fn metadata_iso() -> Vec<u8> {
    metadata_volume(330, "VOLMETA", 0).bytes
}

/// An image with a mirror of the metadata partition at sector 340.
pub(super) fn mirrored_metadata_iso() -> Vec<u8> {
    let mut iso = metadata_volume(360, "VOLMIR", 0);
    iso.write(303, &fe(261, 251, 0, 6 * 2048, &sad(0, 6 * 2048, 40)));
    write_metadata(&mut iso, 340);
    iso.bytes
}

/// An image whose physical partition has number 5 but reference number 0, and
/// whose metadata file continues its extent list in block 4.
pub(super) fn metadata_iso_with_nonzero_partition_number() -> Vec<u8> {
    let mut iso = metadata_volume(330, "VOLNS", 5);
    let extents = [sad(0, 3 * 2048, 10), sad(3, 2048, 4)].concat();
    iso.write(302, &fe(261, 250, 0, 6 * 2048, &extents));
    iso.write(304, &aed(&[sad(0, 3 * 2048, 13), sad(0, 0, 0)].concat()));
    iso.bytes
}

/// An image in memory. Reads that touch the range `bad` fail.
#[derive(Debug, Clone)]
pub(super) struct FaultyIso {
    pub(super) data: Arc<[u8]>,
    pub(super) bad: Range<u64>,
}

impl FaultyIso {
    pub(super) fn boxed(bytes: Vec<u8>, bad: Range<u64>) -> Box<dyn IsoReader> {
        Box::new(Self {
            data: bytes.into(),
            bad,
        })
    }
}

impl IsoReader for FaultyIso {
    fn open(&self) -> io::Result<Box<dyn ReadSeek + Send>> {
        Ok(Box::new(FaultyReader {
            data: Cursor::new(Arc::clone(&self.data)),
            bad: self.bad.clone(),
        }))
    }
}

struct FaultyReader {
    data: Cursor<Arc<[u8]>>,
    bad: Range<u64>,
}

impl Read for FaultyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = self.data.position();
        if start < self.bad.end && start + buf.len() as u64 > self.bad.start {
            return Err(io::Error::other("injected bad sector"));
        }
        self.data.read(buf)
    }
}

impl Seek for FaultyReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.data.seek(target)
    }
}

/// A reader of which every read, or already every seek, fails.
pub(super) struct FailIo {
    pub(super) fail_seek: bool,
}

impl Read for FailIo {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("read failed"))
    }
}

impl Seek for FailIo {
    fn seek(&mut self, _target: SeekFrom) -> io::Result<u64> {
        if self.fail_seek {
            Err(io::Error::other("seek failed"))
        } else {
            Ok(0)
        }
    }
}
