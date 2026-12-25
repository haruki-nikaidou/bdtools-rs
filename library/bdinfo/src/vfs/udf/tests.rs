use std::io::{Read, SeekFrom};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use super::testing::*;
use super::*;
use crate::disc::testing::aligned_unit;
use crate::error::ScanStage;
use crate::scan::{ScanMode, ScanObservers, ScanOptions, open_fs};

fn open(image: Vec<u8>) -> Result<IsoFs, BdError> {
    IsoFs::open_reader(FaultyIso::boxed(image, 0..0))
}

fn open_with_fault(image: Vec<u8>, bad: Range<u64>) -> Result<IsoFs, BdError> {
    IsoFs::open_reader(FaultyIso::boxed(image, bad))
}

fn sector(number: u64) -> Range<u64> {
    number * 2048..(number + 1) * 2048
}

/// The names in a directory, a `/` behind those of directories.
fn names(disc: &IsoFs, dir: &[&str]) -> Vec<String> {
    let entries = disc.list(dir).unwrap();
    entries
        .into_iter()
        .map(|entry| entry.name + if entry.is_dir { "/" } else { "" })
        .collect()
}

fn read(disc: &IsoFs, path: &[&str]) -> Vec<u8> {
    let mut data = Vec::new();
    disc.open(path).unwrap().read_to_end(&mut data).unwrap();
    data
}

fn assert_no_structure(image: Vec<u8>) {
    let error = open(image).unwrap_err();
    assert_eq!(error.to_string(), "unable to locate BD structure");
}

fn assert_io_error(image: Vec<u8>) {
    let error = open(image).unwrap_err();
    assert!(error.to_string().starts_with("io error"), "{error}");
}

#[test]
fn lists_the_tree_in_disc_order() {
    let disc = open(physical_iso()).unwrap();
    assert_eq!(disc.volume_label(), "VOLPHYS");
    // `gone` is deleted and `dup` is the file entry of `data.bin` again.
    assert_eq!(
        names(&disc, &[]),
        ["SUB/", "data.bin", "tiny.txt", "hide.x", "sparse.bin"]
    );
    let sizes: Vec<_> = disc.list(&[]).unwrap().iter().map(|e| e.size).collect();
    assert_eq!(sizes, [0, 2148, 5, 10, 16]);
    assert_eq!(names(&disc, &["sub"]), ["leaf.txt"]);
    assert!(names(&disc, &["nope"]).is_empty());
    assert!(names(&disc, &["data.bin"]).is_empty());
}

#[test]
fn reads_multi_extent_embedded_and_sparse_files() {
    let disc = open(physical_iso()).unwrap();
    let data = read(&disc, &["DATA.BIN"]);
    assert_eq!(data, [[0xAB; 2048].as_slice(), &[0xCD; 100]].concat());
    assert_eq!(read(&disc, &["tiny.txt"]), b"hello");
    assert_eq!(read(&disc, &["hide.x"]), b"0123456789");
    assert_eq!(read(&disc, &["sparse.bin"]), [0; 16]);
    assert_eq!(read(&disc, &["SUB", "leaf.txt"]), b"leaf");
    for path in [&["SUB"][..], &["nope"], &["nope", "leaf.txt"], &[]] {
        let error = disc.open(path).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}

#[test]
fn an_embedded_file_has_its_declared_size() {
    for (length, stored, expected) in [
        (8, "hi", "hi\0\0\0\0\0\0"),
        (3, "abcde", "abc"),
        (5, "hello", "hello"),
    ] {
        let fids = [fid(0x0A, "", 2, 0), fid(0x00, "F", 4, 0)];
        let mut iso = iso_with_root(265, "VOLEMB", &fids);
        iso.write(264, &fe(261, 5, 3, length, stored.as_bytes()));
        let disc = open(iso.bytes).unwrap();
        assert_eq!(disc.list(&[]).unwrap()[0].size, length);
        assert_eq!(read(&disc, &["F"]), expected.as_bytes());
    }
}

#[test]
fn a_file_may_be_far_larger_than_the_image() {
    const MAX_EXTENT: u32 = 0x3FFF_FFFF;
    let fids = [fid(0x0A, "", 2, 0), fid(0x00, "00000.MPLS", 6, 0)];
    let mut iso = iso_with_root(300, "HOSTILE", &fids);
    let declared = u64::from(MAX_EXTENT) * 2;
    let extents = [sad(1, MAX_EXTENT, 99), sad(1, MAX_EXTENT, 99)].concat();
    iso.write(266, &fe(261, 5, 0, declared, &extents));
    let disc = open(iso.bytes).unwrap();
    assert_eq!(disc.list(&[]).unwrap()[0].size, declared);
    let mut reader = disc.open(&["00000.MPLS"]).unwrap();
    let mut data = vec![0xAA; 4096];
    reader.read_exact(&mut data).unwrap();
    assert_eq!(data, [0; 4096]);
    reader.seek(SeekFrom::End(-1)).unwrap();
    assert_eq!(reader.read(&mut data).unwrap(), 1);
}

#[test]
fn a_metadata_partition_is_read_through_its_file() {
    for (image, label) in [
        (metadata_iso(), "VOLMETA"),
        (mirrored_metadata_iso(), "VOLMIR"),
        (metadata_iso_with_nonzero_partition_number(), "VOLNS"),
    ] {
        let disc = open(image).unwrap();
        assert_eq!(disc.volume_label(), label);
        assert_eq!(names(&disc, &[]), ["FILE.BIN"]);
        assert_eq!(read(&disc, &["FILE.BIN"]), PAYLOAD);
    }
}

#[test]
fn the_metadata_mirror_replaces_every_unreadable_sector() {
    // The main metadata file, the file set, the root directory, its data and the
    // file entry of the file.
    for bad in [302, 311, 312, 313, 314] {
        let disc = open_with_fault(mirrored_metadata_iso(), sector(bad)).unwrap();
        assert_eq!(disc.volume_label(), "VOLMIR", "sector {bad}");
        assert_eq!(names(&disc, &[]), ["FILE.BIN"], "sector {bad}");
        assert_eq!(read(&disc, &["FILE.BIN"]), PAYLOAD, "sector {bad}");
        assert!(disc.take_errors().is_empty());
    }
}

#[test]
fn the_metadata_mirror_replaces_a_broken_main_file() {
    let mut image = mirrored_metadata_iso();
    image[302 * SECTOR..303 * SECTOR].fill(0xFF);
    let disc = open(image).unwrap();
    assert_eq!(disc.volume_label(), "VOLMIR");
    assert_eq!(names(&disc, &[]), ["FILE.BIN"]);
}

#[test]
fn unreadable_metadata_without_another_copy_is_an_error() {
    assert!(open_with_fault(metadata_iso(), sector(313)).is_err());
    let mut image = mirrored_metadata_iso();
    let same_blocks = fe(261, 251, 0, 6 * 2048, &sad(0, 6 * 2048, 10));
    put(&mut image, 303 * SECTOR, &same_blocks);
    assert!(open_with_fault(image, sector(313)).is_err());
}

#[test]
fn an_image_can_be_opened_from_a_file() {
    let path = std::env::temp_dir().join(format!("bdinfo-udf-{}.iso", std::process::id()));
    std::fs::write(&path, physical_iso()).unwrap();
    let disc = IsoFs::open(&path);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(disc.unwrap().volume_label(), "VOLPHYS");
    assert!(matches!(IsoFs::open(&path), Err(BdError::Io(_))));
}

#[test]
fn the_label_can_be_read_alone() {
    // The root directory is unreadable, which only matters for the files.
    let image = FaultyIso::boxed(physical_iso(), sector(262));
    assert_eq!(read_label(&*image).unwrap(), "VOLPHYS");
    let empty = FaultyIso::boxed(vec![0; 300 * SECTOR], 0..0);
    assert!(read_label(&*empty).is_err());
}

#[test]
fn an_image_without_a_volume_is_rejected() {
    assert_io_error(vec![0; 16]);
    assert_no_structure(vec![0; 258 * SECTOR]);
}

#[test]
fn the_anchor_may_be_at_the_end_of_the_image() {
    for anchor in [299, 43] {
        let mut image = physical_iso();
        image[256 * SECTOR..257 * SECTOR].fill(0);
        put(&mut image, anchor * SECTOR, &avdp(257, 3 * 2048));
        let disc = open(image).unwrap();
        assert_eq!(disc.volume_label(), "VOLPHYS");
        assert!(names(&disc, &[]).contains(&"data.bin".to_owned()));
    }
}

/// An image with an empty root directory, to which the caller adds the anchor and
/// the volume descriptors. The partition must start at sector 260.
fn image_with(sectors: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut iso = Iso::new(300);
    iso.write(261, &fsd(0, 2));
    iso.write(262, &fe(261, 4, 3, 0, &[]));
    for (sector, data) in sectors {
        iso.write(*sector, data);
    }
    iso.bytes
}

fn label_with(sectors: &[(usize, Vec<u8>)]) -> String {
    let disc = open(image_with(sectors)).unwrap();
    assert!(names(&disc, &[]).is_empty());
    disc.volume_label()
}

#[test]
fn the_sequence_continues_through_a_pointer() {
    let label = label_with(&[
        (256, avdp(257, 2048)),
        (257, vdp(280, 2 * 2048)),
        (280, pd(0, 260)),
        (281, simple_lvd("VOLVDP")),
    ]);
    assert_eq!(label, "VOLVDP");
}

#[test]
fn a_pointer_to_itself_ends() {
    assert_no_structure(image_with(&[(256, avdp(257, 2048)), (257, vdp(257, 2048))]));
}

#[test]
fn a_terminating_descriptor_ends_the_sequence() {
    let label = label_with(&[
        (256, avdp(257, 4 * 2048)),
        (257, pd(0, 260)),
        (258, simple_lvd("VOLTERM")),
        (259, term()),
        (260, simple_lvd("VOLDEAD")),
    ]);
    assert_eq!(label, "VOLTERM");
}

#[test]
fn the_reserve_sequence_replaces_an_unusable_main_one() {
    // Empty sectors, sectors outside the image and one without a partition.
    for (main, len) in [(40, 2 * 2048), (9000, 2 * 2048), (280, 2048)] {
        let label = label_with(&[
            (256, avdp_full(main, len, 257, 2 * 2048)),
            (257, pd(0, 260)),
            (258, simple_lvd("VOLRES")),
            (280, simple_lvd("VOLMAIN")),
        ]);
        assert_eq!(label, "VOLRES", "main sequence at {main}");
    }
}

#[test]
fn a_usable_main_sequence_is_preferred() {
    let label = label_with(&[
        (256, avdp_full(257, 2 * 2048, 270, 2 * 2048)),
        (257, pd(0, 260)),
        (258, simple_lvd("VOLMAIN")),
        (270, pd(0, 260)),
        (271, simple_lvd("VOLSPARE")),
    ]);
    assert_eq!(label, "VOLMAIN");
}

#[test]
fn the_failure_of_the_main_sequence_is_reported() {
    for reserve in [40, 9500] {
        let anchor = avdp_full(9000, 2 * 2048, reserve, 2 * 2048);
        assert_io_error(image_with(&[(256, anchor)]));
    }
}

/// The two orders of a pair.
fn both_orders<T: Clone>(first: T, second: T) -> [[T; 2]; 2] {
    [[first.clone(), second.clone()], [second, first]]
}

#[test]
fn the_highest_sequence_number_prevails() {
    let high = with_vdsn(simple_lvd("VOLHI"), 2);
    let low = with_vdsn(simple_lvd("VOLLO"), 1);
    for [first, second] in both_orders(high, low) {
        let label = label_with(&[
            (256, avdp(257, 3 * 2048)),
            (257, pd(0, 260)),
            (258, first),
            (259, second),
        ]);
        assert_eq!(label, "VOLHI");
    }
    // The file set is only found with the partition at 260.
    let high = with_vdsn(pd(0, 260), 2);
    let low = with_vdsn(pd(0, 290), 1);
    for [first, second] in both_orders(high, low) {
        let label = label_with(&[
            (256, avdp(257, 3 * 2048)),
            (257, first),
            (258, second),
            (259, simple_lvd("VOLPD")),
        ]);
        assert_eq!(label, "VOLPD");
    }
    for [first, second] in both_orders(with_vdsn(pvd("PVDHI"), 2), with_vdsn(pvd("PVDLO"), 1)) {
        let label = label_with(&[
            (256, avdp(257, 4 * 2048)),
            (257, pd(0, 260)),
            (258, first),
            (259, second),
            (260, simple_lvd("")),
        ]);
        assert_eq!(label, "PVDHI");
    }
}

#[test]
fn of_equal_sequence_numbers_the_last_prevails() {
    let label = label_with(&[
        (256, avdp(257, 4 * 2048)),
        (257, pd(0, 290)),
        (258, pd(0, 260)),
        (259, simple_lvd("VOLOLD")),
        (260, simple_lvd("VOLNEW")),
    ]);
    assert_eq!(label, "VOLNEW");
    let label = label_with(&[
        (256, avdp(257, 4 * 2048)),
        (257, pd(0, 260)),
        (258, pvd("PVDOLD")),
        (259, pvd("PVDNEW")),
        (260, simple_lvd("")),
    ]);
    assert_eq!(label, "PVDNEW");
}

#[test]
fn the_primary_volume_names_an_unnamed_logical_volume() {
    for (primary, logical, expected) in [
        (pvd("PVDLBL"), "", "PVDLBL"),
        (pvd("PVDLBL"), "LVDLBL", "LVDLBL"),
        (vec![], "", ""),
    ] {
        let label = label_with(&[
            (256, avdp(257, 3 * 2048)),
            (257, pd(0, 260)),
            (258, primary),
            (259, simple_lvd(logical)),
        ]);
        assert_eq!(label, expected);
    }
}

#[test]
fn a_volume_that_leads_nowhere_is_rejected() {
    let volume = |block_size, file_set: &[u8], map| {
        image_with(&[
            (256, avdp(257, 2 * 2048)),
            (257, pd(0, 260)),
            (258, lvd("X", block_size, file_set, &[map])),
        ])
    };
    let file_set = lad(0, 0x800, 1, 0);
    assert!(open(volume(2048, &file_set, phys_map(0))).is_ok());
    assert_no_structure(volume(0, &file_set, phys_map(0)));
    assert_no_structure(volume(2048, &file_set, phys_map(7)));
    assert_no_structure(volume(2048, &lad(0, 0x800, 3, 0), phys_map(0)));
    assert_no_structure(volume(2048, &lad(0, 0x800, 1, 5), phys_map(0)));
    assert_no_structure(volume(2048, &file_set, meta_map(0, 2, 3)));
    assert_io_error(volume(2048, &lad(0, 0x800, 9000, 0), phys_map(0)));
    // Without a logical volume, and with a sequence longer than the image.
    assert_no_structure(image_with(&[(256, avdp(257, 2048)), (257, pd(0, 1))]));
    assert_io_error(image_with(&[(256, avdp(257, 50 * 2048)), (257, pd(0, 1))]));
}

#[test]
fn the_block_size_is_limited() {
    let image = |block_size: u32| {
        let mut bytes = vec![0; 262 * SECTOR];
        put(&mut bytes, 256 * SECTOR, &avdp(257, 2 * 2048));
        put(&mut bytes, 257 * SECTOR, &pd(0, 2));
        let volume = lvd("CAPBS", block_size, &lad(0, 0x800, 1, 0), &[phys_map(0)]);
        put(&mut bytes, 258 * SECTOR, &volume);
        put(&mut bytes, 3 * block_size as usize, &fsd(0, 2));
        put(&mut bytes, 4 * block_size as usize, &fe(261, 4, 3, 0, &[]));
        bytes
    };
    assert_eq!(open(image(32 << 10)).unwrap().volume_label(), "CAPBS");
    assert_no_structure(image(64 << 10));
}

/// An image whose file set descriptor may be in one of the blocks from 1 on, which
/// `len` bytes are reserved for. The root directory is block 5.
fn image_with_file_set(len: u32, sectors: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let volume = lvd("VOLFSD", 2048, &lad(0, len, 1, 0), &[phys_map(0)]);
    let fids = dir_data(&[fid(0x0A, "", 5, 0), fid(0x00, "FILE.BIN", 6, 0)]);
    let mut iso = Iso::new(300);
    iso.write(256, &avdp(257, 2 * 2048));
    iso.write(257, &pd(0, 260));
    iso.write(258, &volume);
    iso.write(265, &fe(266, 4, 3, fids.len() as u64, &fids));
    iso.write(266, &fe(261, 5, 3, 5, b"hello"));
    for (sector, data) in sectors {
        iso.write(*sector, data);
    }
    iso.bytes
}

#[test]
fn the_file_set_is_searched_in_its_extent() {
    for (len, sector) in [(8 * 2048, 263), (0, 261)] {
        let disc = open(image_with_file_set(len, &[(sector, fsd(0, 5))])).unwrap();
        assert_eq!(disc.volume_label(), "VOLFSD");
        assert_eq!(names(&disc, &[]), ["FILE.BIN"]);
    }
    let terminated = [(261, term()), (263, fsd(0, 5))];
    assert_no_structure(image_with_file_set(8 * 2048, &terminated));
}

#[test]
fn entries_that_lead_nowhere_are_left_out() {
    let mut chained = fe(261, 5, 3, 2, b"no");
    put(&mut chained, 20, &4096_u16.to_le_bytes());
    let fids = [
        fid(0x0A, "", 2, 0),
        fid(0x00, "outside.txt", 9000, 0),
        fid(0x00, "no-partition.txt", 0, 9),
        fid(0x00, "chained.txt", 5, 0),
        fid(0x00, "junk", 6, 0),
        fid(0x00, "ok.txt", 4, 0),
    ];
    let mut iso = iso_with_root(280, "X", &fids);
    iso.write(264, &fe(261, 5, 3, 2, b"ok"));
    iso.write(265, &chained);
    iso.write(266, &[0xFF; SECTOR]);
    assert_eq!(names(&open(iso.bytes).unwrap(), &[]), ["ok.txt"]);
}

#[test]
fn a_root_directory_of_unsupported_strategy_is_empty() {
    let mut iso = iso_with_root(280, "X", &[]);
    let mut root = fe(261, 4, 3, 0, &[]);
    put(&mut root, 20, &4096_u16.to_le_bytes());
    iso.write(262, &root);
    assert!(names(&open(iso.bytes).unwrap(), &[]).is_empty());
}

#[test]
fn an_unreadable_root_directory_is_an_error() {
    let mut iso = iso_with_root(270, "X", &[]);
    iso.write(262, &fe(261, 4, 0, 100, &sad(3, 16, 9000)));
    assert_io_error(iso.bytes);
}

#[test]
fn an_unreadable_sector_reads_as_zeros_and_is_recorded_once() {
    let disc = open_with_fault(physical_iso(), sector(280)).unwrap();
    let data = read(&disc, &["DATA.bin"]);
    assert_eq!(data, [[0; 2048].as_slice(), &[0xCD; 100]].concat());
    let errors = disc.take_errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].stage, ScanStage::SectorRead);
    assert_eq!(errors[0].file, "data.bin @ byte 0");
    assert_eq!(
        errors[0].to_string(),
        "sector data.bin @ byte 0: io error: injected bad sector"
    );
    assert!(disc.take_errors().is_empty());

    assert_eq!(read(&disc, &["hide.x"]), b"0123456789");
    assert!(disc.take_errors().is_empty());
}

#[test]
fn every_handle_records_its_first_failure() {
    let disc = open_with_fault(physical_iso(), sector(280)).unwrap();
    let mut reader = disc.open(&["data.bin"]).unwrap();
    let mut data = [0xFF; 16];
    assert_eq!(reader.read(&mut data).unwrap(), 16);
    assert_eq!(data, [0; 16]);
    assert_eq!(reader.read(&mut data).unwrap(), 16);
    let mut second = disc.open(&["data.bin"]).unwrap();
    second.seek(SeekFrom::Start(100)).unwrap();
    assert_eq!(second.read(&mut data).unwrap(), 16);
    let files: Vec<_> = disc.take_errors().into_iter().map(|e| e.file).collect();
    assert_eq!(files, ["data.bin @ byte 0", "data.bin @ byte 100"]);
}

/// An image that can be opened once.
#[derive(Debug)]
struct OpenOnce {
    image: Box<dyn IsoReader>,
    is_used: AtomicBool,
}

impl IsoReader for OpenOnce {
    fn open(&self) -> io::Result<Box<dyn ReadSeek + Send>> {
        if self.is_used.swap(true, Ordering::Relaxed) {
            return Err(io::Error::other("no more opens"));
        }
        self.image.open()
    }
}

#[test]
fn a_file_cannot_be_opened_when_the_image_is_gone() {
    let disc = IsoFs::open_reader(Box::new(OpenOnce {
        image: FaultyIso::boxed(physical_iso(), 0..0),
        is_used: AtomicBool::new(false),
    }))
    .unwrap();
    let error = disc.open(&["data.bin"]).err().unwrap();
    assert_eq!(error.to_string(), "no more opens");
    assert_eq!(read(&disc, &["tiny.txt"]), b"hello");
}

/// An image of a disc with an AACS key file and the stream file `stream`.
fn aacs_iso(stream: &[u8]) -> Vec<u8> {
    let root = [
        fid(0x0A, "", 2, 0),
        fid(0x02, "BDMV", 4, 0),
        fid(0x02, "AACS", 5, 0),
    ];
    let mut iso = iso_with_root(300, "BDVOL", &root);
    let mut write_dir = |block: u32, children: &[(u8, &str, u32)]| {
        let mut fids = vec![fid(0x0A, "", block, 0)];
        fids.extend(
            children
                .iter()
                .map(|&(kind, name, at)| fid(kind, name, at, 0)),
        );
        let data = dir_data(&fids);
        let entry = fe(261, 4, 3, data.len() as u64, &data);
        iso.write(260 + block as usize, &entry);
    };
    write_dir(
        4,
        &[
            (0x02, "CLIPINF", 6),
            (0x02, "PLAYLIST", 7),
            (0x02, "STREAM", 8),
        ],
    );
    write_dir(5, &[(0x00, "Unit_Key_RO.inf", 9)]);
    write_dir(6, &[]);
    write_dir(7, &[]);
    write_dir(8, &[(0x00, "00000.m2ts", 10)]);
    iso.write(269, &fe(261, 5, 3, 0, b""));
    let len = stream.len();
    let entry = fe(261, 5, 0, len as u64, &sad(0, len as u32, 20));
    iso.write(270, &entry);
    iso.write(280, stream);
    iso.bytes
}

#[test]
fn encryption_is_found_in_an_image() {
    let is_encrypted = |unit: Vec<u8>| {
        let disc = open(aacs_iso(&unit.repeat(2))).unwrap();
        let observers = ScanObservers::none();
        let options = ScanOptions::default();
        let report = open_fs(&disc, ScanMode::Metadata, options, None, observers).unwrap();
        assert!(report.errors.is_empty());
        report.disc.is_aacs_encrypted
    };
    assert!(is_encrypted(aligned_unit(&[0])));
    // A decrypted copy that still has the key file.
    let all: Vec<usize> = (0..32).collect();
    assert!(!is_encrypted(aligned_unit(&all)));
}
