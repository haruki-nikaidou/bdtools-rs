use serde_json::json;

use super::*;
use crate::matroska::schema::ids;
use crate::source::{Attachment, SourceTrack};
use crate::tags::statistics::TrackStatistics;

fn track(tid: u64, kind: TrackKind, supported: bool, codec: &str) -> SourceTrack {
    SourceTrack {
        tid,
        kind,
        supported,
        codec_id: String::new(),
        codec_label: codec.to_owned(),
        entry: Element::master(ids::TRACK_ENTRY, vec![]),
        uid: None,
        language: None,
        name: None,
        flags: vec![],
        properties: vec![
            ("number".to_owned(), (tid + 1).into()),
            ("codec_id".to_owned(), "X".into()),
        ],
    }
}

fn simple(children: Vec<Element>) -> Element {
    Element::master(ids::SIMPLE_TAG, children)
}

fn tag(simples: usize) -> Element {
    // The nested tag does not count.
    let simple_tags = (0..simples).map(|_| simple(vec![simple(vec![])]));
    Element::master(ids::TAG, simple_tags.collect())
}

fn atom(children: Vec<Element>) -> Element {
    Element::master(ids::CHAPTER_ATOM, children)
}

fn edition(atoms: Vec<Element>) -> Element {
    Element::master(ids::EDITION_ENTRY, atoms)
}

fn tracks() -> Vec<SourceTrack> {
    vec![
        track(0, TrackKind::Video, true, "AVC"),
        track(1, TrackKind::Audio, true, "AAC"),
        track(2, TrackKind::Subtitle, true, "SRT"),
        track(3, TrackKind::Button, false, "X, track type 33"),
    ]
}

/// Statistics that share their Tag with one other tag, the way mkvmerge writes them.
fn mixed_statistics() -> Element {
    let mut tag = TrackStatistics::default().to_tag(7, "app", None);
    let name = Element::text(ids::TAG_NAME, "ARTIST");
    tag.children_mut().push(simple(vec![name]));
    tag
}

fn container() -> ContainerInfo {
    let attachment = |name: &str, description: Option<&str>, uid, data: &[u8]| Attachment {
        name: name.to_owned(),
        mime: "font/ttf".to_owned(),
        description: description.map(str::to_owned),
        uid,
        data: data.to_owned(),
    };
    ContainerInfo {
        format: "Matroska".to_owned(),
        chapters: Some(Element::master(
            ids::CHAPTERS,
            vec![
                edition(vec![atom(vec![atom(vec![])]), atom(vec![])]),
                edition(vec![atom(vec![])]),
            ],
        )),
        global_tags: vec![tag(1), tag(2)],
        track_tags: vec![
            (2, tag(1)),
            (0, tag(2)),
            (1, TrackStatistics::default().to_tag(7, "app", None)),
            (0, tag(2)),
            (0, mixed_statistics()),
        ],
        attachments: vec![
            attachment("a.ttf", Some("A font"), Some(u64::MAX), b"12345"),
            attachment("b.ttf", None, None, b""),
        ],
        properties: vec![
            ("title".to_owned(), "T".into()),
            ("duration".to_owned(), 5.into()),
        ],
        ..ContainerInfo::default()
    }
}

#[test]
fn text_has_a_line_for_everything() {
    assert_eq!(
        text::render("a b.mkv", &container(), &tracks(), None),
        "\
File 'a b.mkv': container: Matroska
Track ID 0: video (AVC)
Track ID 1: audio (AAC)
Track ID 2: subtitles (SRT)
Track ID 3: buttons (X, track type 33)
Attachment ID 1: type 'font/ttf', size 5 bytes, file name 'a.ttf'
Attachment ID 2: type 'font/ttf', size 0 bytes, file name 'b.ttf'
Chapters: 3 entries
Global tags: 3 entries
Tags for track ID 0: 5 entries
Tags for track ID 2: 1 entries
"
    );
}

#[test]
fn a_listing_follows_the_container() {
    let container = ContainerInfo {
        format: "Blu-ray disc".to_owned(),
        ..ContainerInfo::default()
    };
    assert_eq!(
        text::render("disc", &container, &[], Some("#  Name\n1  00000.MPLS\n")),
        "File 'disc': container: Blu-ray disc\n#  Name\n1  00000.MPLS\n"
    );
}

#[test]
fn json_has_the_keys_of_the_schema_in_order() {
    let warnings = ["careful".to_owned()];
    let json = json::render("a.mkv", &container(), &tracks()[2..], &warnings);
    assert_eq!(
        json::to_text(&json),
        r#"{
  "identification_format_version": 20,
  "file_name": "a.mkv",
  "container": {
    "recognized": true,
    "supported": true,
    "type": "Matroska",
    "properties": {
      "title": "T",
      "duration": 5
    }
  },
  "tracks": [
    {
      "id": 2,
      "type": "subtitles",
      "codec": "SRT",
      "properties": {
        "number": 3,
        "codec_id": "X"
      }
    },
    {
      "id": 3,
      "type": "buttons",
      "codec": "X, track type 33",
      "properties": {
        "number": 4,
        "codec_id": "X"
      },
      "supported": false
    }
  ],
  "attachments": [
    {
      "id": 1,
      "file_name": "a.ttf",
      "content_type": "font/ttf",
      "description": "A font",
      "size": 5,
      "properties": {
        "uid": 18446744073709551615
      }
    },
    {
      "id": 2,
      "file_name": "b.ttf",
      "content_type": "font/ttf",
      "description": "",
      "size": 0,
      "properties": {}
    }
  ],
  "chapters": [
    {
      "num_entries": 3
    }
  ],
  "global_tags": [
    {
      "num_entries": 3
    }
  ],
  "track_tags": [
    {
      "track_id": 0,
      "num_entries": 5
    },
    {
      "track_id": 2,
      "num_entries": 1
    }
  ],
  "errors": [],
  "warnings": [
    "careful"
  ]
}
"#
    );
}

#[test]
fn an_input_without_content_has_empty_lists() {
    let container = ContainerInfo {
        format: "Matroska".to_owned(),
        chapters: Some(Element::master(ids::CHAPTERS, vec![edition(vec![])])),
        global_tags: vec![tag(0)],
        track_tags: vec![(0, tag(0))],
        ..ContainerInfo::default()
    };
    assert_eq!(
        text::render("a", &container, &[], None),
        "File 'a': container: Matroska\n"
    );
    let json = json::render("a", &container, &[], &[]);
    for key in [
        "tracks",
        "attachments",
        "chapters",
        "global_tags",
        "track_tags",
    ] {
        assert_eq!(json[key], json!([]), "{key}");
    }
}
