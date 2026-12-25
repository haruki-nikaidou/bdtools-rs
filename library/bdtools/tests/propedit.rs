//! `bdtools::propedit` on copies of real files: references between headers, and what must not be
//! written.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use bdtools::context::{AppInfo, Context};
use bdtools::ebml::Element;
use bdtools::error::Error;
use bdtools::lang::{LanguageRules, Tables};
use bdtools::matroska::index::{ParseMode, index_segment};
use bdtools::matroska::load::load_merged;
use bdtools::matroska::schema::{ElementId, ids};
use bdtools::matroska::{chapters, tags, track};
use bdtools::propedit::selector::{AttachmentSelector, EditSelector, TagSelector, TrackSelector};
use bdtools::propedit::{Action, AttachmentOptions, Change, Job, Outcome, propedit};
use bdtools::report::Reporter;
use bdtools::rng::UidSource;

#[derive(Default)]
struct Messages {
    info: Vec<String>,
    warnings: Vec<String>,
}

impl Reporter for Messages {
    fn info(&mut self, msg: &str) {
        self.info.push(msg.to_owned());
    }

    fn warn(&mut self, msg: &str) {
        self.warnings.push(msg.to_owned());
    }

    fn progress(&mut self, _done: u64, _total: u64) {}
}

fn copy(sample: &Path, name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, std::fs::read(sample).unwrap()).unwrap();
    path
}

fn run(path: &Path, actions: Vec<Action>) -> (Result<Outcome, Error>, Messages) {
    let job = Job {
        parse_mode: ParseMode::Fast,
        actions,
        languages: LanguageRules::default(),
        chapter_charset: None,
        legacy_font_mime_types: false,
    };
    let mut messages = Messages::default();
    let mut ctx = Context {
        langs: &Tables::builtin(),
        uids: UidSource::Seeded(1),
        cancel: &AtomicBool::new(false),
        now: None,
        app: AppInfo::default(),
    };
    let result = propedit(path, &job, &mut ctx, &mut messages);
    (result, messages)
}

fn load(path: &Path, id: ElementId) -> Element {
    let mut file = std::fs::File::open(path).unwrap();
    let index = index_segment(&mut file, ParseMode::Full).unwrap();
    let element = load_merged(&mut file, &index, id).unwrap();
    element.unwrap_or_else(|| Element::master(id, vec![]))
}

fn set(track: Option<u64>, name: &str, value: &str) -> Action {
    Action::Edit {
        selector: track.map_or(EditSelector::Info, |n| {
            EditSelector::Track(TrackSelector::Position(n))
        }),
        changes: vec![Change::Set {
            name: name.to_owned(),
            value: value.to_owned(),
        }],
    }
}

fn uids(path: &Path) -> Vec<u64> {
    track::entries(&load(path, ids::TRACKS))
        .filter_map(track::uid)
        .collect()
}

/// The tracks that the statistics tags belong to, in the order of the tags.
fn tagged_tracks(path: &Path) -> Vec<u64> {
    tags::entries(&load(path, ids::TAGS))
        .flat_map(tags::track_uids)
        .collect()
}

#[test]
fn references_follow_a_changed_track_uid() {
    let path = copy(&common::rich_mkv(), "propedit-uids.mkv");
    let xml = common::text_file(
        "chapter-of-a-track.xml",
        "<?xml version=\"1.0\"?>\n<Chapters><EditionEntry><ChapterAtom>\
         <ChapterTimeStart>00:00:00.0</ChapterTimeStart>\
         <ChapterTrack><ChapterTrackNumber>41</ChapterTrackNumber></ChapterTrack>\
         </ChapterAtom></EditionEntry></Chapters>\n",
    );
    let (result, _) = run(
        &path,
        vec![
            Action::AddTrackStatistics,
            Action::Chapters(Some(xml)),
            set(Some(1), "track-uid", "41"),
            set(Some(2), "track-uid", "42"),
        ],
    );
    assert_eq!(result.unwrap(), Outcome::Changed);
    assert_eq!(uids(&path), [41, 42]);
    assert_eq!(tagged_tracks(&path), [41, 42]);

    // Both change at once: every reference has to follow its own track.
    let swap = vec![
        set(Some(1), "track-uid", "42"),
        set(Some(2), "track-uid", "41"),
    ];
    assert_eq!(run(&path, swap).0.unwrap(), Outcome::Changed);
    assert_eq!(uids(&path), [42, 41]);
    assert_eq!(tagged_tracks(&path), [42, 41]);
    let chapter_list = load(&path, ids::CHAPTERS);
    let edition = chapters::editions(&chapter_list).next().unwrap();
    let atom = chapters::atoms(edition).next().unwrap();
    let chapter_track = atom.find(ids::CHAPTER_TRACK).unwrap();
    assert_eq!(chapter_track.uint_of(ids::CHAPTER_TRACK_UID), Some(42));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_changed_track_number_is_a_warning() {
    let path = copy(&common::ref_mkv(), "propedit-number.mkv");
    let (result, messages) = run(&path, vec![set(Some(2), "track-number", "7")]);
    assert_eq!(result.unwrap(), Outcome::Changed);
    assert_eq!(messages.warnings.len(), 1);
    std::fs::remove_file(path).unwrap();
}

/// Runs a job that has to fail, checks that not a single byte changed and returns the message.
fn assert_refused(path: &Path, actions: Vec<Action>) -> String {
    let before = std::fs::read(path).unwrap();
    let description = format!("{actions:?}");
    let (result, messages) = run(path, actions);
    assert_eq!(messages.info, ["Analyzing the file."]);
    assert!(std::fs::read(path).unwrap() == before, "{description}");
    result.expect_err(&description).to_string()
}

#[test]
fn a_wrong_step_leaves_the_file_untouched() {
    let path = copy(&common::rich_mkv(), "propedit-refused.mkv");
    let missing = || PathBuf::from("no-such-file");
    let options = |uid| AttachmentOptions {
        uid,
        ..AttachmentOptions::default()
    };
    for wrong in [
        set(Some(3), "name", "x"),
        set(Some(1), "channels", "2"),
        set(Some(2), "pixel-width", "2"),
        set(Some(1), "title", "x"),
        set(Some(1), "flag-default", "maybe"),
        set(Some(1), "language", "nonsense"),
        set(Some(1), "track-uid", "0"),
        set(Some(1), "track-number", "2"),
        Action::Tags {
            selector: TagSelector::Track(TrackSelector::Uid(1)),
            file: None,
        },
        Action::Tags {
            selector: TagSelector::All,
            file: Some(missing()),
        },
        Action::Chapters(Some(missing())),
        // Not a chapter file.
        Action::Chapters(Some(common::subs_srt())),
        Action::DeleteAttachment(AttachmentSelector::Id(2)),
        Action::ReplaceAttachment {
            selector: AttachmentSelector::Id(1),
            file: missing(),
            options: options(None),
        },
        Action::UpdateAttachment {
            selector: AttachmentSelector::Id(1),
            options: options(Some(0)),
        },
    ] {
        assert_refused(&path, vec![set(None, "title", "x"), wrong]);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn nothing_is_written_unless_everything_can_be() {
    // With a size field of only 3 bytes the Segment can be edited in place, but not grow beyond
    // 2 MiB.
    let data = std::fs::read(common::ref_mkv()).unwrap();
    let index = index_segment(&mut std::io::Cursor::new(&data), ParseMode::Full).unwrap();
    let segment = usize::try_from(index.segment_pos).unwrap();
    let size = index.segment_size.unwrap();
    assert!((1 << 14..1 << 21).contains(&size));
    let mut narrow = data[..segment + 4].to_vec();
    bdtools::ebml::write_size(&mut narrow, size, Some(3));
    narrow.extend(&data[usize::try_from(index.data_start).unwrap()..]);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("propedit-narrow.mkv");
    std::fs::write(&path, &narrow).unwrap();

    let large = Path::new(env!("CARGO_TARGET_TMPDIR")).join("propedit-large.bin");
    std::fs::write(&large, vec![0; 2 << 20]).unwrap();
    let attach = Action::AddAttachment(bdtools::attachment::AttachmentSpec {
        path: large.clone(),
        ..Default::default()
    });
    // The title fits, and so would the first write; the attachment does not.
    let message = assert_refused(&path, vec![set(None, "title", "x"), attach]);
    assert_eq!(message, "segment size field too small");
    assert_eq!(
        run(&path, vec![set(None, "title", "x")]).0.unwrap(),
        Outcome::Changed
    );
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(large).unwrap();
}

#[test]
fn a_file_without_changes_does_not_have_to_be_writable() {
    let path = copy(&common::rich_mkv(), "propedit-read-only.mkv");
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    let name = Action::UpdateAttachment {
        selector: AttachmentSelector::Id(1),
        options: AttachmentOptions {
            name: Some("subs.srt".to_owned()),
            ..AttachmentOptions::default()
        },
    };
    let (result, messages) = run(&path, vec![name, set(Some(1), "language", "und")]);
    assert_eq!(result.unwrap(), Outcome::Unchanged);
    assert_eq!(messages.info, ["Analyzing the file.", "Nothing to change."]);
    std::fs::remove_file(path).unwrap();
}
