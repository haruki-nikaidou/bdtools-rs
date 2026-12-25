//! `bdtools::identify` next to `mkvmerge` describing the same files.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use bdtools::context::{AppInfo, Context};
use bdtools::error::Error;
use bdtools::identify::{Format, Outcome, identify};
use bdtools::lang::Tables;
use bdtools::mux::options::InputSpec;
use bdtools::report::Reporter;
use bdtools::rng::UidSource;
use common::OUT;
use serde_json::Value as Json;

/// What mkvmerge shows and this library does not. Names that start with `tag_` are left out, too.
const ONLY_MKVMERGE: [&str; 10] = [
    "/container/properties/container_type",
    "/container/properties/date_local",
    "/container/properties/is_providing_timestamps",
    "/tracks/properties/codec_private_data",
    "/tracks/properties/content_encoding_algorithms",
    "/tracks/properties/display_unit",
    "/tracks/properties/encoding",
    "/tracks/properties/num_index_entries",
    "/tracks/properties/packetizer",
    "/tracks/properties/text_subtitles",
];

#[derive(Default)]
struct Warnings(Vec<String>);

impl Reporter for Warnings {
    fn info(&mut self, _: &str) {}
    fn warn(&mut self, msg: &str) {
        self.0.push(msg.to_owned());
    }
    fn progress(&mut self, _: u64, _: u64) {}
}

/// The result, the output and the warnings.
fn run(path: &Path, format: Format) -> (Result<Outcome, Error>, String, Vec<String>) {
    let input = InputSpec {
        paths: vec![path.to_owned()],
        ..InputSpec::default()
    };
    let mut ctx = Context {
        langs: &Tables::builtin(),
        uids: UidSource::Seeded(1),
        cancel: &AtomicBool::new(false),
        now: None,
        app: AppInfo::default(),
    };
    let mut warnings = Warnings::default();
    let mut out = Vec::new();
    let result = identify(&input, format, &mut ctx, &mut warnings, &mut out);
    (result, String::from_utf8(out).unwrap(), warnings.0)
}

/// Two editions, nested chapters, tags with nested ones, tags of a track and an attachment with a
/// description.
fn tagged_mkv() -> PathBuf {
    common::ref_mkv();
    common::subs_srt();
    let simple = |name: &str, nested: &str| {
        format!("<Simple><Name>{name}</Name><String>x</String>{nested}</Simple>")
    };
    let (a, b) = (simple("A", &simple("NESTED", "")), simple("B", ""));
    common::text_file(
        "identify_tags.xml",
        &format!("<?xml version=\"1.0\"?>\n<Tags><Tag>{a}{b}</Tag><Tag>{b}</Tag></Tags>\n"),
    );
    let atom = |uid: u32, nested: &str| {
        format!(
            "<ChapterAtom><ChapterUID>{uid}</ChapterUID>\
             <ChapterTimeStart>00:00:0{uid}</ChapterTimeStart>{nested}</ChapterAtom>"
        )
    };
    common::text_file(
        "identify_chapters.xml",
        &format!(
            "<?xml version=\"1.0\"?>\n<Chapters><EditionEntry>{}{}</EditionEntry>\
             <EditionEntry>{}</EditionEntry></Chapters>\n",
            atom(1, &atom(2, "")),
            atom(3, ""),
            atom(4, "")
        ),
    );
    #[rustfmt::skip]
    let args = [
        "-q", "-o", OUT, "--title", "A title",
        "--chapters", "identify_chapters.xml", "--global-tags", "identify_tags.xml",
        "--attachment-description", "The subtitles", "--attach-file", "subs.srt",
        "--tags", "1:identify_tags.xml", "ref.mkv", "subs.srt",
    ];
    common::media("identify.mkv", "mkvmerge", &args)
}

fn all_media() -> [PathBuf; 3] {
    [common::ref_mkv(), common::rich_mkv(), tagged_mkv()]
}

/// Fails unless both have the same values, except for what [`ONLY_MKVMERGE`] names.
fn assert_same(ours: &Json, theirs: &Json, path: &str) {
    match (ours, theirs) {
        (Json::Object(ours), Json::Object(theirs)) => {
            for (key, value) in ours {
                let path = format!("{path}/{key}");
                let other = theirs.get(key);
                assert_same(value, other.unwrap_or_else(|| panic!("{path}")), &path);
            }
            for key in theirs.keys().filter(|key| !ours.contains_key(*key)) {
                let path = format!("{path}/{key}");
                assert!(
                    ONLY_MKVMERGE.contains(&&*path) || key.starts_with("tag_"),
                    "{path} is missing"
                );
            }
        }
        (Json::Array(ours), Json::Array(theirs)) => {
            assert_eq!(ours.len(), theirs.len(), "{path}");
            for (ours, theirs) in ours.iter().zip(theirs) {
                assert_same(ours, theirs, path);
            }
        }
        _ => assert_eq!(ours, theirs, "{path}"),
    }
}

#[test]
fn json_has_the_keys_and_values_of_mkvmerge() {
    for path in all_media() {
        let (result, ours, warnings) = run(&path, Format::Json);
        assert_eq!(result.unwrap(), Outcome::Recognized);
        assert_eq!(warnings, [""; 0]);
        let theirs = common::run("mkvmerge", &["-J", path.to_str().unwrap()]);
        let [ours, theirs] = [ours, theirs].map(|text| serde_json::from_str(&text).unwrap());
        assert_same(&ours, &theirs, "");
    }
}

#[test]
fn text_has_the_lines_of_mkvmerge() {
    for path in all_media() {
        let (result, ours, _) = run(&path, Format::Text);
        assert_eq!(result.unwrap(), Outcome::Recognized);
        let theirs = common::run("mkvmerge", &["--identify", path.to_str().unwrap()]);
        // mkvmerge adds the description of attachments and knows the singular.
        let theirs = theirs
            .replace(", description 'The subtitles'", "")
            .replace(": 1 entry\n", ": 1 entries\n");
        assert_eq!(ours, theirs);
    }
}

#[test]
fn an_unknown_format_is_not_an_error() {
    let path = common::text_file("identify_unknown.txt", "Just text.\n");
    let name = path.to_str().unwrap();
    let (result, text, _) = run(&path, Format::Text);
    assert_eq!(result.unwrap(), Outcome::Unrecognized);
    assert_eq!(text, format!("File '{name}' has unknown type.\n"));

    let (result, json, _) = run(&path, Format::Json);
    assert_eq!(result.unwrap(), Outcome::Unrecognized);
    let theirs = common::run("mkvmerge", &["-J", name]);
    let [json, theirs] = [json, theirs].map(|text| serde_json::from_str::<Json>(&text).unwrap());
    assert_eq!(json, theirs);
}

#[test]
fn unreadable_files_are_errors_in_both_formats() {
    let damaged = Path::new(env!("CARGO_TARGET_TMPDIR")).join("identify-damaged.mkv");
    std::fs::write(&damaged, b"\x1A\x45\xDF\xA3garbage").unwrap();
    for path in [damaged, "no-such-file.mkv".into()] {
        let (result, text, _) = run(&path, Format::Text);
        let message = result.unwrap_err().to_string();
        assert_eq!(text, "");
        let (result, json, _) = run(&path, Format::Json);
        assert_eq!(result.unwrap_err().to_string(), message);
        let json: Json = serde_json::from_str(&json).unwrap();
        assert_eq!(json["errors"], serde_json::json!([message]));
        assert_eq!(json.get("container"), None);
    }
}

#[test]
fn warnings_are_reported_and_listed() {
    // A Cluster cut in the middle ends the search for the first timestamps.
    let data = std::fs::read(common::ref_mkv()).unwrap();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("identify-cut.mkv");
    std::fs::write(&path, &data[..data.len() / 2]).unwrap();
    let (result, json, warnings) = run(&path, Format::Json);
    assert_eq!(result.unwrap(), Outcome::Recognized);
    let json: Json = serde_json::from_str(&json).unwrap();
    assert!(!warnings.is_empty());
    assert_eq!(json["warnings"], serde_json::json!(warnings));
    assert_eq!(json["errors"], serde_json::json!([]));
}
