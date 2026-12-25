//! The elements outside the Clusters: their places, what `finish` changes, and WebM.

use super::*;
use crate::ebml::{encoded_len, read_size};
use crate::matroska::load::load;

fn tags(name: &str) -> Element {
    let simple = Element::master(
        ids::SIMPLE_TAG,
        vec![
            Element::text(ids::TAG_NAME, name),
            Element::text(ids::TAG_STRING, "x"),
        ],
    );
    Element::master(ids::TAGS, vec![Element::master(ids::TAG, vec![simple])])
}

fn chapters(uids: &[u64]) -> Element {
    let atoms = uids
        .iter()
        .map(|&uid| {
            Element::master(
                ids::CHAPTER_ATOM,
                vec![
                    Element::uint(ids::CHAPTER_UID, uid),
                    Element::uint(ids::CHAPTER_TIME_START, 0),
                ],
            )
        })
        .collect();
    let edition = Element::master(ids::EDITION_ENTRY, atoms);
    Element::master(ids::CHAPTERS, vec![edition])
}

fn attachments() -> Element {
    let file = Element::master(
        ids::ATTACHED_FILE,
        vec![
            Element::text(ids::FILE_NAME, "a.txt"),
            Element::text(ids::FILE_MEDIA_TYPE, "text/plain"),
            Element::binary(ids::FILE_DATA, *b"abc"),
            Element::uint(ids::FILE_UID, 5),
        ],
    );
    Element::master(ids::ATTACHMENTS, vec![file])
}

#[test]
fn a_file_has_the_documented_layout() {
    let mut writer = SegmentWriter::create(
        Buffer::default(),
        options(),
        info(),
        vec![video()],
        Some(chapters(&[1])),
        Some(attachments()),
        Some(tags("A")),
    )
    .unwrap();
    writer.write_frame(frame(0, 0, 10)).unwrap();
    let mut last_info = info();
    last_info.set(Element::float(ids::DURATION, 1234.0));
    let file = File::parse(writer.finish(last_info.clone(), None, None).unwrap());

    assert_eq!(
        file.ids(),
        [
            ids::SEEK_HEAD,
            ids::VOID,
            ids::INFO,
            ids::TRACKS,
            ids::VOID,
            ids::CHAPTERS,
            ids::ATTACHMENTS,
            ids::TAGS,
            ids::CLUSTER,
            ids::CUES,
        ]
    );
    let entries = &file.index.entries;
    assert_eq!(entries[2].pos - entries[0].pos, 256);
    assert_eq!(entries[5].pos - entries[4].pos, 1024);
    let targets: Vec<ElementId> = file
        .seek_targets(file.index.data_start)
        .iter()
        .map(|&(id, _)| id)
        .collect();
    assert_eq!(
        targets,
        [
            ids::INFO,
            ids::TRACKS,
            ids::CHAPTERS,
            ids::ATTACHMENTS,
            ids::TAGS,
            ids::CUES,
        ]
    );
    // The width of the Segment size stays 8, whatever the value.
    assert_eq!(file.index.segment_header_len, 12);

    assert_eq!(file.get(ids::INFO), Some(last_info));
    assert_eq!(file.get(ids::CHAPTERS), Some(chapters(&[1])));
    assert_eq!(file.get(ids::ATTACHMENTS), Some(attachments()));
    assert_eq!(file.get(ids::TAGS), Some(tags("A")));

    // The SeekHead alone leads to the elements behind the first Cluster.
    let fast = index_segment(&mut Cursor::new(&file.data), ParseMode::Fast).unwrap();
    assert_eq!(fast.entries, file.index.entries);

    let header = &file.index.ebml_header;
    let numbers = [
        (ids::EBML_VERSION, 1),
        (ids::EBML_READ_VERSION, 1),
        (ids::EBML_MAX_ID_LENGTH, 4),
        (ids::EBML_MAX_SIZE_LENGTH, 8),
        (ids::DOC_TYPE_VERSION, 4),
        (ids::DOC_TYPE_READ_VERSION, 2),
    ];
    for (id, value) in numbers {
        assert_eq!(header.uint_of(id), Some(value), "{id}");
    }
    assert_eq!(header.text_of(ids::DOC_TYPE), Some("matroska"));
}

/// Finishes a file with another Info than it was created with.
fn rewrite_info(first: Element, last: &Element) -> Result<File, Error> {
    let writer = SegmentWriter::create(
        Buffer::default(),
        options(),
        first,
        vec![video()],
        None,
        None,
        None,
    )?;
    Ok(File::parse(writer.finish(last.clone(), None, None)?))
}

#[test]
fn the_final_info_takes_the_place_of_the_first_one() {
    let titled = |len: usize| {
        let mut info = info();
        info.set(Element::text(ids::TITLE, "t".repeat(len)));
        info
    };
    // Payload lengths around 126 and 127, where the size field grows, and larger ones.
    let base = layout::payload_len(&titled(1));
    let around_127 = 127 - base as usize + 1;
    for len in [10, around_127 - 1, around_127, around_127 + 1, 300, 20_000] {
        for shorter in [0, 1, 2, 3, 9] {
            let (first, last) = (titled(len), titled(len - shorter));
            let expected_len = encoded_len(&first);
            let file = rewrite_info(first, &last).unwrap();
            let place = file.all(ids::INFO)[0];
            assert_eq!(
                u64::from(place.header_len) + place.size.unwrap(),
                expected_len,
                "{len} - {shorter}"
            );
            let mut info = file.get(ids::INFO).unwrap();
            let voids = info.find_all(ids::VOID).count();
            assert_eq!(voids, usize::from(shorter >= 2), "{len} - {shorter}");
            info.remove_all(ids::VOID);
            assert_eq!(info, last);
        }
        assert!(matches!(
            rewrite_info(titled(len), &titled(len + 1)),
            Err(Error::Invalid(_))
        ));
    }
}

#[test]
fn the_last_file_of_a_split_can_drop_its_next_uuid() {
    let mut first = info();
    first.set(Element::binary(ids::NEXT_UUID, [1; 16]));
    let file = rewrite_info(first.clone(), &info()).unwrap();
    assert_eq!(info::next_uuid(&file.get(ids::INFO).unwrap()), None);
    let mut other = first.clone();
    other.set(Element::binary(ids::NEXT_UUID, [2; 16]));
    let file = rewrite_info(first, &other).unwrap();
    assert_eq!(
        info::next_uuid(&file.get(ids::INFO).unwrap()),
        Some([2; 16])
    );
}

#[test]
fn the_info_must_match_the_timestamp_scale() {
    let mut other = info();
    other.set(Element::uint(ids::TIMESTAMP_SCALE, 100_000));
    assert!(rewrite_info(other.clone(), &info()).is_err());
    assert!(rewrite_info(info(), &other).is_err());
}

/// Writes a file with one frame and Tags that are given to `create` (`first`) and `finish`.
fn write_tags(reserve: Option<u64>, first: Option<Element>, last: Option<Element>) -> File {
    let opts = WriterOptions {
        tags_reserve: reserve,
        ..options()
    };
    let mut writer = SegmentWriter::create(
        Buffer::default(),
        opts,
        info(),
        vec![video()],
        None,
        None,
        first,
    )
    .unwrap();
    writer.write_frame(frame(0, 0, 10)).unwrap();
    File::parse(writer.finish(info(), None, last).unwrap())
}

#[test]
fn a_reserve_is_filled_exactly() {
    let element = tags("NAME");
    let len = encoded_len(&element);
    for spare in [0, 1, 2, 3, 128, 129, 130, 131, 16_384, 16_385, 16_386] {
        let file = write_tags(Some(len + spare), None, Some(element.clone()));
        assert_eq!(file.get(ids::TAGS), Some(element.clone()), "{spare}");
        let place = file.all(ids::TAGS)[0];
        assert_eq!(file.seek_target(ids::TAGS), Some(place.pos));
        assert!(place.pos < file.index.first_cluster.unwrap());
        // The size field takes a single spare byte, a Void the rest.
        let place_len = u64::from(place.header_len) + place.size.unwrap();
        assert_eq!(place_len, len + u64::from(spare == 1), "{spare}");
        assert_eq!(file.all(ids::VOID).len(), 2 + usize::from(spare >= 2));
        assert_eq!(
            file.index.first_cluster.unwrap(),
            place.pos + len + spare,
            "{spare}"
        );
    }
}

#[test]
fn elements_without_enough_space_go_behind_the_clusters() {
    let element = tags("NAME");
    let short = encoded_len(&element) - 1;
    for (reserve, voids) in [(None, 2), (Some(short), 3)] {
        let file = write_tags(reserve, None, Some(element.clone()));
        assert_eq!(file.get(ids::TAGS), Some(element.clone()));
        assert_eq!(file.all(ids::VOID).len(), voids);
        let ids = file.ids();
        assert_eq!(ids[ids.len() - 3..], [ids::CLUSTER, ids::TAGS, ids::CUES]);
        assert_eq!(
            file.seek_target(ids::TAGS),
            Some(file.all(ids::TAGS)[0].pos)
        );
    }
}

#[test]
fn an_unused_reserve_stays_a_void() {
    for last in [None, Some(Element::master(ids::TAGS, vec![]))] {
        let file = write_tags(Some(100), None, last);
        assert_eq!(file.get(ids::TAGS), None);
        assert_eq!(file.seek_target(ids::TAGS), None);
        let void = file.all(ids::VOID)[2];
        assert_eq!(u64::from(void.header_len) + void.size.unwrap(), 100);
    }
    let opts = WriterOptions {
        tags_reserve: Some(1),
        ..options()
    };
    let result = SegmentWriter::create(Buffer::default(), opts, info(), vec![], None, None, None);
    assert!(matches!(result, Err(Error::Invalid(_))));
}

#[test]
fn elements_given_to_create_can_be_replaced() {
    let len = encoded_len(&tags("LONG NAME"));
    // In place, with and without a reserve.
    for reserve in [None, Some(len + 40)] {
        let file = write_tags(reserve, Some(tags("LONG NAME")), Some(tags("NAME")));
        assert_eq!(file.get(ids::TAGS), Some(tags("NAME")));
        assert!(file.all(ids::TAGS)[0].pos < file.index.first_cluster.unwrap());
    }
    let file = write_tags(Some(len + 40), Some(tags("NAME")), None);
    assert_eq!(file.get(ids::TAGS), Some(tags("NAME")));
    // Too long for the old place, which must not keep the old element.
    let file = write_tags(None, Some(tags("NAME")), Some(tags("LONG NAME")));
    assert_eq!(file.get(ids::TAGS), Some(tags("LONG NAME")));
    assert_eq!(file.all(ids::TAGS).len(), 1);
    assert!(file.all(ids::TAGS)[0].pos > file.index.first_cluster.unwrap());
}

#[test]
fn chapters_and_tags_can_both_come_late() {
    let opts = WriterOptions {
        chapters_reserve: Some(200),
        clusters_in_seek_head: true,
        ..options()
    };
    let write = |opts: WriterOptions, uids: &[u64]| {
        let mut writer = create(opts, vec![video()]);
        writer.write_frame(frame(0, 0, 10)).unwrap();
        let out = writer.finish(info(), Some(chapters(uids)), Some(tags("A")));
        File::parse(out.unwrap())
    };
    let file = write(opts, &[1, 2, 3]);
    assert_eq!(file.get(ids::CHAPTERS), Some(chapters(&[1, 2, 3])));
    assert!(file.all(ids::CHAPTERS)[0].pos < file.index.first_cluster.unwrap());

    let file = write(options(), &[1]);
    let expected = [ids::CLUSTER, ids::CHAPTERS, ids::TAGS, ids::CUES];
    assert!(file.ids().ends_with(&expected));
    let mut r = Cursor::new(&file.data);
    let fast = index_segment(&mut r, ParseMode::Fast).unwrap();
    assert_eq!(fast.entries, file.index.entries);
    let entry = fast.entries.iter().find(|entry| entry.id == ids::TAGS);
    assert_eq!(load(&mut r, entry.unwrap()).unwrap(), tags("A"));
}

#[test]
fn voids_have_every_length() {
    for len in (2..=400).chain(16_380..=16_400) {
        let mut out = Vec::new();
        layout::write_void(&mut out, len);
        assert_eq!(out.len() as u64, len);
        let mut r = out.as_slice();
        assert_eq!(read_id(&mut r).unwrap(), Some((ids::VOID, 1)));
        let (size, _) = read_size(&mut r).unwrap();
        assert_eq!(size, Some(r.len() as u64));
    }
}

#[test]
fn webm_refuses_other_codecs_and_compression() {
    let opts = WriterOptions {
        webm: true,
        ..options()
    };
    let create = |track| {
        SegmentWriter::create(
            Buffer::default(),
            opts.clone(),
            info(),
            vec![track],
            None,
            None,
            None,
        )
    };
    for id in [
        "V_VP8",
        "V_VP9",
        "V_AV1",
        "A_VORBIS",
        "A_OPUS",
        "D_WEBVTT/SUBTITLES",
    ] {
        assert!(create(out_track(1, TrackKind::Video, id)).is_ok(), "{id}");
    }
    for id in ["V_MPEG4/ISO/AVC", "A_AAC", "S_TEXT/UTF8", "D_WEBVTT", ""] {
        let result = create(out_track(1, TrackKind::Video, id));
        assert!(matches!(result, Err(Error::Invalid(_))), "{id}");
    }
    let compressed = OutTrack {
        compression: Compression::Zlib,
        ..video()
    };
    assert!(matches!(create(compressed), Err(Error::Invalid(_))));
}

#[test]
fn webm_files_have_only_webm_elements() {
    let opts = WriterOptions {
        webm: true,
        ..options()
    };
    let mut full_info = info();
    full_info.set(Element::binary(ids::SEGMENT_UUID, [1; 16]));
    full_info.set(Element::text(ids::TITLE, "title"));
    let mut track = video();
    track.entry.set(Element::text(ids::LANGUAGE_BCP47, "ja"));
    track.entry.set(Element::text(ids::LANGUAGE, "jpn"));
    let mut writer = SegmentWriter::create(
        Buffer::default(),
        opts,
        full_info.clone(),
        vec![track],
        None,
        Some(attachments()),
        None,
    )
    .unwrap();
    writer
        .write_frame(Frame {
            codec_state: Some(vec![1]),
            ..frame(0, 0, 10)
        })
        .unwrap();
    let file = File::parse(writer.finish(full_info, None, Some(tags("A"))).unwrap());

    let header = &file.index.ebml_header;
    assert_eq!(header.text_of(ids::DOC_TYPE), Some("webm"));
    assert_eq!(header.uint_of(ids::EBML_MAX_ID_LENGTH), Some(4));
    assert_eq!(header.uint_of(ids::EBML_MAX_SIZE_LENGTH), Some(8));

    fn assert_webm(element: &Element) {
        let def = crate::matroska::schema::def(element.id).unwrap();
        assert!(def.webm, "{}", def.name);
        element.children().iter().for_each(assert_webm);
    }
    for entry in &file.index.entries {
        let element = &file.data[entry.pos as usize..];
        assert_webm(&decode_element(element, 0).unwrap());
    }
    let info = file.get(ids::INFO).unwrap();
    assert_eq!(info.text_of(ids::TITLE), Some("title"));
    assert_eq!(file.entry(0).text_of(ids::LANGUAGE), Some("jpn"));
    assert_eq!(file.get(ids::ATTACHMENTS), None);
    assert!(file.records[0].simple);
}

#[test]
fn the_doc_type_version_covers_the_newest_element() {
    let newest = crate::matroska::schema::ELEMENTS
        .iter()
        .max_by_key(|def| def.min_version)
        .unwrap();
    let nested = Element::master(
        ids::TRACKS,
        vec![Element::master(
            ids::TRACK_ENTRY,
            vec![Element::binary(newest.id, [])],
        )],
    );
    assert_eq!(layout::doc_type_version([]), 4);
    assert_eq!(layout::doc_type_version([&info()]), 4);
    assert_eq!(
        layout::doc_type_version([&info(), &nested]),
        newest.min_version.max(4)
    );
}
