//! Changes small hand-built files in memory. After every change the file is indexed again and must
//! match the map that the plan promised.

use std::io::Cursor;

use super::*;
use crate::ebml::decode_element;
use crate::matroska::cluster::{BlockRecord, ClusterReader};
use crate::matroska::index::{ParseMode, index_segment};
use crate::matroska::test_segment::{Wrap, bytes, ebml_header, file, known, seek_head, unknown};

struct TestFile {
    data: Vec<u8>,
    index: SegmentIndex,
    blocks: Vec<BlockRecord>,
}

impl TestFile {
    fn new(data: Vec<u8>) -> Self {
        let index = index_segment(&mut Cursor::new(&data), ParseMode::Full).unwrap();
        let blocks = read_blocks(&data, &index);
        Self {
            data,
            index,
            blocks,
        }
    }

    /// Plans and applies a change and checks everything that must hold afterwards.
    fn replace(&mut self, id: ElementId, new: Option<&Element>) -> &mut Self {
        let plan = plan_replace(&self.index, id, new).unwrap();
        assert!(
            plan.operations.is_sorted_by(|a, b| a.pos() < b.pos()),
            "{:?}",
            plan.operations
        );
        let mut file = Cursor::new(std::mem::take(&mut self.data));
        perform(&mut file, &plan.operations).unwrap();
        self.data = file.into_inner();
        self.data
            .resize(usize::try_from(plan.after.file_len).unwrap(), 0);
        self.index = plan.after;
        self.check();
        assert_eq!(self.element(id).as_ref(), new);
        self
    }

    fn check(&self) {
        let full = index_segment(&mut Cursor::new(&self.data), ParseMode::Full).unwrap();
        assert_eq!(full.entries, self.index.entries);
        assert_eq!(full.seek_heads, self.index.seek_heads);
        assert_eq!(full.segment_size, self.index.segment_size);
        assert_eq!(full.ebml_header, self.index.ebml_header);
        assert_eq!(full.file_len, self.index.file_len);
        if let Some(size) = full.segment_size {
            assert_eq!(full.data_start + size, full.file_len);
        }
        for &(id, pos) in full.seek_heads.iter().flat_map(|head| &head.targets) {
            let found = full
                .entries
                .iter()
                .any(|entry| (entry.id, entry.pos) == (id, pos));
            assert!(found, "a link to {id} at {pos}, where it is not");
        }
        let last = full.entries.last().map(|entry| entry.id);
        assert_ne!(last, Some(ids::VOID), "a Void at the end");
        let blocks: Vec<_> = read_blocks(&self.data, &full);
        assert_eq!(blocks, self.blocks);
    }

    /// The only element with this ID.
    fn element(&self, id: ElementId) -> Option<Element> {
        let mut entries = self.index.entries.iter().filter(|entry| entry.id == id);
        let entry = entries.next()?;
        assert!(entries.next().is_none(), "two {id}");
        let pos = usize::try_from(entry.pos).unwrap();
        Some(decode_element(&self.data[pos..], entry.pos).unwrap())
    }

    fn ids(&self) -> Vec<ElementId> {
        self.index.entries.iter().map(|entry| entry.id).collect()
    }

    /// What a reader that only follows the SeekHeads finds.
    fn fast_ids(&self) -> Vec<ElementId> {
        let index = index_segment(&mut Cursor::new(&self.data), ParseMode::Fast).unwrap();
        index.entries.iter().map(|entry| entry.id).collect()
    }
}

fn read_blocks(data: &[u8], index: &SegmentIndex) -> Vec<BlockRecord> {
    let mut reader = ClusterReader::new(Cursor::new(data), index, 1).unwrap();
    let mut blocks = Vec::new();
    while let Some(block) = reader.next().unwrap() {
        blocks.push(block);
    }
    blocks
}

fn info(title_len: usize) -> Element {
    Element::master(
        ids::INFO,
        vec![Element::text(ids::TITLE, "t".repeat(title_len))],
    )
}

fn tags(name: &str) -> Element {
    let simple = Element::master(ids::SIMPLE_TAG, vec![Element::text(ids::TAG_NAME, name)]);
    let tag = Element::master(ids::TAG, vec![simple]);
    Element::master(ids::TAGS, vec![tag])
}

fn attachments(len: usize) -> Element {
    let file = Element::master(
        ids::ATTACHED_FILE,
        vec![Element::binary(ids::FILE_DATA, vec![7; len])],
    );
    Element::master(ids::ATTACHMENTS, vec![file])
}

fn tracks() -> Vec<u8> {
    let entry = Element::master(ids::TRACK_ENTRY, vec![Element::uint(ids::TRACK_NUMBER, 1)]);
    bytes(&Element::master(ids::TRACKS, vec![entry]))
}

fn cluster(wrap: Wrap) -> Vec<u8> {
    let children = [
        Element::uint(ids::TIMESTAMP, 5),
        Element::binary(ids::SIMPLE_BLOCK, [0x81, 0, 0, 0x80, 1, 2, 3]),
    ];
    wrap(
        ids::CLUSTER,
        &children.iter().flat_map(bytes).collect::<Vec<_>>(),
    )
}

/// A Void of `len` bytes in total with bytes in it that must not matter.
fn void(len: usize) -> Vec<u8> {
    let mut out = void_header(len as u64);
    out.resize(len, 0xAA);
    out
}

/// A file with a Segment size field of 8 bytes, as real files have.
fn wide_file(parts: &[&[u8]]) -> Vec<u8> {
    let payload = parts.concat();
    let mut out = ebml_header();
    write_id(&mut out, ids::SEGMENT);
    write_size(&mut out, payload.len() as u64, Some(8));
    out.extend(payload);
    out
}

/// SeekHead, the given Void, Info with a title of 20 bytes, Tracks, Cluster, Cluster. The SeekHead
/// has 14 bytes more than it needs, just enough for one more link.
fn usual_file(void: &[u8]) -> TestFile {
    usual_file_with(void, &[])
}

/// Like [`usual_file`], with more behind the Clusters.
fn usual_file_with(void: &[u8], behind: &[u8]) -> TestFile {
    let info = bytes(&info(20));
    let tracks = tracks();
    let head = |info, tracks| seek_head(&[(ids::INFO, info), (ids::TRACKS, tracks)]);
    let info_pos = head(0, 0).len() + void.len();
    let head = head(info_pos, info_pos + info.len());
    let cluster = cluster(known);
    TestFile::new(wide_file(&[
        &head, void, &info, &tracks, &cluster, &cluster, behind,
    ]))
}

#[test]
fn a_void_header_fits_every_length() {
    for len in (2..400).chain(16_380..16_400).chain([2_097_150, 2_097_156]) {
        let header = void_header(len);
        let entry = level1_at(0, &header);
        let total = u64::from(entry.header_len) + entry.size.unwrap();
        assert_eq!((entry.id, total), (ids::VOID, len));
    }
}

const HEAD: ElementId = ids::SEEK_HEAD;

#[test]
fn an_element_goes_into_the_first_void_that_fits() {
    let mut file = usual_file(&void(200));
    let len = file.data.len();
    file.replace(ids::INFO, Some(&info(30)));
    // The old Info became a part of the Void behind the new one.
    assert_eq!(
        file.ids(),
        [
            HEAD,
            ids::VOID,
            ids::INFO,
            ids::VOID,
            ids::TRACKS,
            ids::CLUSTER,
            ids::CLUSTER
        ]
    );
    assert_eq!(file.data.len(), len);

    // This Void is too small, so the element goes over its old place.
    let mut file = usual_file(&[]);
    let old = file.index.entries[1];
    file.replace(ids::INFO, Some(&info(10)));
    assert_eq!(
        file.ids(),
        [
            HEAD,
            ids::VOID,
            ids::INFO,
            ids::VOID,
            ids::TRACKS,
            ids::CLUSTER,
            ids::CLUSTER
        ]
    );
    assert_eq!(file.index.entries[2].pos, old.pos);
}

#[test]
fn a_rest_of_one_byte_goes_into_the_size_field() {
    let mut file = usual_file(&[]);
    let old = file.index.entries[1];
    file.replace(ids::INFO, Some(&info(19)));
    let new = file.index.entries[2];
    assert_eq!((new.id, new.pos), (ids::INFO, old.pos));
    assert_eq!(new.header_len, old.header_len + 1);
    assert_eq!(file.index.entries[3].id, ids::TRACKS);
}

#[test]
fn an_element_that_fits_nowhere_is_appended() {
    let mut file = usual_file(&[]);
    file.replace(ids::INFO, Some(&info(5000)));
    assert_eq!(
        file.ids(),
        [
            HEAD,
            ids::VOID,
            ids::TRACKS,
            ids::CLUSTER,
            ids::CLUSTER,
            ids::INFO
        ]
    );
    assert!(file.fast_ids().contains(&ids::INFO));
}

#[test]
fn tags_stay_at_the_end() {
    let mut file = usual_file(&void(200));
    let original = file.data.len();
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(file.ids().last(), Some(&ids::TAGS));
    let short = file.data.len();
    file.replace(ids::TAGS, Some(&tags("longer than before")));
    assert_eq!(file.ids().last(), Some(&ids::TAGS));
    assert!(file.data.len() > short);
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(file.data.len(), short);
    file.replace(ids::TAGS, None);
    assert_eq!(file.data.len(), original);
}

#[test]
fn tags_in_front_of_the_clusters_move_to_the_end() {
    let (info, tags_bytes) = (bytes(&info(20)), bytes(&tags("AAAA")));
    let cluster = cluster(known);
    let mut file = TestFile::new(wide_file(&[&info, &void(60), &tags_bytes, &cluster]));
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(
        file.ids(),
        [ids::INFO, HEAD, ids::VOID, ids::CLUSTER, ids::TAGS]
    );
}

#[test]
fn removing_all_instances_merges_the_voids() {
    let first = bytes(&attachments(10));
    let second = bytes(&attachments(300));
    let (info, cluster) = (bytes(&info(1)), cluster(known));
    let parts: [&[u8]; 6] = [&info, &void(9), &first, &void(5), &second, &cluster];
    let mut file = TestFile::new(wide_file(&parts));
    file.replace(ids::ATTACHMENTS, None);
    assert_eq!(file.ids(), [ids::INFO, ids::VOID, ids::CLUSTER]);
    let start = usize::try_from(file.index.entries[1].pos).unwrap();
    let header = usize::from(file.index.entries[1].header_len);
    let end = usize::try_from(file.index.entries[2].pos).unwrap();
    assert!(file.data[start + header..end].iter().all(|&byte| byte == 0));
}

#[test]
fn removing_what_is_not_there_changes_nothing() {
    let file = usual_file(&[]);
    let plan = plan_replace(&file.index, ids::CHAPTERS, None).unwrap();
    assert!(plan.is_empty());
}

/// A file whose SeekHead has room for one link only.
fn full_seek_head_file() -> TestFile {
    let info_pos = seek_head(&[(ids::INFO, 0)]).len();
    let head = seek_head(&[(ids::INFO, info_pos)]);
    TestFile::new(wide_file(&[
        &head,
        &bytes(&info(20)),
        &tracks(),
        &cluster(known),
    ]))
}

#[test]
fn a_seek_head_without_room_is_continued_at_the_end() {
    let mut file = full_seek_head_file();
    let original = file.data.len();
    file.replace(ids::TAGS, Some(&tags("A")));
    let expected = [
        HEAD,
        ids::VOID,
        ids::INFO,
        ids::TRACKS,
        ids::CLUSTER,
        ids::TAGS,
        HEAD,
    ];
    assert_eq!(file.ids(), expected);
    let front = &file.index.seek_heads[0];
    assert_eq!(front.targets, [(HEAD, file.index.entries[6].pos)]);
    assert!(file.fast_ids().contains(&ids::TAGS));

    // The next change replaces the SeekHead at the end instead of adding a third one.
    file.replace(ids::TAGS, Some(&tags("B")));
    assert_eq!(file.ids(), expected);
    file.replace(ids::TAGS, None);
    assert_eq!(file.ids(), expected[..5]);
    assert_eq!(file.data.len(), original);
}

#[test]
fn a_seek_head_of_clusters_is_left_alone() {
    let info = bytes(&info(20));
    let cluster = cluster(known);
    let head = |second| seek_head(&[(ids::INFO, 0), (HEAD, second)]);
    let cluster_pos = head(0).len() + info.len();
    let head_pos = cluster_pos + cluster.len();
    let front = {
        let info_pos = head(0).len();
        seek_head(&[(ids::INFO, info_pos), (HEAD, head_pos)])
    };
    let back = seek_head(&[(ids::CLUSTER, cluster_pos)]);
    let mut file = TestFile::new(wide_file(&[&front, &info, &cluster, &back]));
    let kept = file.index.seek_heads[1].clone();
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(file.ids().last(), Some(&ids::TAGS));
    assert_eq!(file.index.seek_heads[1], kept);
    assert!(file.index.seek_heads[0].targets.contains(&(HEAD, kept.pos)));
}

#[test]
fn a_missing_seek_head_is_added_where_there_is_room() {
    let (info, tracks, cluster) = (bytes(&info(20)), tracks(), cluster(known));
    let parts: [&[u8]; 5] = [&info, &void(20), &tracks, &void(100), &cluster];
    let mut file = TestFile::new(wide_file(&parts));
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(
        file.ids(),
        [
            ids::INFO,
            ids::VOID,
            ids::TRACKS,
            HEAD,
            ids::VOID,
            ids::CLUSTER,
            ids::TAGS
        ]
    );
    let linked: Vec<_> = file.index.seek_heads[0]
        .targets
        .iter()
        .map(|link| link.0)
        .collect();
    assert_eq!(linked, [ids::INFO, ids::TRACKS, ids::TAGS]);
}

#[test]
fn a_file_without_a_seek_head_stays_so_when_nothing_needs_one() {
    let (tracks, cluster) = (tracks(), cluster(known));
    let mut file = TestFile::new(wide_file(&[&bytes(&info(20)), &tracks, &cluster]));
    let len = file.data.len();
    file.replace(ids::INFO, Some(&info(20)));
    assert_eq!(file.ids(), [ids::INFO, ids::TRACKS, ids::CLUSTER]);
    assert_eq!(file.data.len(), len);
}

#[test]
fn elements_move_to_the_end_to_make_room_for_a_seek_head() {
    // The Attachments go first, even though Info and Tracks come before them.
    let (info, tracks, cluster) = (bytes(&info(20)), tracks(), cluster(known));
    let attached = bytes(&attachments(100));
    let mut file = TestFile::new(wide_file(&[&info, &tracks, &attached, &cluster]));
    let before = file.element(ids::ATTACHMENTS);
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(
        file.ids(),
        [
            ids::INFO,
            ids::TRACKS,
            HEAD,
            ids::VOID,
            ids::CLUSTER,
            ids::TAGS,
            ids::ATTACHMENTS
        ]
    );
    assert_eq!(file.element(ids::ATTACHMENTS), before);

    // Tracks alone are too small here, so Info follows, and even both leave room for no more than
    // a link to the SeekHead.
    let mut file = TestFile::new(wide_file(&[&info, &tracks, &cluster]));
    let before = (file.element(ids::TRACKS), file.element(ids::INFO));
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(
        file.ids(),
        [
            HEAD,
            ids::VOID,
            ids::CLUSTER,
            ids::TAGS,
            ids::TRACKS,
            ids::INFO,
            HEAD
        ]
    );
    let after = (file.element(ids::TRACKS), file.element(ids::INFO));
    assert_eq!(after, before);
    assert!(file.fast_ids().contains(&ids::TRACKS));
}

fn message(result: Result<RewritePlan, Error>) -> String {
    match result {
        Err(Error::Invalid(message)) => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_without_any_room_is_refused() {
    let file = TestFile::new(wide_file(&[&cluster(known)]));
    let plan = plan_replace(&file.index, ids::TAGS, Some(&tags("A")));
    assert_eq!(message(plan), "no space for a seek head");
}

#[test]
fn a_segment_size_field_that_is_too_small_is_refused() {
    let head = seek_head(&[(ids::INFO, 26)]);
    let parts: [&[u8]; 3] = [&head, &bytes(&info(20)), &cluster(known)];
    // `known` uses the shortest size field, one byte here.
    let narrow = TestFile::new(file(known, &parts));
    assert_eq!(narrow.index.segment_header_len, 5);
    let plan = plan_replace(&narrow.index, ids::TAGS, Some(&tags(&"A".repeat(200))));
    assert_eq!(message(plan), "segment size field too small");
    let mut wide = TestFile::new(wide_file(&parts));
    wide.replace(ids::TAGS, Some(&tags(&"A".repeat(200))));
}

#[test]
fn an_unknown_segment_size_stays_unknown() {
    let head = seek_head(&[(ids::INFO, 26)]);
    let cluster = cluster(unknown);
    let parts: [&[u8]; 4] = [&head, &bytes(&info(20)), &cluster, &cluster];
    let mut file = TestFile::new(file(unknown, &parts));
    let len = file.data.len();
    file.replace(ids::TAGS, Some(&tags("A")));
    assert_eq!(file.index.segment_size, None);
    assert!(file.data.len() > len);
    file.replace(ids::TAGS, None);
    assert_eq!(file.data.len(), len);
}

#[test]
fn the_doc_type_version_is_raised_when_needed() {
    let header = |version| {
        let mut children = vec![Element::text(ids::DOC_TYPE, "matroska")];
        children.extend(version);
        bytes(&Element::master(ids::EBML, children))
    };
    let segment = |header: Vec<u8>| {
        let parts: [&[u8]; 3] = [&bytes(&info(20)), &tracks(), &cluster(known)];
        [header, known(ids::SEGMENT, &parts.concat())].concat()
    };
    // LanguageBCP47 came with version 4.
    let language = Element::text(ids::LANGUAGE_BCP47, "ja");
    let entry = Element::master(ids::TRACK_ENTRY, vec![language]);
    let new_tracks = Element::master(ids::TRACKS, vec![entry]);

    let version = Element::uint(ids::DOC_TYPE_VERSION, 2);
    let mut file = TestFile::new(segment(header(Some(version))));
    file.replace(ids::INFO, Some(&info(20)));
    let version = |file: &TestFile| file.index.ebml_header.uint_of(ids::DOC_TYPE_VERSION);
    assert_eq!(version(&file), Some(2));
    file.replace(ids::TRACKS, Some(&new_tracks));
    assert_eq!(version(&file), Some(4));

    let file = TestFile::new(segment(header(None)));
    assert!(plan_replace(&file.index, ids::INFO, Some(&info(20))).is_ok());
    let plan = plan_replace(&file.index, ids::TRACKS, Some(&new_tracks));
    assert!(message(plan).contains("DocTypeVersion 4"));
}

#[test]
fn a_checksum_of_the_segment_is_dropped() {
    let crc = known(ids::CRC_32, &[1, 2, 3, 4]);
    let mut file = TestFile::new(wide_file(&[&crc, &bytes(&info(20)), &cluster(known)]));
    file.replace(ids::INFO, Some(&info(22)));
    assert!(!file.ids().contains(&ids::CRC_32));
}

#[test]
fn a_fast_index_leaves_what_it_does_not_know() {
    // Neither the second Cluster nor the Cues are linked.
    let cues = bytes(&Element::master(ids::CUES, vec![]));
    let mut file = usual_file_with(&void(200), &cues);
    let mut index = index_segment(&mut Cursor::new(&file.data), ParseMode::Fast).unwrap();
    for new in [&info(100), &info(5000), &info(3)] {
        let plan = plan_replace(&index, ids::INFO, Some(new)).unwrap();
        let mut cursor = Cursor::new(std::mem::take(&mut file.data));
        perform(&mut cursor, &plan.operations).unwrap();
        file.data = cursor.into_inner();
        file.data
            .resize(usize::try_from(plan.after.file_len).unwrap(), 0);
        index = plan.after;
        file.index = index_segment(&mut Cursor::new(&file.data), ParseMode::Full).unwrap();
        file.check();
        assert_eq!(file.element(ids::INFO).as_ref(), Some(new));
        assert!(file.ids().contains(&ids::CUES));
    }
}

#[test]
fn an_index_that_does_not_fit_is_refused() {
    let file = usual_file(&void(50));
    let plan = |change: fn(&mut SegmentIndex)| {
        let mut index = file.index.clone();
        change(&mut index);
        message(plan_replace(&index, ids::INFO, Some(&info(20))))
    };
    // A gap in front of the first Cluster, an overlap, an element behind the end.
    let gap = plan(|index| {
        index.entries.remove(1);
    });
    assert!(gap.contains("unknown data"), "{gap}");
    let overlap = plan(|index| index.entries[1].size = Some(60));
    assert!(overlap.contains("overlapping"), "{overlap}");
    let cut_off = plan(|index| index.file_len -= 1);
    assert!(cut_off.contains("cut-off"), "{cut_off}");
}

#[test]
fn a_segment_in_front_of_other_data_cannot_grow() {
    let mut data = usual_file(&void(200)).data;
    let segment_end = data.len();
    data.extend([0xAB; 10]);
    let index = index_segment(&mut Cursor::new(&data), ParseMode::Full).unwrap();
    let plan = plan_replace(&index, ids::INFO, Some(&info(30))).unwrap();
    assert_eq!(plan.after.file_len, data.len() as u64);
    let written = plan.operations.last().unwrap().pos();
    assert!(written < segment_end as u64);
    let plan = plan_replace(&index, ids::TAGS, Some(&tags("A")));
    assert!(message(plan).contains("cannot grow"));
}

#[test]
fn structure_and_mismatched_elements_cannot_be_replaced() {
    let file = usual_file(&[]);
    for id in [ids::SEEK_HEAD, ids::CLUSTER, ids::VOID] {
        assert!(plan_replace(&file.index, id, None).is_err());
    }
    assert!(plan_replace(&file.index, ids::INFO, Some(&tags("A"))).is_err());
}

#[test]
fn many_changes_in_a_row_keep_everything_else() {
    let kinds = [
        ids::INFO,
        ids::TRACKS,
        ids::CHAPTERS,
        ids::ATTACHMENTS,
        ids::TAGS,
    ];
    for (seed, mut file) in [
        usual_file(&[]),
        usual_file(&void(300)),
        full_seek_head_file(),
    ]
    .into_iter()
    .enumerate()
    {
        let mut random = crate::rng::UidSource::Seeded(seed as u64);
        let mut expected = kinds.map(|id| file.element(id));
        for _ in 0..300 {
            let pick = (random.next_u64() % 5) as usize;
            let len = (random.next_u64() % 400) as usize;
            // The payload is an element the schema does not know.
            let filler = Element::binary(ElementId(0x4DBC), vec![1; len]);
            let new = (!len.is_multiple_of(5)).then(|| Element::master(kinds[pick], vec![filler]));
            file.replace(kinds[pick], new.as_ref());
            expected[pick] = new;
            assert_eq!(kinds.map(|id| file.element(id)), expected);
            for id in kinds {
                let listed = file.fast_ids().contains(&id);
                assert_eq!(listed, file.ids().contains(&id), "{id}");
            }
        }
    }
}
