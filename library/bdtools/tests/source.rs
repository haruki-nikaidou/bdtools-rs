//! `bdtools::source` on files made by mkvmerge and FFmpeg, checked against what those tools say.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use bdtools::context::{AppInfo, Context};
use bdtools::error::Error;
use bdtools::lang::Tables;
use bdtools::matroska::chapters::atom_count;
use bdtools::matroska::schema::ids;
use bdtools::matroska::tags;
use bdtools::matroska::track::{self, TrackKind};
use bdtools::mux::options::{InputSpec, TrackOptions, TrackSel};
use bdtools::report::Reporter;
use bdtools::rng::UidSource;
use bdtools::source::{self, OpenPurpose, Source, SourceFrame};
use common::OUT;
use serde_json::Value as Json;

/// The properties of a track that `identify` has to show.
const TRACK_PROPERTIES: [&str; 22] = [
    "codec_id",
    "codec_private_length",
    "default_duration",
    "default_track",
    "enabled_track",
    "forced_track",
    "flag_commentary",
    "flag_hearing_impaired",
    "flag_original",
    "flag_text_descriptions",
    "flag_visual_impaired",
    "language",
    "language_ietf",
    "number",
    "uid",
    "track_name",
    "pixel_dimensions",
    "display_dimensions",
    "audio_channels",
    "audio_sampling_frequency",
    "audio_bits_per_sample",
    "minimum_timestamp",
];

const CONTAINER_PROPERTIES: [&str; 7] = [
    "date_utc",
    "duration",
    "muxing_application",
    "segment_uid",
    "timestamp_scale",
    "title",
    "writing_application",
];

/// Fails the test on a warning.
struct NoWarnings;

impl Reporter for NoWarnings {
    fn info(&mut self, _: &str) {}
    fn warn(&mut self, msg: &str) {
        panic!("{msg}");
    }
    fn progress(&mut self, _: u64, _: u64) {}
}

fn input(path: &Path) -> InputSpec {
    InputSpec {
        paths: vec![path.to_owned()],
        ..InputSpec::default()
    }
}

fn try_open(input: &InputSpec) -> Result<Box<dyn Source>, Error> {
    let langs = Tables::builtin();
    let cancel = AtomicBool::new(false);
    let mut ctx = Context {
        langs: &langs,
        uids: UidSource::Seeded(1),
        cancel: &cancel,
        now: None,
        app: AppInfo::default(),
    };
    source::open(input, OpenPurpose::Identify, &mut ctx, &mut NoWarnings)
}

fn open(path: &Path) -> Box<dyn Source> {
    try_open(&input(path)).unwrap()
}

fn read_all(source: &mut dyn Source) -> Vec<SourceFrame> {
    std::iter::from_fn(|| source.read().unwrap()).collect()
}

/// H.264, AAC and zlib-compressed subtitles with everything else a file can have.
fn full_mkv() -> PathBuf {
    common::ref_mkv();
    common::subs_srt();
    common::chapters_xml();
    common::text_file(
        "global_tags.xml",
        "<?xml version=\"1.0\"?>\n<Tags><Tag><Targets/><Simple><Name>ARTIST</Name>\
         <String>Someone</String></Simple></Tag></Tags>\n",
    );
    #[rustfmt::skip]
    let args = [
        "-q", "-o", OUT, "--disable-lacing", "--title", "A title",
        "--chapters", "chapters.xml", "--global-tags", "global_tags.xml",
        "--attachment-description", "The subtitles", "--attach-file", "subs.srt",
        "--language", "0:ja", "--track-name", "0:Picture", "--display-dimensions", "0:640x360",
        "--hearing-impaired-flag", "0", "--visual-impaired-flag", "0:0", "--original-flag", "0",
        "--text-descriptions-flag", "0", "--commentary-flag", "0:0", "--forced-display-flag", "0",
        "--track-enabled-flag", "1:0", "--default-track-flag", "1:0",
        "ref.mkv",
        "--language", "0:zh-Hant-TW", "--compression", "0:zlib", "subs.srt",
    ];
    common::media("source_full.mkv", "mkvmerge", &args)
}

fn laced_mkv() -> PathBuf {
    common::avc_aac_mp4();
    common::media("laced.mkv", "mkvmerge", &["-q", "-o", OUT, "avc_aac.mp4"])
}

fn vp9_opus_webm() -> PathBuf {
    common::avc_aac_mp4();
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-i", "avc_aac.mp4",
        "-c:v", "libvpx-vp9", "-deadline", "realtime", "-c:a", "libopus", OUT,
    ];
    common::media("vp9_opus.webm", "ffmpeg", &args)
}

fn all_media() -> [PathBuf; 4] {
    [common::ref_mkv(), full_mkv(), laced_mkv(), vp9_opus_webm()]
}

fn assert_properties(actual: &[(String, Json)], expected: &Json, names: &[&str]) {
    for name in names {
        let value = actual.iter().find(|(other, _)| other == name);
        let value = value.map(|(_, value)| value);
        assert_eq!(value, expected.get(name), "{name}");
    }
}

#[test]
fn files_are_described_like_mkvmerge_does() {
    for path in all_media() {
        let source = open(&path);
        let json = common::run("mkvmerge", &["-J", path.to_str().unwrap()]);
        let json: Json = serde_json::from_str(&json).unwrap();
        let container = source.container();
        assert_eq!(container.format, json["container"]["type"]);
        assert_properties(
            &container.properties,
            &json["container"]["properties"],
            &CONTAINER_PROPERTIES,
        );
        let expected = json["tracks"].as_array().unwrap();
        assert_eq!(source.tracks().len(), expected.len());
        for (track, expected) in source.tracks().iter().zip(expected) {
            assert!(track.supported);
            assert_eq!(track.tid, expected["id"]);
            assert_eq!(track.codec_label, expected["codec"]);
            let kind = match track.kind {
                TrackKind::Video => "video",
                TrackKind::Audio => "audio",
                TrackKind::Subtitle => "subtitles",
                TrackKind::Button => "buttons",
            };
            assert_eq!(kind, expected["type"]);
            assert_properties(
                &track.properties,
                &expected["properties"],
                &TRACK_PROPERTIES,
            );
        }
        assert_eq!(
            container.attachments.len(),
            json["attachments"].as_array().unwrap().len()
        );
    }
}

#[test]
fn everything_but_the_frames_is_taken_from_the_file() {
    let source = open(&full_mkv());
    let container = source.container();
    assert_eq!(container.title.as_deref(), Some("A title"));
    assert_eq!(atom_count(container.chapters.as_ref().unwrap()), 4);
    let global_tags = container.global_tags.iter();
    let artists: Vec<&str> = global_tags
        .filter_map(|tag| tags::string_of(tag, "ARTIST"))
        .collect();
    assert_eq!(artists, ["Someone"]);
    // mkvmerge writes statistics for every track.
    let tids: Vec<u64> = container.track_tags.iter().map(|&(tid, _)| tid).collect();
    assert_eq!(tids, [0, 1, 2]);
    let [attachment] = &container.attachments[..] else {
        panic!("{} attachments", container.attachments.len());
    };
    assert_eq!(attachment.name, "subs.srt");
    assert_eq!(attachment.description.as_deref(), Some("The subtitles"));
    assert_eq!(attachment.data, std::fs::read(common::subs_srt()).unwrap());

    let [video, audio, subtitles] = source.tracks() else {
        panic!("{} tracks", source.tracks().len());
    };
    assert_eq!(video.name.as_deref(), Some("Picture"));
    assert_eq!(video.language.as_ref().unwrap().iso639_2, "jpn");
    assert_eq!(subtitles.language.as_ref().unwrap().ietf, "zh-Hant-TW");
    assert_eq!(track::pixel_dimensions(&video.entry), Some((320, 240)));
    assert!(track::codec_private(&video.entry).is_some());
    for track in [video, audio, subtitles] {
        assert!(track.uid.is_some());
        assert_eq!(track::number(&track.entry), None);
        assert_eq!(track::uid(&track.entry), None);
    }
    assert_eq!(
        audio.flags,
        [(ids::FLAG_DEFAULT, 0), (ids::FLAG_ENABLED, 0)]
    );
    assert!(video.flags.contains(&(ids::FLAG_COMMENTARY, 0)));
    assert!(video.flags.contains(&(ids::FLAG_ORIGINAL, 1)));
}

/// The packets of ffprobe as (track ID, milliseconds, size, key).
fn packets(path: &Path) -> Vec<(u64, f64, usize, bool)> {
    let entries = "packet=stream_index,pts_time,size,flags";
    let path = path.to_str().unwrap();
    let args = ["-v", "error", "-show_entries", entries, "-of", "json", path];
    let json: Json = serde_json::from_str(&common::run("ffprobe", &args)).unwrap();
    let packets = json["packets"].as_array().unwrap().iter();
    packets
        .map(|packet| {
            let text = |key: &str| packet[key].as_str().unwrap();
            (
                packet["stream_index"].as_u64().unwrap(),
                text("pts_time").parse::<f64>().unwrap() * 1000.0,
                text("size").parse().unwrap(),
                text("flags").contains('K'),
            )
        })
        .collect()
}

#[test]
fn frames_are_the_packets_of_ffprobe() {
    for path in all_media() {
        let mut source = open(&path);
        let frames = read_all(source.as_mut());
        let (done, total) = source.position();
        assert_eq!((done, total), (total, path.metadata().unwrap().len()));
        let packets = packets(&path);
        assert_eq!(frames.len(), packets.len(), "{}", path.display());
        for track in source.tracks() {
            // FFmpeg already takes the delay off.
            let delay = track::codec_delay(&track.entry) as f64 / 1e6;
            let frames = frames.iter().filter(|frame| frame.tid == track.tid);
            let packets = packets.iter().filter(|packet| packet.0 == track.tid);
            for (SourceFrame { frame, sort_ts, .. }, packet) in frames.zip(packets) {
                assert_eq!(frame.timestamp, *sort_ts);
                let difference = frame.timestamp as f64 / 1e6 - delay - packet.1;
                assert!(difference.abs() <= 1.0, "{} {packet:?}", frame.timestamp);
                assert_eq!((frame.data.len(), frame.keyframe), (packet.2, packet.3));
            }
        }
    }
}

#[test]
fn compressed_subtitles_are_restored() {
    let mut source = open(&full_mkv());
    source.select(&[2]).unwrap();
    let frames = read_all(source.as_mut());
    let texts: Vec<&str> = frames
        .iter()
        .map(|frame| std::str::from_utf8(&frame.frame.data).unwrap())
        .collect();
    assert_eq!(texts.len(), 2);
    assert_eq!(texts[0], "Hello");
    assert!(texts[1].starts_with("<i>Zwei</i>") && texts[1].ends_with("空"));
    assert_eq!(frames[1].frame.duration, Some(1_250_000_000));
    assert!(frames.iter().all(|frame| frame.tid == 2));
}

#[test]
fn files_in_pieces_are_read_as_one() {
    let whole = common::ref_mkv();
    let data = std::fs::read(&whole).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let parts = data.split_at(data.len() / 2);
    let paths = [("source-1", parts.0), ("source-2", parts.1)].map(|(name, part)| {
        let path = dir.join(name);
        std::fs::write(&path, part).unwrap();
        path
    });
    let input = InputSpec {
        paths: paths.to_vec(),
        ..InputSpec::default()
    };
    let frames = read_all(try_open(&input).unwrap().as_mut());
    assert_eq!(frames, read_all(open(&whole).as_mut()));
}

#[test]
fn inputs_that_cannot_be_opened_say_why() {
    let mpls = common::text_file("fake.MPLS", "MPLS0200");
    let iso = common::text_file("fake.iso", "");
    let directory = common::media_dir();
    for path in [&mpls, &iso, &directory] {
        let result = try_open(&input(path)).err();
        assert!(matches!(result, Some(Error::Disc(_))), "{result:?}");
    }
    let result = try_open(&input(&common::avc_aac_mp4())).err();
    assert!(matches!(result, Some(Error::Unsupported(_))), "{result:?}");
    let missing = try_open(&input(Path::new("no-such-file.mkv"))).err();
    assert!(matches!(missing, Some(Error::Io(_))), "{missing:?}");

    let mut with_option = input(&common::ref_mkv());
    let options = TrackOptions {
        reduce_to_core: true,
        ..TrackOptions::default()
    };
    with_option.tracks.push((TrackSel::Id(1), options));
    let error = try_open(&with_option).err().unwrap().to_string();
    assert!(
        error.contains("--reduce-to-core needs the FFmpeg reader"),
        "{error}"
    );
}
