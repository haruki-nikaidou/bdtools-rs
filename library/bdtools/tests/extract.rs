//! `bdtools::extract` on generated files, checked against FFmpeg and mkvextract.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use bdtools::chapters::xml::DOCUMENT as CHAPTERS;
use bdtools::ebml::Element;
use bdtools::error::Error;
use bdtools::extract::{
    self, AttachmentOutput, ChapterFormat, Destination, ParseMode, TrackJob, TrackMode, TrackOutput,
};
use bdtools::lang::{Language, Tables};
use bdtools::report::Reporter;
use bdtools::tags::xml::DOCUMENT as TAGS;
use bdtools::xml::{Document, read_relative_to};
use common::OUT;

#[derive(Default)]
struct Messages {
    warnings: Vec<String>,
}

impl Reporter for Messages {
    fn info(&mut self, _msg: &str) {}

    fn warn(&mut self, msg: &str) {
        self.warnings.push(msg.to_owned());
    }

    fn progress(&mut self, done: u64, total: u64) {
        assert!(done <= total, "{done} of {total}");
    }
}

/// An empty directory for the files of one test.
fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("extract-{name}"));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn job(outputs: &[(u64, &Path)]) -> TrackJob {
    TrackJob {
        outputs: outputs_of(outputs),
        mode: TrackMode::Container,
        charset: None,
        cuesheet: false,
        parse_mode: ParseMode::Fast,
    }
}

fn outputs_of(outputs: &[(u64, &Path)]) -> Vec<TrackOutput> {
    outputs
        .iter()
        .map(|&(tid, path)| TrackOutput {
            tid,
            path: path.to_owned(),
        })
        .collect()
}

/// Extracts tracks and returns the warnings.
fn extract_tracks(src: &Path, job: &TrackJob) -> Result<Vec<String>, Error> {
    bdtools::av::init(0);
    let mut messages = Messages::default();
    extract::tracks(src, job, &Tables::builtin(), &mut messages)?;
    Ok(messages.warnings)
}

/// The MD5 of the decoded track.
fn decoded(path: &Path, stream: usize) -> String {
    let map = format!("0:{stream}");
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-i", text(path), "-map", &map,
        "-fps_mode", "passthrough", "-f", "md5", "-",
    ];
    common::run("ffmpeg", &args)
}

/// What mkvextract writes for `mode` and the output `id:path`.
fn mkvextract(src: &Path, args: &[&str], id: u64, path: &Path) -> Vec<u8> {
    let output = format!("{id}:{}", text(path));
    let args = [&[text(src)], args, &[output.as_str()]].concat();
    common::run("mkvextract", &args);
    fs::read(path).unwrap()
}

/// One second of video or audio in Matroska, encoded by ffmpeg.
fn sample(name: &str, source: &str, encoder: &[&str]) -> PathBuf {
    let start = ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", source];
    let name = format!("extract-{name}.mkv");
    media_with(
        &name,
        &[&start[..], encoder, &["-f", "matroska", OUT]].concat(),
    )
}

fn media_with(name: &str, args: &[&str]) -> PathBuf {
    common::media(name, "ffmpeg", args)
}

const VIDEO: &str = "testsrc2=size=160x120:rate=24000/1001:duration=1";
const AUDIO: &str = "sine=frequency=440:sample_rate=48000:duration=1.6";

#[test]
fn video_tracks_decode_like_the_source() {
    let dir = directory("video");
    let rows: [(&str, &[&str], &str); 9] = [
        ("avc", &["-c:v", "libx264", "-bf", "2"], "h264"),
        (
            "hevc",
            &["-c:v", "libx265", "-x265-params", "log-level=none"],
            "hevc",
        ),
        ("vvc", &["-c:v", "libvvenc"], "vvc"),
        ("mpeg1", &["-c:v", "mpeg1video"], "m1v"),
        ("mpeg2", &["-c:v", "mpeg2video", "-bf", "2"], "m2v"),
        ("vp8", &["-c:v", "libvpx"], "ivf"),
        ("vp9", &["-c:v", "libvpx-vp9"], "ivf"),
        ("av1", &["-c:v", "libsvtav1"], "ivf"),
        ("theora", &["-c:v", "libtheora"], "ogv"),
    ];
    for (name, encoder, extension) in rows {
        let src = sample(name, VIDEO, encoder);
        let out = dir.join(name).with_extension(extension);
        assert_eq!(extract_tracks(&src, &job(&[(0, &out)])).unwrap(), [""; 0]);
        assert_eq!(decoded(&out, 0), decoded(&src, 0), "{name}");
    }
}

#[test]
fn an_avi_track_keeps_its_codec_tag_and_frame_rate() {
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", VIDEO,
        "-c:v", "mpeg4", "-vtag", "XVID", OUT,
    ];
    media_with("extract-xvid.avi", &args);
    let args = ["-q", "-o", OUT, "extract-xvid.avi"];
    let src = common::media("extract-vfw.mkv", "mkvmerge", &args);
    let out = directory("avi").join("a.avi");
    extract_tracks(&src, &job(&[(0, &out)])).unwrap();
    assert_eq!(decoded(&out, 0), decoded(&src, 0));
    #[rustfmt::skip]
    let args = [
        "-v", "error", "-count_packets", "-of", "csv=p=0",
        "-show_entries", "stream=codec_tag_string,r_frame_rate,nb_read_packets", text(&out),
    ];
    assert_eq!(common::run("ffprobe", &args).trim(), "XVID,24000/1001,24");
}

#[test]
fn audio_tracks_decode_like_the_source() {
    let dir = directory("audio");
    let rows: [(&str, &[&str], &str); 13] = [
        ("dts", &["-c:a", "dca", "-strict", "-2"], "dts"),
        ("truehd", &["-c:a", "truehd", "-strict", "-2"], "thd"),
        ("mlp", &["-c:a", "mlp", "-strict", "-2"], "mlp"),
        ("flac", &["-c:a", "flac"], "flac"),
        ("tta", &["-c:a", "tta"], "tta"),
        ("wavpack", &["-c:a", "wavpack"], "wv"),
        ("alac", &["-c:a", "alac"], "caf"),
        ("opus", &["-c:a", "libopus"], "opus"),
        ("s16le", &["-c:a", "pcm_s16le"], "wav"),
        ("s16be", &["-c:a", "pcm_s16be"], "wav"),
        ("s24be", &["-c:a", "pcm_s24be"], "w64"),
        ("s32be", &["-c:a", "pcm_s32be"], "wav"),
        ("f32le", &["-c:a", "pcm_f32le"], "wav"),
    ];
    for (name, encoder, extension) in rows {
        let src = sample(name, AUDIO, encoder);
        let out = dir.join(name).with_extension(extension);
        assert_eq!(extract_tracks(&src, &job(&[(0, &out)])).unwrap(), [""; 0]);
        assert_eq!(decoded(&out, 0), decoded(&src, 0), "{name}");
    }
    let magic = &fs::read(dir.join("s24be.w64")).unwrap()[..4];
    assert_eq!(magic, b"riff");
}

/// Ogg stores the end of the track in samples, which Matroska has rounded to milliseconds.
#[test]
fn vorbis_decodes_like_the_source_up_to_the_last_millisecond() {
    let dir = directory("vorbis");
    let src = sample("vorbis", AUDIO, &["-c:a", "libvorbis"]);
    let out = dir.join("out.ogg");
    extract_tracks(&src, &job(&[(0, &out)])).unwrap();
    let samples = |path: &Path| {
        let pcm = dir.join("pcm");
        #[rustfmt::skip]
        let args = ["-nostdin", "-v", "error", "-y", "-i", text(path), "-f", "s16le", text(&pcm)];
        common::run("ffmpeg", &args);
        fs::read(pcm).unwrap()
    };
    let (expected, written) = (samples(&src), samples(&out));
    let common_len = expected.len().min(written.len());
    assert!(expected[..common_len] == written[..common_len]);
    assert!(expected.len().abs_diff(written.len()) <= 48 * 2);
}

/// These formats cannot say which samples are padding, so the decoded length differs from that of
/// the source.
#[test]
fn elementary_audio_streams_equal_those_of_mkvextract() {
    let dir = directory("elementary");
    let rows: [(&str, &[&str]); 5] = [
        ("aac", &["-c:a", "aac"]),
        ("ac3", &["-c:a", "ac3"]),
        ("eac3", &["-c:a", "eac3"]),
        ("mp2", &["-c:a", "mp2"]),
        ("mp3", &["-c:a", "libmp3lame"]),
    ];
    for (name, encoder) in rows {
        sample(name, AUDIO, encoder);
        // Remuxed for lacing and header stripping or zlib, which must be undone.
        let input = format!("extract-{name}.mkv");
        let args = ["-q", "-o", OUT, "--compression", "0:zlib", &input];
        let src = common::media(&format!("extract-{name}-zlib.mkv"), "mkvmerge", &args);
        let out = dir.join(name);
        extract_tracks(&src, &job(&[(0, &out)])).unwrap();
        let expected = mkvextract(&src, &["tracks"], 0, &dir.join("expected"));
        assert!(fs::read(&out).unwrap() == expected, "{name}");
    }
}

#[test]
fn several_tracks_are_extracted_in_one_run() {
    let dir = directory("several");
    let src = common::extract_mkv();
    let [video, audio, subs] = ["v.h264", "a.aac", "s.srt"].map(|name| dir.join(name));
    let mut job = job(&[(2, &subs), (0, &video), (1, &audio)]);
    job.parse_mode = ParseMode::Full;
    extract_tracks(&src, &job).unwrap();
    assert_eq!(decoded(&video, 0), decoded(&src, 0));
    let expected = mkvextract(&src, &["tracks"], 1, &dir.join("expected"));
    assert!(fs::read(&audio).unwrap() == expected);
    let expected = fs::read_to_string(common::subs_srt()).unwrap();
    // mkvmerge stores line breaks as CR LF.
    let written = fs::read_to_string(&subs).unwrap().replace('\r', "");
    assert_eq!(written.trim(), expected.trim());

    // The AAC of a file without a codec delay also decodes the same.
    let src = common::ref_mkv();
    job.outputs = outputs_of(&[(0, &video), (1, &audio)]);
    extract_tracks(&src, &job).unwrap();
    assert_eq!(decoded(&video, 0), decoded(&src, 0));
    assert_eq!(decoded(&audio, 0), decoded(&src, 1));
}

#[test]
fn text_subtitles_are_written_in_their_formats() {
    common::subs_srt();
    let dir = directory("text");
    let rows = [
        (
            "ass",
            "matroska",
            "ass",
            "Dialogue: 0,0:00:02.00,0:00:03.25,Default,",
        ),
        (
            "webvtt",
            "matroska",
            "vtt",
            "00:02.000 --> 00:03.250\n<i>Zwei</i>\n",
        ),
        (
            "webvtt",
            "webm",
            "vtt",
            "00:02.000 --> 00:03.250\n<i>Zwei</i>\n",
        ),
    ];
    for (encoder, container, extension, expected) in rows {
        #[rustfmt::skip]
        let args = [
            "-nostdin", "-v", "error", "-y", "-i", "subs.srt",
            "-c:s", encoder, "-f", container, OUT,
        ];
        let src = media_with(&format!("extract-{encoder}-{container}.mkv"), &args);
        let out = dir.join("subs").with_extension(extension);
        extract_tracks(&src, &job(&[(0, &out)])).unwrap();
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains(expected), "{encoder} in {container}:\n{text}");
        assert!(text.contains("Zeilen: 空"), "{text}");
    }
}

#[test]
fn old_subtitle_codec_ids_are_known() {
    let dir = directory("ids");
    let src = dir.join("ids.mkv");
    fs::copy(common::extract_mkv(), &src).unwrap();
    let out = dir.join("out.srt");
    let set = "codec-id=S_TEXT/ASCII";
    let args = ["-q", text(&src), "--edit", "track:s1", "--set", set];
    common::run("mkvpropedit", &args);
    extract_tracks(&src, &job(&[(2, &out)])).unwrap();
    let written = fs::read_to_string(&out).unwrap();
    assert!(
        written.starts_with("1\n00:00:00,500 --> 00:00:01,500\nHello\n"),
        "{written}"
    );
}

#[test]
fn text_is_converted_to_another_character_set() {
    let dir = directory("charset");
    let [subs, video] = ["s.srt", "v.h264"].map(|name| dir.join(name));
    let mut job = job(&[(2, &subs), (0, &video)]);
    job.charset = Some("shift_jis".to_owned());
    let src = common::extract_mkv();
    assert_eq!(extract_tracks(&src, &job).unwrap(), [""; 0]);
    let written = fs::read(&subs).unwrap();
    assert!(written.windows(10).any(|part| part == b"Zeilen: \x8B\xF3"));
    // Only text is converted.
    assert_eq!(decoded(&video, 0), decoded(&src, 0));

    job.charset = Some("iso-8859-1".to_owned());
    let warnings = extract_tracks(&src, &job).unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("track 2: "), "{warnings:?}");
    assert!(fs::read_to_string(&subs).unwrap().contains("Zeilen: ?\n"));

    for charset in ["utf-16", "klingon"] {
        job.charset = Some(charset.to_owned());
        assert!(extract_tracks(&src, &job).is_err(), "{charset}");
    }
}

/// Two PGS subtitles, a small one and one that needs several packs as a VobSub, at 0.5 s and 2 s.
fn pgs_sup() -> PathBuf {
    let mut sup = Vec::new();
    push_picture(&mut sup, 45_000, 0, 16, 8);
    push_end(&mut sup, 135_000, 1);
    push_picture(&mut sup, 180_000, 2, 120, 60);
    push_end(&mut sup, 292_500, 3);
    common::binary_file("extract.sup", &sup)
}

fn push_segment(sup: &mut Vec<u8>, pts: u32, kind: u8, data: &[u8]) {
    sup.extend_from_slice(b"PG");
    sup.extend_from_slice(&pts.to_be_bytes());
    sup.extend_from_slice(&[0; 4]);
    sup.push(kind);
    sup.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
    sup.extend_from_slice(data);
}

/// A presentation composition for 720x480, and a window at 100,200.
fn push_composition(sup: &mut Vec<u8>, pts: u32, number: u8, object: Option<(u8, u8)>) {
    let mut composition = vec![2, 208, 1, 224, 16, 0, number, 0, 0, 0, 0];
    if object.is_some() {
        composition[7] = 0x80;
        composition[10] = 1;
        composition.extend_from_slice(&[0, 0, 0, 0, 0, 100, 0, 200]);
    }
    push_segment(sup, pts, 0x16, &composition);
    let (width, height) = object.unwrap_or((8, 8));
    push_segment(sup, pts, 0x17, &[1, 0, 0, 100, 0, 200, 0, width, 0, height]);
}

fn push_picture(sup: &mut Vec<u8>, pts: u32, number: u8, width: u8, height: u8) {
    push_composition(sup, pts, number, Some((width, height)));
    let mut palette = vec![0, 0];
    for color in 1..=4 {
        palette.extend_from_slice(&[color, 16 + 50 * color, 128, 128, 255]);
    }
    push_segment(sup, pts, 0x14, &palette);
    let mut pixels = Vec::new();
    for y in 0..u32::from(height) {
        for x in 0..u32::from(width) {
            pixels.push(1 + ((7 * x + 13 * y + x * y) % 4) as u8);
        }
        // The end of the line.
        pixels.extend_from_slice(&[0, 0]);
    }
    let len = u32::try_from(pixels.len() + 4).unwrap().to_be_bytes();
    let mut object = vec![0, 0, 0, 0xC0, len[1], len[2], len[3], 0, width, 0, height];
    object.append(&mut pixels);
    push_segment(sup, pts, 0x15, &object);
    push_segment(sup, pts, 0x80, &[]);
}

fn push_end(sup: &mut Vec<u8>, pts: u32, number: u8) {
    push_composition(sup, pts, number, None);
    push_segment(sup, pts, 0x80, &[]);
}

#[test]
fn pgs_subtitles_come_back_unchanged() {
    let sup = fs::read(pgs_sup()).unwrap();
    let args = ["-q", "-o", OUT, "extract.sup"];
    let src = common::media("extract-pgs.mkv", "mkvmerge", &args);
    let out = directory("pgs").join("out.sup");
    extract_tracks(&src, &job(&[(0, &out)])).unwrap();
    // FFmpeg also fills in the decoding times, which are 0 in the original.
    let mut written = fs::read(&out).unwrap();
    let mut pos = 0;
    while pos < written.len() {
        written[pos + 6..pos + 10].fill(0);
        let len = [written[pos + 11], written[pos + 12]];
        pos += 13 + usize::from(u16::from_be_bytes(len));
    }
    assert!(written == sup);
}

#[test]
fn vobsub_streams_equal_those_of_mkvextract() {
    pgs_sup();
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-i", "extract.sup",
        "-c:s", "dvdsub", "-s", "720x480", "-f", "matroska", OUT,
    ];
    media_with("extract-dvdsub.mkv", &args);
    // mkvmerge also compresses the track.
    let args = ["-q", "-o", OUT, "--language", "0:de", "extract-dvdsub.mkv"];
    let src = common::media("extract-vobsub.mkv", "mkvmerge", &args);
    let dir = directory("vobsub");
    extract_tracks(&src, &job(&[(0, &dir.join("out.sub"))])).unwrap();
    mkvextract(&src, &["tracks"], 0, &dir.join("expected.idx"));
    let sub = |name: &str| fs::read(dir.join(name)).unwrap();
    assert_eq!(sub("out.sub").len(), 3 * 2048);
    assert!(sub("out.sub") == sub("expected.sub"));
    let expected = fs::read_to_string(dir.join("expected.idx")).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("out.idx")).unwrap(),
        // An optional line about the language shown first.
        expected.replace("langidx: 0\n", "")
    );
    assert_eq!(decoded_packets(&dir.join("out.idx")), decoded_packets(&src));
}

fn decoded_packets(path: &Path) -> String {
    #[rustfmt::skip]
    let args = [
        "-v", "error", "-of", "csv", "-show_data_hash", "MD5",
        "-show_entries", "packet=data_hash", text(path),
    ];
    common::run("ffprobe", &args)
}

#[test]
fn text_st_files_come_back_unchanged() {
    let mut file = b"TextST".to_vec();
    file.extend_from_slice(&[0x81, 0, 6, 0x80, 0, 0, 0, 0, 0]);
    file.extend_from_slice(&[0, 2]);
    for (start, end, text) in [
        (45_000u32, 135_000u32, "Hello"),
        (180_000, 292_500, "World!"),
    ] {
        let len = u8::try_from(text.len()).unwrap();
        file.extend_from_slice(&[0x82, 0, 19 + len, 0]);
        file.extend_from_slice(&start.to_be_bytes());
        file.push(0);
        file.extend_from_slice(&end.to_be_bytes());
        file.extend_from_slice(&[0, 1, 0, 0, 0, len + 3, 0x1B, 1, len]);
        file.extend_from_slice(text.as_bytes());
    }
    common::binary_file("extract.textst", &file);
    let args = ["-q", "-o", OUT, "extract.textst"];
    let src = common::media("extract-textst.mkv", "mkvmerge", &args);
    let out = directory("textst").join("out.textst");
    extract_tracks(&src, &job(&[(0, &out)])).unwrap();
    assert_eq!(fs::read(&out).unwrap(), file);
}

#[test]
fn raw_tracks_equal_those_of_mkvextract() {
    let dir = directory("raw");
    let src = common::extract_mkv();
    let expected = dir.join("expected");
    for (mode, flag) in [(TrackMode::Raw, "--raw"), (TrackMode::FullRaw, "--fullraw")] {
        let paths = [0, 1, 2].map(|tid| dir.join(format!("{tid}{flag}")));
        let mut job = job(&[(0, &paths[0]), (1, &paths[1]), (2, &paths[2])]);
        job.mode = mode;
        extract_tracks(&src, &job).unwrap();
        for (tid, path) in (0..).zip(&paths) {
            let expected = mkvextract(&src, &["tracks", flag], tid, &expected);
            assert!(fs::read(path).unwrap() == expected, "{tid} {flag}");
        }
    }
}

#[test]
fn timestamps_and_cues_equal_those_of_mkvextract() {
    let dir = directory("timestamps");
    let expected = dir.join("expected");
    // Laced and unlaced audio, B-frames, subtitles, and frames shorter than a tick.
    let sources = [
        (common::extract_mkv(), 3),
        (common::ref_mkv(), 2),
        (
            sample("truehd", AUDIO, &["-c:a", "truehd", "-strict", "-2"]),
            1,
        ),
        (sample("vorbis", AUDIO, &["-c:a", "libvorbis"]), 1),
    ];
    for (src, tracks) in sources {
        let paths: Vec<_> = (0..tracks).map(|tid| dir.join(tid.to_string())).collect();
        let outputs: Vec<_> = (0..)
            .zip(&paths)
            .map(|(tid, path)| (tid, path.as_path()))
            .collect();
        let outputs = outputs_of(&outputs);
        let mut messages = Messages::default();
        extract::timestamps_v2(&src, &outputs, ParseMode::Fast, &mut messages).unwrap();
        for output in &outputs {
            let expected = mkvextract(&src, &["timestamps_v2"], output.tid, &expected);
            let written = fs::read_to_string(&output.path).unwrap();
            assert_eq!(
                written,
                String::from_utf8(expected).unwrap(),
                "{}",
                src.display()
            );
        }
        extract::cues(&src, &outputs[..1], ParseMode::Fast, &mut messages).unwrap();
        let expected = mkvextract(&src, &["cues"], 0, &expected);
        let written = fs::read_to_string(&paths[0]).unwrap();
        assert_eq!(
            written,
            String::from_utf8(expected).unwrap(),
            "{}",
            src.display()
        );
        assert!(messages.warnings.is_empty());
    }
}

#[test]
fn a_track_without_cues_is_a_warning() {
    let out = directory("no-cues").join("cues");
    let mut messages = Messages::default();
    let outputs = outputs_of(&[(1, &out)]);
    extract::cues(&common::ref_mkv(), &outputs, ParseMode::Fast, &mut messages).unwrap();
    assert_eq!(messages.warnings, ["there are no cues for track 1"]);
    assert!(!out.exists());
}

#[test]
fn a_cut_off_source_gives_what_is_there_and_an_error() {
    let dir = directory("cut-off");
    let src = dir.join("cut.mkv");
    let whole = fs::read(common::ref_mkv()).unwrap();
    fs::write(&src, &whole[..whole.len() * 2 / 3]).unwrap();
    let out = dir.join("out");
    let outputs = outputs_of(&[(0, &out)]);
    let result = extract::timestamps_v2(&src, &outputs, ParseMode::Fast, &mut Messages::default());
    assert!(result.is_err());
    let lines = fs::read_to_string(&out).unwrap().lines().count();
    assert!((20..90).contains(&lines), "{lines}");
}

/// Reads an XML document of bdtools or mkvextract.
fn tree(text: &str, document: &Document) -> Element {
    let text = text.strip_prefix('\u{FEFF}').expect("a byte order mark");
    read_relative_to(Path::new("."), text, document).unwrap()
}

fn written(write: impl FnOnce(Destination<'_>) -> Result<(), Error>) -> String {
    let mut out = Vec::new();
    write(Destination::Writer(&mut out)).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn chapters_equal_those_of_mkvextract() {
    let src = common::extract_mkv();
    let chapters = |format: &ChapterFormat| {
        written(|out| extract::chapters(&src, format, out, ParseMode::Fast))
    };
    let expected = common::run("mkvextract", &[text(&src), "chapters"]);
    assert_eq!(
        tree(&chapters(&ChapterFormat::Xml), &CHAPTERS),
        tree(&expected, &CHAPTERS)
    );
    for (language, code) in [(None, "eng"), (Some("ja"), "jpn"), (Some("de"), "ger")] {
        let mut args = vec![text(&src), "chapters", "-s"];
        args.extend(language.iter().flat_map(|_| ["--simple-language", code]));
        let language = language.map(|ietf| Language {
            ietf: ietf.to_owned(),
            iso639_2: code.to_owned(),
        });
        assert_eq!(
            chapters(&ChapterFormat::Simple { language }),
            common::run("mkvextract", &args),
            "{code}"
        );
    }
}

#[test]
fn tags_equal_those_of_mkvextract() {
    let src = common::extract_mkv();
    for (track_tags, flag) in [(true, None), (false, Some("--no-track-tags"))] {
        let mut args = vec![text(&src), "tags"];
        args.extend(flag);
        let expected = common::run("mkvextract", &args);
        let tags = written(|out| extract::tags(&src, track_tags, out, ParseMode::Fast));
        assert_eq!(tree(&tags, &TAGS), tree(&expected, &TAGS));
        assert_eq!(tags.contains("<TrackUID>"), track_tags);
    }
}

#[test]
fn attachments_are_byte_identical() {
    let out = directory("attachments").join("a.bin");
    let output = |aid| AttachmentOutput {
        aid,
        path: Some(out.clone()),
    };
    let src = common::extract_mkv();
    extract::attachments(&src, &[output(1)], ParseMode::Fast).unwrap();
    let expected: Vec<u8> = (0..=255).collect();
    assert_eq!(fs::read(&out).unwrap(), expected);
    for outputs in [&[output(0)][..], &[output(2)], &[output(1), output(1)]] {
        assert!(extract::attachments(&src, outputs, ParseMode::Fast).is_err());
    }
}

/// mkvmerge assigns the album tag of a cue sheet to a track, so a global tag takes its place here.
#[test]
fn a_cue_sheet_survives_muxing() {
    common::avc_aac_mp4();
    common::text_file(
        "extract.cue",
        "PERFORMER \"Album Artist\"\nFILE \"x.wav\" WAVE\n\
         \x20 TRACK 01 AUDIO\n    TITLE \"First\"\n    PERFORMER \"Artist\"\n\
         \x20   ISRC ABCDE1234567\n    FLAGS DCP PRE\n    INDEX 01 00:00:00\n\
         \x20 TRACK 02 AUDIO\n    TITLE \"Second\"\n    INDEX 00 00:01:10\n    INDEX 01 00:02:37\n",
    );
    common::text_file(
        "extract-album.xml",
        "<Tags><Tag><Simple><Name>TITLE</Name><String>Album</String></Simple>\
         <Simple><Name>DATE_RELEASED</Name><String>1999</String></Simple>\
         <Simple><Name>DISCID</Name><String>860B640B</String></Simple>\
         <Simple><Name>CATALOG_NUMBER</Name><String>1234567890123</String></Simple></Tag></Tags>",
    );
    #[rustfmt::skip]
    let args = [
        "-q", "-o", OUT, "--chapters", "extract.cue", "--global-tags", "extract-album.xml",
        "avc_aac.mp4",
    ];
    let src = common::media("extract-cue.mkv", "mkvmerge", &args);
    let sheet = written(|out| extract::cuesheet(&src, out, ParseMode::Fast));
    assert_eq!(
        sheet,
        "\u{FEFF}CATALOG 1234567890123\nTITLE \"Album\"\nREM DATE \"1999\"\nREM DISCID 860B640B\n\
         FILE \"extract-cue.mkv\" WAVE\n\
         \x20 TRACK 01 AUDIO\n    TITLE \"First\"\n    PERFORMER \"Artist\"\n\
         \x20   ISRC ABCDE1234567\n    FLAGS DCP PRE\n    INDEX 01 00:00:00\n\
         \x20 TRACK 02 AUDIO\n    TITLE \"Second\"\n    PERFORMER \"Album Artist\"\n\
         \x20   INDEX 00 00:01:10\n    INDEX 01 00:02:37\n"
    );
    let expected = common::run("mkvextract", &[text(&src), "cuesheet"]);
    // mkvextract names the source as it was given.
    assert_eq!(sheet, expected.replace(text(&src), "extract-cue.mkv"));

    let out = directory("cuesheet").join("audio.aac");
    let mut job = job(&[(1, &out)]);
    job.cuesheet = true;
    extract_tracks(&src, &job).unwrap();
    let next_to = fs::read_to_string(out.with_extension("cue")).unwrap();
    assert_eq!(next_to, sheet.replace("extract-cue.mkv", "audio.aac"));
}

#[test]
fn nothing_is_written_when_there_is_nothing() {
    let dir = directory("nothing");
    let out = dir.join("out");
    common::avc_aac_mp4();
    let args = ["-q", "-o", OUT, "--no-global-tags", "avc_aac.mp4"];
    let src = common::media("extract-bare.mkv", "mkvmerge", &args);
    let destination = || Destination::File(&out);
    let mode = ParseMode::Fast;
    extract::chapters(&src, &ChapterFormat::Xml, destination(), mode).unwrap();
    extract::cuesheet(&src, destination(), mode).unwrap();
    extract::tags(&src, false, destination(), mode).unwrap();
    assert!(!out.exists());
}

#[test]
fn unsafe_and_unknown_outputs_are_refused() {
    let dir = directory("refused");
    let src = dir.join("source.mkv");
    fs::copy(common::extract_mkv(), &src).unwrap();
    let out = dir.join("out");
    let same = dir.join("../extract-refused/source.mkv");
    for outputs in [
        &[(0, out.as_path()), (0, &dir.join("other"))][..],
        &[(0, &out), (1, &out)],
        &[(3, &out)],
        &[(1, &same)],
    ] {
        assert!(extract_tracks(&src, &job(outputs)).is_err(), "{outputs:?}");
        let outputs = outputs_of(outputs);
        let mut messages = Messages::default();
        assert!(extract::timestamps_v2(&src, &outputs, ParseMode::Fast, &mut messages).is_err());
        assert!(extract::cues(&src, &outputs, ParseMode::Fast, &mut messages).is_err());
    }
    let destination = Destination::File(&same);
    assert!(extract::tags(&src, true, destination, ParseMode::Fast).is_err());
    assert_eq!(
        fs::read(&src).unwrap(),
        fs::read(common::extract_mkv()).unwrap()
    );
    assert!(!out.exists());
}

#[test]
fn a_codec_without_a_file_format_needs_raw() {
    let src = sample("ffv1", VIDEO, &["-c:v", "ffv1"]);
    let out = directory("unsupported").join("out");
    let mut job = job(&[(0, &out)]);
    let err = extract_tracks(&src, &job).unwrap_err();
    assert_eq!(
        err.to_string(),
        "track 0: CodecID 'V_FFV1' cannot be extracted (use --raw)"
    );
    assert!(!out.exists());
    job.mode = TrackMode::Raw;
    extract_tracks(&src, &job).unwrap();
    assert!(out.exists());
}
