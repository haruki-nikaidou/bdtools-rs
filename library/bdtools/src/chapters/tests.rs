use std::sync::atomic::AtomicBool;

use super::*;
use crate::context::AppInfo;
use crate::lang::Normalize;
use crate::matroska::chapters::{atoms, displays, editions};
use crate::matroska::tags::chapter_uids;

/// Loads a chapter file with the given content.
fn load_bytes(content: &[u8], opts: &ChapterLoad) -> Result<Loaded, Error> {
    let langs = Tables::builtin();
    let cancel = AtomicBool::new(false);
    let mut ctx = Context {
        langs: &langs,
        uids: UidSource::Seeded(1),
        cancel: &cancel,
        now: None,
        app: AppInfo::default(),
    };
    let name = format!("bdtools-chapters-{:x}", UidSource::Os.next_u64());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, content).unwrap();
    let loaded = load(&path, opts, &mut ctx);
    std::fs::remove_file(&path).unwrap();
    loaded
}

fn load_atom(content: &str, opts: &ChapterLoad) -> Result<Element, Error> {
    let text = format!(
        "<?xml version=\"1.0\"?>\n<Chapters><EditionEntry><ChapterAtom>{content}</ChapterAtom>\
         </EditionEntry></Chapters>"
    );
    let loaded = load_bytes(text.as_bytes(), opts)?;
    Ok(first_atom(&loaded).clone())
}

fn first_atom(loaded: &Loaded) -> &Element {
    editions(&loaded.chapters).flat_map(atoms).next().unwrap()
}

#[test]
fn every_format_is_detected() {
    let xml = "\u{FEFF}<?XML version='1.0'?><Chapters><EditionEntry><ChapterAtom>\
               <ChapterTimeStart>00:00:01</ChapterTimeStart></ChapterAtom></EditionEntry></Chapters>";
    let bookmarks: Vec<u8> = "\u{FEFF}[Bookmark]\n0=1000*x*\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let files: [&[u8]; 5] = [
        b"\r\nCHAPTER01=00:00:01.000\nCHAPTER01NAME=x\n",
        b"REM x\nFILE \"a\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:01:00\n",
        b";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1\nSTART=1\n",
        &bookmarks,
        xml.as_bytes(),
    ];
    for file in files {
        let loaded = load_bytes(file, &ChapterLoad::default()).unwrap();
        let start = first_atom(&loaded).uint_of(ids::CHAPTER_TIME_START);
        assert_eq!(start, Some(1_000_000_000));
    }
    let err = load_bytes(b"\nhello", &ChapterLoad::default()).unwrap_err();
    assert_eq!(err.to_string(), "unknown chapter file format");
}

#[test]
fn playlists_are_read_with_generated_names() {
    let playlist =
        include_bytes!("../../../bdinfo/tests/fixtures/MultiPlaylist/BDMV/PLAYLIST/00002.mpls");
    let opts = ChapterLoad {
        name_template: Some("<NUM:3> <START>".to_owned()),
        ..ChapterLoad::default()
    };
    let loaded = load_bytes(playlist, &opts).unwrap();
    let mut names = Vec::new();
    for atom in editions(&loaded.chapters).flat_map(atoms) {
        let display = displays(atom).next().unwrap();
        names.push(display.text_of(ids::CHAP_STRING).unwrap());
    }
    assert_eq!(
        names,
        [
            "001 00:00:00",
            "002 00:00:10",
            "003 00:00:20",
            "004 00:10:20",
            "005 00:20:20",
            "006 00:25:20",
        ]
    );
    assert!(matches!(
        load_bytes(&playlist[..100], &opts),
        Err(Error::Disc(_))
    ));
}

#[test]
fn missing_uids_are_generated_and_others_kept() {
    let content = "<ChapterUID>0</ChapterUID><ChapterTimeStart>00:00:00</ChapterTimeStart>\
                   <ChapterAtom><ChapterTimeStart>00:00:00</ChapterTimeStart></ChapterAtom>\
                   <ChapterAtom><ChapterUID>5</ChapterUID>\
                   <ChapterTimeStart>00:00:00</ChapterTimeStart></ChapterAtom>";
    let atom = load_atom(content, &ChapterLoad::default()).unwrap();
    assert_eq!(atom.find_all(ids::CHAPTER_UID).count(), 1);
    let uids: Vec<u64> = std::iter::once(&atom)
        .chain(atoms(&atom))
        .map(|atom| atom.uint_of(ids::CHAPTER_UID).unwrap())
        .collect();
    assert!(uids[0] != 0 && uids[1] != 0 && uids[0] != uids[1]);
    assert_eq!(uids[2], 5);
}

#[test]
fn incomplete_chapters_are_rejected() {
    let opts = ChapterLoad::default();
    assert!(load_atom("<ChapterUID>1</ChapterUID>", &opts).is_err());
    let time = "<ChapterTimeStart>00:00:00</ChapterTimeStart>";
    assert!(load_atom(&format!("{time}<ChapterDisplay/>"), &opts).is_err());
    assert!(load_atom(&format!("{time}<ChapterAtom/>"), &opts).is_err());
}

#[test]
fn a_file_without_chapters_has_no_edition() {
    let loaded = load_bytes(b";FFMETADATA1\ntitle=x\n", &ChapterLoad::default()).unwrap();
    assert!(loaded.chapters.children().is_empty());
}

#[test]
fn names_get_languages() {
    let german = Language {
        ietf: "de-AT".to_owned(),
        iso639_2: "ger".to_owned(),
    };
    let cases = [
        (None, true, "eng", Some("en")),
        (Some(german.clone()), true, "ger", Some("de-AT")),
        (Some(german), false, "ger", None),
    ];
    let file = b"CHAPTER01=00:00:00.000\nCHAPTER01NAME=\xDCber\n";
    for (language, write_ietf, legacy, ietf) in cases {
        let opts = ChapterLoad {
            charset: Some("ISO-8859-1".to_owned()),
            language,
            languages: LanguageRules {
                normalize: Normalize::Canonical,
                write_ietf,
            },
            ..ChapterLoad::default()
        };
        let loaded = load_bytes(file, &opts).unwrap();
        let display = displays(first_atom(&loaded)).next().unwrap();
        assert_eq!(display.text_of(ids::CHAP_STRING), Some("Über"));
        assert_eq!(display.text_of(ids::CHAP_LANGUAGE), Some(legacy));
        assert_eq!(display.text_of(ids::CHAP_LANGUAGE_BCP47), ietf);
    }
}

#[test]
fn tags_of_a_cue_sheet_point_to_its_chapters() {
    let file = b"TITLE a\nFILE x WAVE\nTRACK 01 AUDIO\nTITLE b\nINDEX 01 00:00:00\n";
    let opts = ChapterLoad {
        cue_name_format: Some("%N %t".to_owned()),
        ..ChapterLoad::default()
    };
    let loaded = load_bytes(file, &opts).unwrap();
    let atom = first_atom(&loaded);
    let display = displays(atom).next().unwrap();
    assert_eq!(display.text_of(ids::CHAP_STRING), Some("01 b"));
    let [_, track] = &loaded.tags[..] else {
        panic!("expected 2 tags, got {}", loaded.tags.len());
    };
    assert_eq!(chapter_uids(track).next(), atom.uint_of(ids::CHAPTER_UID));
    let simple = track.find(ids::SIMPLE_TAG).unwrap();
    assert_eq!(simple.text_of(ids::TAG_LANGUAGE), Some("und"));
}
