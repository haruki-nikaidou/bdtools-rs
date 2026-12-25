use std::io::Cursor;

use super::super::reader::Copy;
use super::super::testing::{
    FailIo, Iso, SECTOR, avdp, dir_data, fe, fid, fsd, lad, lvd, pd, phys_map, physical_iso, put,
    sad, simple_lvd,
};
use super::*;

const BLOCK: u64 = SECTOR as u64;

/// Counts the directories and the files of the tree of an image.
fn count(image: &[u8], limits: Limits) -> (usize, usize) {
    let tree = read_tree(image, limits);
    let files = tree
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::File(_)))
        .count();
    (tree.nodes.len() - files, files)
}

fn read_tree(image: &[u8], limits: Limits) -> Tree {
    let mut image = Cursor::new(image);
    Tree::read(&mut Volume::open(&mut image, limits).unwrap()).unwrap()
}

#[test]
fn an_anchor_of_unknown_place_keeps_the_first_error() {
    let error = find_anchor(&mut FailIo { fail_seek: true }).unwrap_err();
    assert_eq!(error.to_string(), "io error: seek failed");
}

#[test]
fn the_file_set_is_searched_up_to_the_limit() {
    let mut iso = Iso::new(280);
    iso.write(256, &avdp(257, 2 * 2048));
    iso.write(257, &pd(0, 260));
    let file_set = lad(0, 8 * 2048, 1, 0);
    iso.write(258, &lvd("X", 2048, &file_set, &[phys_map(0)]));
    iso.write(263, &fsd(0, 5));
    let open = |max_file_set_blocks| {
        let limits = Limits {
            max_file_set_blocks,
            ..Limits::DEFAULT
        };
        let mut image = Cursor::new(&iso.bytes);
        Volume::open(&mut image, limits).map(|volume| volume.root)
    };
    assert!(open(2).is_err());
    let expected = LbAddr {
        partition: 0,
        block: 5,
    };
    assert_eq!(open(3).unwrap(), expected);
}

#[test]
fn the_tree_stops_at_the_node_limit() {
    let limits = Limits {
        max_nodes: 1,
        ..Limits::DEFAULT
    };
    assert_eq!(count(&physical_iso(), limits), (1, 0));
}

#[test]
fn a_directory_limit_of_zero_leaves_the_root_empty() {
    let limits = Limits {
        max_dir_bytes: 0,
        ..Limits::DEFAULT
    };
    assert_eq!(count(&physical_iso(), limits), (1, 0));
}

/// An image with `depth` directories inside each other below the root and a file
/// in the innermost.
fn deep_iso(depth: usize) -> Vec<u8> {
    let mut iso = Iso::new(270 + depth);
    iso.write(256, &avdp(257, 2 * 2048));
    iso.write(257, &pd(0, 260));
    iso.write(258, &simple_lvd("DEEP"));
    iso.write(261, &fsd(0, 2));
    for level in 0..=depth {
        let block = 2 + level as u32;
        let child = if level < depth {
            fid(0x02, "D", block + 1, 0)
        } else {
            fid(0x00, "leaf.bin", block + 1, 0)
        };
        let fids = dir_data(&[fid(0x0A, "", block, 0), child]);
        iso.write(262 + level, &fe(266, 4, 3, fids.len() as u64, &fids));
    }
    iso.write(263 + depth, &fe(261, 5, 3, 1, b"x"));
    iso.bytes
}

#[test]
fn directories_below_the_depth_limit_are_left_out() {
    let limit = |max_depth| Limits {
        max_depth,
        ..Limits::DEFAULT
    };
    let at_limit = read_tree(&deep_iso(4), limit(4));
    assert!(at_limit.file(&["D", "D", "D", "D", "leaf.bin"]).is_some());
    let past_limit = read_tree(&deep_iso(5), limit(4));
    assert!(past_limit.directory(&["D"; 4]).is_some());
    assert!(past_limit.directory(&["D"; 5]).is_none());
    assert_eq!(count(&deep_iso(5), limit(4)), (5, 0));
    assert_eq!(count(&deep_iso(64), limit(3)), (4, 0));
    assert_eq!(count(&deep_iso(6), Limits::DEFAULT), (7, 1));
}

/// Eight blocks of a partition that starts at sector 0, with the given ones set.
fn with_blocks<T>(data: &[(usize, Vec<u8>)], test: impl FnOnce(&mut BlockReader<'_>) -> T) -> T {
    let mut image = vec![0; 8 * SECTOR];
    for (block, data) in data {
        put(&mut image, block * SECTOR, data);
    }
    test(&mut BlockReader {
        image: &mut Cursor::new(image),
        block_size: BLOCK,
        partitions: Vec::new(),
        limits: Limits::DEFAULT,
    })
}

#[test]
fn what_is_no_directory_is_empty_and_what_fails_to_read_is_an_error() {
    let fids = dir_data(&[fid(0x0A, "", 3, 0), fid(0x00, "f", 4, 0)]);
    let data = [
        (0, fe(261, 5, 3, 4, b"file")),
        (1, vec![0xFF; SECTOR]),
        (2, fe(261, 4, 0, 100, &sad(3, 16, 9000))),
        (3, fe(261, 4, 3, fids.len() as u64, &fids)),
        (4, fe(261, 5, 0, 100, &sad(3, 16, 9000))),
    ];
    with_blocks(&data, |blocks| {
        blocks.partitions.push(Partition::Physical { start: 0 });
        let mut read = |partition, block| read_directory(blocks, LbAddr { partition, block });
        assert!(read(9, 0).unwrap().is_empty(), "no such partition");
        assert!(read(0, 0).unwrap().is_empty(), "a file");
        assert!(read(0, 1).unwrap().is_empty(), "no file entry");
        assert!(read(0, 9000).is_err(), "outside the image");
        assert!(read(0, 2).is_err(), "directory data fails");
        assert!(read(0, 3).is_err(), "extents of a child fail");
    });
}

/// The start blocks of the main and mirror extents that a metadata partition of
/// physical partition 0 gets from the file entries in blocks 2 and 3.
fn metadata_blocks(main: Vec<u8>, mirror: Vec<u8>) -> Option<(Vec<u32>, Vec<u32>)> {
    let metadata = MetadataMap {
        partition_number: 0,
        main_file: 2,
        mirror_file: 3,
    };
    let maps = [PartitionMap::Physical(0), PartitionMap::Metadata(metadata)];
    let starts = BTreeMap::from([(0, 0)]);
    with_blocks(&[(2, main), (3, mirror)], |blocks| {
        map_partitions(blocks, &maps, &starts).ok()?;
        let block_list = |copy| {
            let sector = |block| {
                let runs = blocks.locate(copy, 1, block, BLOCK)?;
                Some((runs[0].source? / BLOCK) as u32)
            };
            (0..8).map_while(sector).collect()
        };
        Some((block_list(Copy::Main), block_list(Copy::Mirror)))
    })
}

#[test]
fn metadata_files_must_have_their_type_and_extents() {
    let file = |file_type, block| fe(261, file_type, 0, 2048, &sad(0, 2048, block));
    let usable = metadata_blocks(file(250, 10), file(251, 40));
    assert_eq!(usable, Some((vec![10], vec![40])));

    let mirror_only = Some((vec![40], vec![]));
    assert_eq!(metadata_blocks(file(5, 10), file(251, 40)), mirror_only);
    let without_extents = fe(261, 250, 0, 2048, &[]);
    assert_eq!(metadata_blocks(without_extents, file(251, 40)), mirror_only);
    let embedded = fe(261, 250, 3, 4, &[1, 2, 3, 4]);
    assert_eq!(metadata_blocks(embedded, file(251, 40)), mirror_only);

    let main_only = Some((vec![10], vec![]));
    assert_eq!(metadata_blocks(file(250, 10), file(5, 40)), main_only);

    let bad_continuation = fe(261, 250, 0, 100, &sad(3, 16, 9000));
    assert_eq!(metadata_blocks(bad_continuation, vec![]), None);
}

#[test]
fn a_metadata_partition_needs_its_physical_partition() {
    let metadata = |partition_number, main_file| {
        PartitionMap::Metadata(MetadataMap {
            partition_number,
            main_file,
            mirror_file: 3,
        })
    };
    let file = fe(261, 250, 0, 2048, &sad(0, 2048, 10));
    let is_mapped = |maps: &[PartitionMap]| {
        let starts = BTreeMap::from([(0, 0)]);
        with_blocks(&[(2, file.clone())], |blocks| {
            map_partitions(blocks, maps, &starts).is_ok()
        })
    };
    assert!(is_mapped(&[PartitionMap::Physical(0), metadata(0, 2)]));
    assert!(!is_mapped(&[metadata(7, 2)]), "no such partition");
    assert!(!is_mapped(&[metadata(0, 2)]), "no map of the partition");
    let unreadable = [PartitionMap::Physical(0), metadata(0, 9000)];
    assert!(!is_mapped(&unreadable), "file entry outside the image");
}
