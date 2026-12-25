//! Rewrites files made by mkvmerge in place and lets other tools judge the result.

mod common;

use std::fs::{File, OpenOptions};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;

use bdtools::ebml::Element;
use bdtools::error::Error;
use bdtools::matroska::cluster::{BlockRecord, ClusterReader};
use bdtools::matroska::index::{ParseMode, SegmentIndex, index_segment};
use bdtools::matroska::load::load_merged;
use bdtools::matroska::rewrite::{apply, plan_replace};
use bdtools::matroska::schema::{ElementId, ids};
use bdtools::matroska::{cues, info};

const TAGS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Tags>
  <Tag>
    <Targets/>
    <Simple><Name>ARTIST</Name><String>Someone</String></Simple>
  </Tag>
</Tags>
"#;

/// `ref.mkv` with chapters, global tags and an attachment.
fn rich_mkv() -> PathBuf {
    common::ref_mkv();
    common::chapters_xml();
    common::subs_srt();
    common::text_file("tags.xml", TAGS_XML);
    common::media(
        "rich.mkv",
        "mkvmerge",
        &[
            "-q",
            "-o",
            common::OUT,
            "--chapters",
            "chapters.xml",
            "--global-tags",
            "tags.xml",
            "--attach-file",
            "subs.srt",
            "ref.mkv",
        ],
    )
}

/// A copy of a sample that is edited in place.
struct Edited {
    path: PathBuf,
    file: File,
    index: SegmentIndex,
    blocks: Vec<BlockRecord>,
}

impl Edited {
    fn new(sample: &Path, name: &str, mode: ParseMode) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::copy(sample, &path).unwrap();
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let index = index_segment(&mut file, mode).unwrap();
        let blocks = blocks(&path, &index);
        Self {
            path,
            file,
            index,
            blocks,
        }
    }

    fn load(&mut self, id: ElementId) -> Option<Element> {
        load_merged(&mut self.file, &self.index, id).unwrap()
    }

    fn replace(&mut self, id: ElementId, new: Option<&Element>) {
        let plan = plan_replace(&self.index, id, new).unwrap();
        apply(&mut self.file, &mut self.index, plan).unwrap();
        assert_eq!(self.load(id).as_ref(), new);
        self.check();
    }

    fn path(&self) -> &str {
        self.path.to_str().unwrap()
    }

    fn identify(&self) -> serde_json::Value {
        serde_json::from_str(&common::run("mkvmerge", &["-J", self.path()])).unwrap()
    }

    /// Reads the file with this library and with other tools.
    fn check(&self) {
        let full = index_segment(&mut File::open(&self.path).unwrap(), ParseMode::Full).unwrap();
        for entry in &self.index.entries {
            assert!(full.entries.contains(entry), "{entry:?}");
        }
        assert_eq!(full.seek_heads, self.index.seek_heads);
        assert_eq!(blocks(&self.path, &full), self.blocks, "the frames changed");
        self.check_cues(&full);

        let json = self.identify();
        assert_eq!(json["warnings"].as_array().unwrap().len(), 0, "{json}");
        assert_eq!(json["errors"].as_array().unwrap().len(), 0, "{json}");
        // These return 1 for a warning.
        self.remux();
        common::run("mkvinfo", &["-a", self.path()]);
        let decoder = Command::new(common::tool("ffmpeg"))
            .args([
                "-nostdin",
                "-v",
                "error",
                "-i",
                self.path(),
                "-f",
                "null",
                "-",
            ])
            .output()
            .unwrap();
        assert!(decoder.status.success());
        assert_eq!(String::from_utf8_lossy(&decoder.stderr), "");
    }

    /// Lets mkvmerge read the whole file. It cannot write to /dev/null without a warning.
    fn remux(&self) {
        let out = self.path.with_extension("remuxed");
        common::run(
            "mkvmerge",
            &["-q", "-o", out.to_str().unwrap(), self.path()],
        );
        std::fs::remove_file(out).unwrap();
    }

    /// Every cue has to point at the block with its time.
    fn check_cues(&self, index: &SegmentIndex) {
        let mut file = File::open(&self.path).unwrap();
        let cues = load_merged(&mut file, index, ids::CUES).unwrap().unwrap();
        let cues = cues::list(&cues);
        assert!(!cues.is_empty());
        for cue in cues {
            let cluster = index.data_start + cue.cluster_position;
            let entry = index.entries.iter().find(|entry| entry.pos == cluster);
            let entry = entry.expect("a Cluster at the cue");
            assert_eq!(entry.id, ids::CLUSTER);
            let block_pos = entry.data_pos() + cue.relative_position.unwrap();
            let block = self.blocks.iter().find(|block| {
                block.track == cue.track && block.timestamp == cue.time as i64 * 1_000_000
            });
            assert_eq!(block.unwrap().block_pos, block_pos);
        }
    }

    /// Another editor must be able to work with the result.
    fn finish(self) {
        let path = self.path();
        common::run("mkvpropedit", &[path, "--edit", "info", "--set", "title=Y"]);
        let json = self.identify();
        assert_eq!(json["container"]["properties"]["title"], "Y");
        self.remux();
        std::fs::remove_file(&self.path).unwrap();
    }
}

fn blocks(path: &Path, index: &SegmentIndex) -> Vec<BlockRecord> {
    let file = BufReader::new(File::open(path).unwrap());
    let mut reader = ClusterReader::new(file, index, 1_000_000).unwrap();
    let mut blocks = Vec::new();
    while let Some(block) = reader.next().unwrap() {
        blocks.push(block);
    }
    blocks
}

fn with_title(info: &Element, title: &str) -> Element {
    let mut info = info.clone();
    info.set(Element::text(ids::TITLE, title));
    info
}

#[test]
fn info_of_every_size_can_be_written() {
    let mut file = Edited::new(&common::ref_mkv(), "rewrite-info.mkv", ParseMode::Full);
    let len = file.index.file_len;
    let original = file.load(ids::INFO).unwrap();
    let mut shorter = original.clone();
    shorter.remove_all(ids::DATE_UTC);
    let new_uuid = {
        let mut info = original.clone();
        info.set(Element::binary(ids::SEGMENT_UUID, [7; 16]));
        info
    };
    for new in [
        &shorter,
        &new_uuid,
        &with_title(&original, "A few bytes more"),
    ] {
        file.replace(ids::INFO, Some(new));
        assert_eq!(file.index.file_len, len);
    }
    let json = file.identify();
    assert_eq!(json["container"]["properties"]["title"], "A few bytes more");

    // Too large for the space in front of the Clusters.
    let long = "x".repeat(5000);
    file.replace(ids::INFO, Some(&with_title(&original, &long)));
    assert!(file.index.file_len > len);
    let json = file.identify();
    assert_eq!(json["container"]["properties"]["title"], long.as_str());
    assert_eq!(
        info::duration(&file.load(ids::INFO).unwrap()),
        info::duration(&original)
    );
    // Back into the front; the space at the end is given back.
    file.replace(ids::INFO, Some(&original));
    assert_eq!(file.index.file_len, len);
    file.finish();
}

/// Removes, adds and changes everything that can be changed, in one session.
fn edit_everything(name: &str, mode: ParseMode) {
    let mut file = Edited::new(&rich_mkv(), name, mode);
    let before = file.identify();
    let [info, tracks, tags, chapters, attachments] = [
        ids::INFO,
        ids::TRACKS,
        ids::TAGS,
        ids::CHAPTERS,
        ids::ATTACHMENTS,
    ]
    .map(|id| file.load(id).unwrap());

    file.replace(ids::INFO, Some(&with_title(&info, "One")));
    let mut named = tracks.clone();
    named.children_mut()[0].set(Element::text(ids::NAME, "n".repeat(3000)));
    file.replace(ids::TRACKS, Some(&named));
    file.replace(ids::TAGS, None);
    file.replace(ids::CHAPTERS, None);
    file.replace(ids::ATTACHMENTS, None);
    let json = file.identify();
    assert_eq!(json["container"]["properties"]["title"], "One");
    let name = json["tracks"][0]["properties"]["track_name"].as_str();
    assert_eq!(name.map(str::len), Some(3000));
    for list in ["chapters", "attachments", "global_tags", "track_tags"] {
        assert_eq!(json[list].as_array().unwrap().len(), 0, "{list}");
    }

    let mut larger = attachments.clone();
    larger.children_mut()[0].set(Element::binary(ids::FILE_DATA, vec![b'a'; 100_000]));
    file.replace(ids::ATTACHMENTS, Some(&larger));
    file.replace(ids::CHAPTERS, Some(&chapters));
    file.replace(ids::TAGS, Some(&tags));
    file.replace(ids::TRACKS, Some(&tracks));
    let json = file.identify();
    assert_eq!(json["attachments"][0]["size"], 100_000);
    for list in ["chapters", "global_tags"] {
        assert_ne!(json[list].as_array().unwrap().len(), 0, "{list}");
        assert_eq!(json[list], before[list]);
    }
    assert!(json["tracks"][0]["properties"]["track_name"].is_null());

    file.replace(ids::ATTACHMENTS, Some(&attachments));
    file.replace(ids::INFO, Some(&with_title(&info, &"Two".repeat(2000))));
    file.finish();
}

#[test]
fn everything_can_be_edited_with_a_full_index() {
    edit_everything("rewrite-full.mkv", ParseMode::Full);
}

#[test]
fn everything_can_be_edited_with_a_fast_index() {
    edit_everything("rewrite-fast.mkv", ParseMode::Fast);
}

#[test]
fn an_outdated_plan_is_refused() {
    let mut file = Edited::new(&common::ref_mkv(), "rewrite-stale.mkv", ParseMode::Full);
    let info = file.load(ids::INFO).unwrap();
    let plan = plan_replace(&file.index, ids::INFO, Some(&with_title(&info, "A"))).unwrap();
    file.replace(ids::INFO, Some(&with_title(&info, "B")));
    let result = apply(&mut file.file, &mut file.index, plan);
    assert!(matches!(result, Err(Error::Invalid(_))));
    file.check();
    std::fs::remove_file(&file.path).unwrap();
}
