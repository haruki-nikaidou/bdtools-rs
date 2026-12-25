//! Files that common tools do not write, built byte by byte.

use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::context::AppInfo;
use crate::lang::Tables;
use crate::matroska::test_segment::{bytes, file, known};
use crate::rng::UidSource;

#[derive(Default)]
struct Warnings(Vec<String>);

impl Reporter for Warnings {
    fn info(&mut self, _: &str) {}
    fn warn(&mut self, msg: &str) {
        self.0.push(msg.to_owned());
    }
    fn progress(&mut self, _: u64, _: u64) {}
}

fn open_bytes(data: Vec<u8>, purpose: OpenPurpose) -> (MatroskaSource, Vec<String>) {
    let langs = Tables::builtin();
    let cancel = AtomicBool::new(false);
    let ctx = Context {
        langs: &langs,
        uids: UidSource::Seeded(1),
        cancel: &cancel,
        now: None,
        app: AppInfo::default(),
    };
    let mut warnings = Warnings::default();
    let reader = Box::new(Cursor::new(data));
    let source = MatroskaSource::open(reader, purpose, &ctx, &mut warnings).unwrap();
    (source, warnings.0)
}

/// The tracks have the number 10 + tid and the UID 100 + tid.
fn tracks(entries: Vec<(u64, Vec<Element>)>) -> Element {
    let entries = (0..).zip(entries).map(|(tid, (track_type, mut others))| {
        others.push(Element::uint(ids::TRACK_NUMBER, 10 + tid));
        others.push(Element::uint(ids::TRACK_UID, 100 + tid));
        others.push(Element::uint(ids::TRACK_TYPE, track_type));
        Element::master(ids::TRACK_ENTRY, others)
    });
    Element::master(ids::TRACKS, entries.collect())
}

fn encodings(children: Vec<Element>) -> Element {
    let encoding = Element::master(ids::CONTENT_ENCODING, children);
    Element::master(ids::CONTENT_ENCODINGS, vec![encoding])
}

fn segment(parts: Vec<Element>) -> Vec<u8> {
    let parts: Vec<Vec<u8>> = parts.iter().map(bytes).collect();
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    file(known, &parts)
}

fn read_all(source: &mut MatroskaSource) -> Vec<SourceFrame> {
    std::iter::from_fn(|| source.read().unwrap()).collect()
}

#[test]
fn unusable_tracks_keep_their_id() {
    let encrypted = encodings(vec![Element::uint(ids::CONTENT_ENCODING_TYPE, 1)]);
    let codec = |id: &str| Element::text(ids::CODEC_ID, id);
    let data = segment(vec![tracks(vec![
        (2, vec![codec("A_AC3"), encrypted]),
        (33, vec![codec("X_META")]),
        (2, vec![codec("A_AC3")]),
    ])]);
    let (mut source, _) = open_bytes(data, OpenPurpose::Identify);
    let seen: Vec<(u64, bool, &str)> = source
        .tracks()
        .iter()
        .map(|track| (track.tid, track.supported, &*track.codec_label))
        .collect();
    let expected = [
        (0, false, "AC-3"),
        (1, false, "X_META, track type 33"),
        (2, true, "AC-3"),
    ];
    assert_eq!(seen, expected);
    assert!(matches!(source.select(&[0]), Err(Error::Unsupported(_))));
    assert!(matches!(source.select(&[2, 3]), Err(Error::Invalid(_))));
    source.select(&[2]).unwrap();
    assert!(read_all(&mut source).is_empty());
}

#[test]
fn laced_blocks_become_frames() {
    let stripped = Element::master(
        ids::CONTENT_COMPRESSION,
        vec![
            Element::uint(ids::CONTENT_COMP_ALGO, 3),
            Element::binary(ids::CONTENT_COMP_SETTINGS, *b"ab"),
        ],
    );
    // Scope 3: frames and CodecPrivate.
    let scope = Element::uint(ids::CONTENT_ENCODING_SCOPE, 3);
    let entry = vec![
        encodings(vec![scope, stripped]),
        Element::binary(ids::CODEC_PRIVATE, *b"P"),
        Element::uint(ids::DEFAULT_DURATION, 20_000_000),
        Element::uint(ids::FLAG_LACING, 1),
        Element::uint(ids::MAX_BLOCK_ADDITION_ID, 1),
        Element::text(ids::NAME, "name"),
    ];
    let more = Element::master(
        ids::BLOCK_MORE,
        vec![Element::binary(ids::BLOCK_ADDITIONAL, [7])],
    );
    // Track 10, tick 5, two frames of one byte.
    let block = [0x8A, 0, 5, 0x04, 1, b'c', b'd'];
    let group = Element::master(
        ids::BLOCK_GROUP,
        vec![
            Element::binary(ids::BLOCK, block),
            Element::master(ids::BLOCK_ADDITIONS, vec![more]),
            Element::int(ids::DISCARD_PADDING, 9),
            Element::binary(ids::CODEC_STATE, [8]),
        ],
    );
    let cluster = Element::master(
        ids::CLUSTER,
        vec![
            Element::uint(ids::TIMESTAMP, 100),
            // A track that does not exist.
            Element::binary(ids::SIMPLE_BLOCK, [0x81, 0, 0, 0x80, 1]),
            group,
        ],
    );
    let data = segment(vec![tracks(vec![(2, entry)]), cluster]);
    let len = data.len() as u64;
    let (mut source, _) = open_bytes(data, OpenPurpose::Mux);
    let expected = Element::master(
        ids::TRACK_ENTRY,
        vec![
            Element::binary(ids::CODEC_PRIVATE, *b"abP"),
            Element::uint(ids::DEFAULT_DURATION, 20_000_000),
            Element::uint(ids::MAX_BLOCK_ADDITION_ID, 1),
            Element::uint(ids::TRACK_TYPE, 2),
        ],
    );
    assert_eq!(source.tracks()[0].entry, expected);
    assert!(source.position().0 < len);

    let frames = read_all(&mut source);
    assert_eq!(source.position(), (len, len));
    let first = SourceFrame {
        tid: 0,
        sort_ts: 105_000_000,
        frame: Frame {
            track: 0,
            timestamp: 105_000_000,
            duration: Some(20_000_000),
            keyframe: true,
            discardable: false,
            data: b"abc".to_vec(),
            additions: vec![(1, vec![7])],
            discard_padding: None,
            codec_state: Some(vec![8]),
        },
    };
    let second = SourceFrame {
        tid: 0,
        sort_ts: 125_000_000,
        frame: Frame {
            timestamp: 125_000_000,
            data: b"abd".to_vec(),
            additions: vec![],
            discard_padding: Some(9),
            codec_state: None,
            ..first.frame.clone()
        },
    };
    assert_eq!(frames, [first, second]);
}

#[test]
fn tags_go_to_the_tracks_they_name() {
    let tag = |uids: &[u64]| {
        let uids = uids
            .iter()
            .map(|&uid| Element::uint(ids::TAG_TRACK_UID, uid));
        Element::master(
            ids::TAG,
            vec![Element::master(ids::TARGETS, uids.collect())],
        )
    };
    let tags = [&[][..], &[0], &[101], &[999], &[101, 100]].map(tag);
    let data = segment(vec![
        tracks(vec![(1, vec![]), (2, vec![])]),
        Element::master(ids::TAGS, tags.to_vec()),
    ]);
    let (source, _) = open_bytes(data, OpenPurpose::Mux);
    let container = source.container();
    assert_eq!(container.global_tags, tags[..2]);
    assert_eq!(
        container.track_tags,
        [(1, tag(&[101])), (1, tag(&[101])), (0, tag(&[100]))]
    );
}

#[test]
fn languages_fall_back_from_the_tag_to_the_code_to_english() {
    let language = |elements: Vec<Element>| {
        let data = segment(vec![tracks(vec![(1, elements)])]);
        let (source, warnings) = open_bytes(data, OpenPurpose::Mux);
        let language = source.tracks()[0].language.clone();
        (language.map(|language| language.ietf), warnings.len())
    };
    let ietf = |tag: &str| Element::text(ids::LANGUAGE_BCP47, tag);
    let code = |code: &str| Element::text(ids::LANGUAGE, code);
    let found = |tag: &str| Some(tag.to_owned());
    assert_eq!(language(vec![]), (found("en"), 0));
    assert_eq!(language(vec![code("ger")]), (found("de"), 0));
    let both = vec![code("chi"), ietf("zh-Hant-TW")];
    assert_eq!(language(both), (found("zh-Hant-TW"), 0));
    let bad_tag = vec![code("jpn"), ietf("?")];
    assert_eq!(language(bad_tag), (found("ja"), 1));
    assert_eq!(language(vec![code("???")]), (None, 1));
}

#[test]
fn the_smallest_timestamp_is_looked_for_in_the_first_seconds() {
    let cluster = |ms: u64, block: [u8; 5]| {
        Element::master(
            ids::CLUSTER,
            vec![
                Element::uint(ids::TIMESTAMP, ms),
                Element::binary(ids::SIMPLE_BLOCK, block),
            ],
        )
    };
    let mut data = segment(vec![
        tracks(vec![(1, vec![]), (17, vec![]), (17, vec![])]),
        cluster(100, [0x8A, 0, 0, 0x80, 1]),
        cluster(80, [0x8A, 0, 0, 0x00, 1]),
        cluster(10_100, [0x8B, 0, 0, 0x80, 1]),
        cluster(10_101, [0x8C, 0, 0, 0x80, 1]),
    ]);
    let minimums = |source: &MatroskaSource| -> Vec<Option<i64>> {
        let tracks = source.tracks().iter();
        let minimum = |track: &SourceTrack| {
            let mut properties = track.properties.iter();
            let (_, value) = properties.find(|(name, _)| name == "minimum_timestamp")?;
            value.as_i64().map(|ns| ns / 1_000_000)
        };
        tracks.map(minimum).collect()
    };
    let (source, warnings) = open_bytes(data.clone(), OpenPurpose::Identify);
    assert_eq!(minimums(&source), [Some(80), Some(10_100), None]);
    assert!(warnings.is_empty());
    let (source, _) = open_bytes(data.clone(), OpenPurpose::Mux);
    assert_eq!(minimums(&source), [None; 3]);

    // A file that ends in the middle can still be described.
    data.truncate(data.len() - 21);
    let (source, warnings) = open_bytes(data, OpenPurpose::Identify);
    assert_eq!(minimums(&source), [Some(80), None, None]);
    assert_eq!(warnings.len(), 1);
}

#[test]
fn matroska_is_recognized_by_its_doc_type() {
    let header = |children| bytes(&Element::master(ids::EBML, children));
    let doc_type = |data: Vec<u8>| super::doc_type(Cursor::new(data)).unwrap();
    let named = |name| header(vec![Element::text(ids::DOC_TYPE, name)]);
    assert_eq!(doc_type(named("webm")).as_deref(), Some("webm"));
    assert_eq!(doc_type(named("other")).as_deref(), Some("other"));
    assert_eq!(doc_type(header(vec![])).as_deref(), Some("matroska"));
    assert_eq!(doc_type(b"RIFF....".to_vec()), None);
    assert_eq!(doc_type(vec![0x1A, 0x45]), None);
    assert_eq!(doc_type(vec![]), None);
}
