use std::io::Cursor;

use super::super::testing::{FailIo, SECTOR, aed, fe, fix_tag, lad, put, sad};
use super::*;

const BLOCK: u64 = SECTOR as u64;

fn recorded(partition: Option<u16>, block: u32, length: u32) -> Extent {
    Extent {
        partition,
        block,
        length,
        kind: ExtentKind::Recorded,
    }
}

fn run(source: u64, len: u64) -> Run {
    Run {
        source: Some(source),
        len,
    }
}

fn metadata(start: u64, main: Vec<Extent>, mirror: Vec<Extent>) -> Partition {
    Partition::Metadata {
        start,
        main,
        mirror,
    }
}

/// Calls `test` with a reader of `image` that has 2048-byte blocks.
fn with_blocks<T>(
    image: Vec<u8>,
    partitions: Vec<Partition>,
    limits: Limits,
    test: impl FnOnce(&mut BlockReader<'_>) -> T,
) -> T {
    let mut image = Cursor::new(image);
    test(&mut BlockReader {
        image: &mut image,
        block_size: BLOCK,
        partitions,
        limits,
    })
}

/// Eight blocks with the given ones set.
fn flat_image(blocks: &[(usize, &[u8])]) -> Vec<u8> {
    let mut image = vec![0; 8 * SECTOR];
    for (block, data) in blocks {
        put(&mut image, block * SECTOR, data);
    }
    image
}

fn flat() -> Vec<Partition> {
    vec![Partition::Physical { start: 0 }]
}

/// The first blocks of all extents of a file with the short descriptors `ads`.
fn extent_blocks(image: Vec<u8>, ads: &[u8], limits: Limits) -> Result<Vec<u32>, BdError> {
    let entry = FileEntry::parse(&fe(261, 5, 0, 9000, ads)).unwrap();
    let extents = with_blocks(image, flat(), limits, |blocks| blocks.extents_of(&entry, 0))?;
    Ok(extents.iter().map(|extent| extent.block).collect())
}

#[test]
fn physical_and_metadata_blocks_are_located() {
    let main = vec![recorded(None, 0, 4 * 2048)];
    let partitions = vec![
        Partition::Physical { start: 100 },
        metadata(200, main, Vec::new()),
    ];
    with_blocks(Vec::new(), partitions, Limits::DEFAULT, |blocks| {
        let main = |partition, block| blocks.locate(Copy::Main, partition, block, BLOCK);
        assert_eq!(main(0, 5), Some(vec![run(105 * BLOCK, BLOCK)]));
        assert_eq!(main(1, 2), Some(vec![run(202 * BLOCK, BLOCK)]));
        assert_eq!(main(9, 0), None);
        let mirror = |partition, block| blocks.locate(Copy::Mirror, partition, block, BLOCK);
        assert_eq!(mirror(0, 5), None);
        assert_eq!(mirror(1, 2), None);
        assert_eq!(mirror(9, 0), None);
    });
}

#[test]
fn extents_are_located_by_kind() {
    let partitions = vec![
        Partition::Physical { start: 100 },
        metadata(200, vec![recorded(None, 0, 4 * 2048)], Vec::new()),
    ];
    with_blocks(Vec::new(), partitions, Limits::DEFAULT, |blocks| {
        let runs = |owner, extent| blocks.extent_runs(Copy::Main, owner, extent);
        let of_kind = |kind, length| Extent {
            kind,
            ..recorded(None, 5, length)
        };
        assert_eq!(
            runs(0, recorded(None, 5, 2048)),
            Some(vec![run(105 * BLOCK, 2048)])
        );
        for kind in [ExtentKind::Allocated, ExtentKind::Unallocated] {
            let zeros = Run {
                source: None,
                len: 32,
            };
            assert_eq!(runs(0, of_kind(kind, 32)), Some(vec![zeros]));
        }
        assert_eq!(
            runs(0, of_kind(ExtentKind::Continuation, 16)),
            Some(vec![run(105 * BLOCK, 16)])
        );
        assert_eq!(runs(0, recorded(Some(9), 1, 16)), None);
        assert_eq!(
            runs(1, recorded(None, 1, 2048)),
            Some(vec![run(201 * BLOCK, 2048)])
        );
    });
}

#[test]
fn only_recorded_metadata_has_a_mirror() {
    let partitions = vec![
        Partition::Physical { start: 100 },
        metadata(200, Vec::new(), vec![recorded(None, 7, 4 * 2048)]),
    ];
    with_blocks(Vec::new(), partitions, Limits::DEFAULT, |blocks| {
        let runs = |extent| blocks.extent_runs(Copy::Mirror, 0, extent);
        assert_eq!(
            runs(recorded(Some(1), 1, 2048)),
            Some(vec![run(208 * BLOCK, BLOCK)])
        );
        for kind in [ExtentKind::Allocated, ExtentKind::Unallocated] {
            let sparse = Extent {
                kind,
                ..recorded(Some(1), 1, 16)
            };
            assert_eq!(runs(sparse), None);
        }
        assert_eq!(runs(recorded(Some(0), 1, 16)), None);
        assert_eq!(runs(recorded(Some(9), 1, 16)), None);
    });
}

#[test]
fn metadata_blocks_follow_the_extents() {
    let extents = [recorded(None, 10, 2 * 2048), recorded(None, 50, 2 * 2048)];
    let sector = |block| {
        let runs = metadata_runs(100, &extents, block, BLOCK, BLOCK)?;
        assert_eq!(runs.len(), 1);
        Some(runs[0].source.unwrap() / BLOCK)
    };
    assert_eq!(sector(0), Some(110));
    assert_eq!(sector(1), Some(111));
    assert_eq!(sector(2), Some(150));
    assert_eq!(sector(3), Some(151));
    assert_eq!(sector(4), None);
}

#[test]
fn metadata_runs_join_adjacent_blocks_only() {
    let contiguous = [recorded(None, 10, 4 * 2048)];
    assert_eq!(
        metadata_runs(100, &contiguous, 0, 2 * BLOCK, BLOCK),
        Some(vec![run(110 * BLOCK, 2 * BLOCK)])
    );
    assert_eq!(metadata_runs(100, &contiguous, 0, 100 * BLOCK, BLOCK), None);
    let split = [recorded(None, 10, 2048), recorded(None, 80, 2048)];
    assert_eq!(
        metadata_runs(100, &split, 0, BLOCK + 50, BLOCK),
        Some(vec![run(110 * BLOCK, BLOCK), run(180 * BLOCK, 50)])
    );
    let adjacent = [recorded(None, 10, 2048), recorded(None, 11, 2048)];
    assert_eq!(
        metadata_runs(100, &adjacent, 0, 2 * BLOCK, BLOCK),
        Some(vec![run(110 * BLOCK, 2 * BLOCK)])
    );
    // The second extent starts where the wanted range ends.
    let past = [recorded(None, 10, 2 * 2048), recorded(None, 50, 2048)];
    assert_eq!(
        metadata_runs(100, &past, 0, 2 * BLOCK, BLOCK),
        Some(vec![run(110 * BLOCK, 2 * BLOCK)])
    );
}

#[test]
fn a_partial_block_of_a_metadata_extent_is_not_mapped() {
    let extents = [recorded(None, 10, 2048 + 100), recorded(None, 50, 2048)];
    assert_eq!(
        metadata_runs(0, &extents, 1, BLOCK, BLOCK),
        Some(vec![run(50 * BLOCK, BLOCK)])
    );
}

#[test]
fn runs_are_read_with_zeros_between() {
    let mut image = Cursor::new(b"ABCDEFGH".to_vec());
    let zeros = Run {
        source: None,
        len: 2,
    };
    let data = read_runs(&mut image, &[run(0, 4), zeros, run(4, 4)]).unwrap();
    assert_eq!(data, b"ABCD\0\0EFGH");
    assert!(read_runs(&mut image, &[run(6, 4)]).is_err());
    assert!(read_runs(&mut FailIo { fail_seek: true }, &[run(0, 4)]).is_err());
    assert!(read_runs(&mut FailIo { fail_seek: false }, &[run(0, 4)]).is_err());
}

#[test]
fn a_continuation_adds_its_extents() {
    let more = aed(&[sad(0, 4096, 77), sad(0, 0, 0)].concat());
    let ads = [sad(0, 2048, 40), sad(3, 2048, 2)].concat();
    let blocks = extent_blocks(flat_image(&[(2, &more)]), &ads, Limits::DEFAULT);
    assert_eq!(blocks.unwrap(), [40, 77]);
}

#[test]
fn a_continuation_without_its_header_adds_nothing() {
    let bare = [sad(0, 4096, 77), sad(0, 0, 0)].concat();
    let ads = [sad(3, 2048, 2), sad(0, 2048, 40)].concat();
    let blocks = extent_blocks(flat_image(&[(2, &bare)]), &ads, Limits::DEFAULT);
    assert_eq!(blocks.unwrap(), [40]);

    let mut wrong_tag = aed(&sad(0, 4096, 77));
    put(&mut wrong_tag, 0, &261_u16.to_le_bytes());
    fix_tag(&mut wrong_tag, 0);
    let image = flat_image(&[(2, &wrong_tag)]);
    let blocks = extent_blocks(image, &sad(3, 2048, 2), Limits::DEFAULT);
    assert_eq!(blocks.unwrap(), [0; 0]);
}

#[test]
fn a_continuation_of_itself_ends_at_the_limit() {
    let image = flat_image(&[(2, &aed(&sad(3, 2048, 2)))]);
    let limits = Limits {
        max_continuations: 3,
        ..Limits::DEFAULT
    };
    let blocks = extent_blocks(image, &sad(3, 2048, 2), limits);
    assert_eq!(blocks.unwrap(), [0; 0]);
}

#[test]
fn exactly_the_allowed_continuations_are_followed() {
    let first = aed(&[sad(0, 2048, 50), sad(3, 2048, 3)].concat());
    let second = aed(&[sad(0, 2048, 51), sad(3, 2048, 4)].concat());
    let third = aed(&[sad(0, 2048, 52), sad(0, 0, 0)].concat());
    let image = flat_image(&[(2, &first), (3, &second), (4, &third)]);
    let limits = Limits {
        max_continuations: 2,
        ..Limits::DEFAULT
    };
    let ads = [sad(0, 2048, 40), sad(3, 2048, 2)].concat();
    assert_eq!(extent_blocks(image, &ads, limits).unwrap(), [40, 50, 51]);
}

#[test]
fn the_number_of_extents_is_limited() {
    let limits = Limits {
        max_extents: 2,
        ..Limits::DEFAULT
    };
    let listed = [sad(0, 2048, 40), sad(0, 2048, 41), sad(0, 2048, 42)].concat();
    let blocks = extent_blocks(flat_image(&[]), &listed, limits);
    assert_eq!(blocks.unwrap(), [40, 41]);

    let more = [sad(0, 2048, 50), sad(0, 2048, 51), sad(0, 2048, 52)].concat();
    let image = flat_image(&[(2, &aed(&more))]);
    let blocks = extent_blocks(image, &sad(3, 2048, 2), limits);
    assert_eq!(blocks.unwrap(), [50, 51]);
}

#[test]
fn a_continuation_is_read_as_one_block_whatever_it_claims() {
    let image = flat_image(&[(2, &aed(&sad(0, 4096, 77)))]);
    let blocks = extent_blocks(image, &sad(3, 0x3FFF_FFFF, 2), Limits::DEFAULT);
    assert_eq!(blocks.unwrap(), [77]);
}

#[test]
fn an_unreadable_continuation_is_an_error() {
    let entry = FileEntry::parse(&fe(261, 5, 0, 100, &sad(3, 16, 9000))).unwrap();
    with_blocks(flat_image(&[]), flat(), Limits::DEFAULT, |blocks| {
        assert!(blocks.directory_data(&entry, 0).is_err());
        assert!(blocks.file_body(&entry, 0).is_err());
    });
}

#[test]
fn an_unreadable_directory_is_an_error() {
    for ad in [sad(0, 2048, 9000), lad(0, 16, 0, 9)] {
        let form = u16::from(ad.len() == 16);
        let entry = FileEntry::parse(&fe(261, 4, form, 2048, &ad)).unwrap();
        with_blocks(flat_image(&[]), flat(), Limits::DEFAULT, |blocks| {
            assert!(blocks.directory_data(&entry, 0).is_err());
        });
    }
}

#[test]
fn directory_data_is_cut_at_the_limit_before_it_is_located() {
    let physical = (flat(), sad(0, 0x3FFF_FFFF, 1));
    let mapped = metadata(0, vec![recorded(None, 1, 2048)], Vec::new());
    let limits = Limits {
        max_dir_bytes: 100,
        ..Limits::DEFAULT
    };
    for (partitions, ad) in [physical, (vec![mapped], sad(0, 0x3FFF_FFFF, 0))] {
        let entry = FileEntry::parse(&fe(261, 4, 0, 0x3FFF_FFFF, &ad)).unwrap();
        let image = flat_image(&[(1, &[0xEE; SECTOR])]);
        let data = with_blocks(image, partitions, limits, |blocks| {
            blocks.directory_data(&entry, 0)
        });
        assert_eq!(data.unwrap(), [0xEE; 100]);
    }
}

#[test]
fn file_extents_outside_the_volume_are_left_out() {
    let entry = FileEntry::parse(&fe(261, 5, 1, 64, &lad(0, 64, 0, 9))).unwrap();
    let body = with_blocks(flat_image(&[]), flat(), Limits::DEFAULT, |blocks| {
        blocks.file_body(&entry, 0)
    });
    let expected = Body {
        length: 64,
        content: Content::Runs([].into()),
    };
    assert_eq!(body.unwrap(), expected);
}

#[test]
fn the_number_of_runs_of_a_file_is_limited() {
    let main = vec![recorded(None, 10, 2048), recorded(None, 50, 2048)];
    let partitions = vec![metadata(100, main, Vec::new())];
    let entry = FileEntry::parse(&fe(261, 5, 0, 4096, &sad(0, 4096, 0))).unwrap();
    let limits = Limits {
        max_extents: 1,
        ..Limits::DEFAULT
    };
    let body = with_blocks(Vec::new(), partitions, limits, |blocks| {
        blocks.file_body(&entry, 0)
    });
    assert_eq!(
        body.unwrap().content,
        Content::Runs([run(110 * BLOCK, BLOCK)].into())
    );
}

type Errors = Arc<Mutex<Vec<ScanError>>>;

fn run_reader(
    image: impl ReadSeek + Send + 'static,
    runs: &[Run],
    length: u64,
) -> (RunReader, Errors) {
    let errors = Errors::default();
    let sink = Arc::clone(&errors);
    let reader = RunReader::new("raw".to_owned(), Box::new(image), runs.into(), length, sink);
    (reader, errors)
}

#[test]
fn run_reader_reads_across_runs_and_seeks() {
    let zeros = Run {
        source: None,
        len: 2,
    };
    let image = Cursor::new(b"ABCDEFGHIJ".to_vec());
    let (mut reader, _) = run_reader(image, &[run(0, 3), zeros, run(5, 3)], 8);
    let mut all = Vec::new();
    reader.read_to_end(&mut all).unwrap();
    assert_eq!(all, b"ABC\0\0FGH");

    assert_eq!(reader.seek(SeekFrom::Start(1)).unwrap(), 1);
    let mut two = [0; 2];
    reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"BC");
    assert_eq!(reader.seek(SeekFrom::End(-3)).unwrap(), 5);
    assert_eq!(reader.seek(SeekFrom::Current(-2)).unwrap(), 3);
    assert_eq!(reader.seek(SeekFrom::Start(100)).unwrap(), 100);
    assert_eq!(reader.read(&mut [0; 4]).unwrap(), 0);
    assert_eq!(reader.seek(SeekFrom::Start(0)).unwrap(), 0);
    assert!(reader.seek(SeekFrom::Current(-1)).is_err());
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    reader.read_exact(&mut two).unwrap();
    assert_eq!(&two, b"AB");
}

#[test]
fn run_reader_ends_with_its_runs_when_the_size_claims_more() {
    let image = Cursor::new(b"ABCDEFGHIJ".to_vec());
    let (mut reader, errors) = run_reader(image, &[run(0, 2)], 10);
    let mut all = Vec::new();
    reader.read_to_end(&mut all).unwrap();
    assert_eq!(all, b"AB");
    reader.seek(SeekFrom::Start(5)).unwrap();
    assert_eq!(reader.read(&mut [0; 4]).unwrap(), 0);
    assert!(errors.lock().unwrap().is_empty());
}

#[test]
fn run_reader_returns_zeros_for_what_it_cannot_read() {
    for (fail_seek, reason) in [(true, "seek failed"), (false, "read failed")] {
        let (mut reader, errors) = run_reader(FailIo { fail_seek }, &[run(0, 4)], 4);
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        assert!(errors.lock().unwrap().is_empty());
        reader.seek(SeekFrom::Start(1)).unwrap();
        let mut buf = [0xFF; 2];
        assert_eq!(reader.read(&mut buf).unwrap(), 2);
        assert_eq!(buf, [0; 2]);
        assert_eq!(reader.read(&mut buf).unwrap(), 1);
        let errors = errors.lock().unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].to_string(),
            format!("sector raw @ byte 1: io error: {reason}")
        );
    }
}

fn inline_reader(data: &[u8], length: u64) -> InlineReader {
    InlineReader::new(data.into(), length)
}

#[test]
fn inline_reader_fills_up_with_zeros() {
    let mut reader = inline_reader(b"ABC", 5);
    let mut buf = [0xFF; 2];
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    assert_eq!(reader.read(&mut buf).unwrap(), 2);
    assert_eq!(&buf, b"AB");
    assert_eq!(reader.read(&mut buf).unwrap(), 2);
    assert_eq!(&buf, b"C\0");
    assert_eq!(reader.read(&mut buf).unwrap(), 1);
    assert_eq!(buf[0], 0);
    assert_eq!(reader.read(&mut buf).unwrap(), 0);
}

#[test]
fn inline_reader_seeks_from_every_origin() {
    let mut reader = inline_reader(b"ABCD", 6);
    assert_eq!(reader.seek(SeekFrom::End(-1)).unwrap(), 5);
    let mut buf = [0xFF; 4];
    assert_eq!(reader.read(&mut buf).unwrap(), 1);
    assert_eq!(buf[0], 0);
    assert_eq!(reader.seek(SeekFrom::Start(1)).unwrap(), 1);
    assert_eq!(reader.seek(SeekFrom::Current(1)).unwrap(), 2);
    assert_eq!(reader.read(&mut buf).unwrap(), 4);
    assert_eq!(&buf, b"CD\0\0");
    assert!(reader.seek(SeekFrom::Current(-100)).is_err());
}

#[test]
fn seek_targets_must_fit() {
    let target = |position, delta| seek_target(position, 0, SeekFrom::Current(delta)).ok();
    assert_eq!(target(10, 5), Some(15));
    assert_eq!(target(10, -4), Some(6));
    assert_eq!(target(3, -4), None);
    assert_eq!(target(u64::MAX, 1), None);
    assert_eq!(target(10, i64::MIN), None);
}
