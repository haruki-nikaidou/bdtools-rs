//! Test media and the external tools that make and check them.
//!
//! Media are generated once into `target/test-media` and kept; delete that directory after
//! changing how a file is made. The CLI tests include this module with `#[path]`.

#![allow(dead_code, reason = "every test binary uses a part of this module")]

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// The place of the output file in the arguments of [`media`].
pub const OUT: &str = "{out}";

/// Finds an external program, or fails the test.
pub fn tool(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("{name} is not on PATH: run inside nix develop"))
}

/// Runs an external program, fails the test unless it succeeds, and returns its stdout.
pub fn run(name: &str, args: &[&str]) -> String {
    run_in(Path::new("."), name, args)
}

/// Like [`run`], but returns stderr.
pub fn stderr(name: &str, args: &[&str]) -> String {
    outputs(Path::new("."), name, args).1
}

/// The directory of the generated media: `test-media` in the target directory of the workspace.
pub fn media_dir() -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("the tmp directory is inside the target directory");
    let dir = target.join("test-media");
    fs::create_dir_all(&dir).expect("create the media directory");
    dir
}

/// The file `name` in [`media_dir`]. When it does not exist, `tool_name` makes it: it runs in
/// that directory, so `args` name other media without a path, and the argument [`OUT`] stands for
/// the output file.
pub fn media(name: &str, tool_name: &str, args: &[&str]) -> PathBuf {
    assert!(args.contains(&OUT), "the arguments need an output file");
    publish(name, |temp| {
        let args: Vec<&str> = args
            .iter()
            .map(|&arg| if arg == OUT { temp } else { arg })
            .collect();
        run_in(&media_dir(), tool_name, &args);
    })
}

/// The file `name` in [`media_dir`] with the given content.
pub fn text_file(name: &str, content: &str) -> PathBuf {
    let path = publish(name, |temp| {
        fs::write(media_dir().join(temp), content).expect("write a text file");
    });
    assert_eq!(
        fs::read_to_string(&path).expect("read a text file"),
        content,
        "{} is from another version of the tests: delete it",
        path.display()
    );
    path
}

/// The file `name` in [`media_dir`] with the given bytes.
pub fn binary_file(name: &str, content: &[u8]) -> PathBuf {
    publish(name, |temp| {
        fs::write(media_dir().join(temp), content).expect("write a binary file");
    })
}

/// 4 s of H.264 (320x240, 24000/1001 fps, B-frames) and AAC (48 kHz, mono).
pub fn avc_aac_mp4() -> PathBuf {
    let encoders = [
        "-c:v", "libx264", "-bf", "2", "-g", "24", "-c:a", "aac", OUT,
    ];
    media("avc_aac.mp4", "ffmpeg", &[&SOURCES[..], &encoders].concat())
}

/// The same sources as HEVC and AC-3 in an MPEG transport stream.
pub fn hevc_ac3_ts() -> PathBuf {
    let encoders = ["-c:v", "libx265", "-c:a", "ac3", "-f", "mpegts", OUT];
    media("hevc_ac3.ts", "ffmpeg", &[&SOURCES[..], &encoders].concat())
}

/// [`avc_aac_mp4`] muxed by mkvmerge, one frame per block.
pub fn ref_mkv() -> PathBuf {
    avc_aac_mp4();
    media(
        "ref.mkv",
        "mkvmerge",
        &["-q", "-o", OUT, "--disable-lacing", "avc_aac.mp4"],
    )
}

/// [`avc_aac_mp4`], [`subs_srt`], [`chapters_xml`], a global tag and the attachment
/// `for-extract.bin` (every byte value) muxed by mkvmerge, with laced audio.
pub fn extract_mkv() -> PathBuf {
    avc_aac_mp4();
    subs_srt();
    chapters_xml();
    text_file(
        "for-extract-tags.xml",
        "<?xml version=\"1.0\"?>\n<Tags><Tag><Simple><Name>TITLE</Name>\
         <String>A &amp; B</String></Simple></Tag></Tags>\n",
    );
    binary_file(
        "for-extract.bin",
        &std::array::from_fn::<u8, 256, _>(|i| i as u8),
    );
    #[rustfmt::skip]
    let args = [
        "-q", "-o", OUT, "--chapters", "chapters.xml", "--global-tags", "for-extract-tags.xml",
        "--attachment-name", "stored name.bin", "--attach-file", "for-extract.bin",
        "avc_aac.mp4", "subs.srt",
    ];
    media("for-extract.mkv", "mkvmerge", &args)
}

/// Two subtitles inside the 4 s of the other samples.
pub fn subs_srt() -> PathBuf {
    text_file(
        "subs.srt",
        "1\n00:00:00,500 --> 00:00:01,500\nHello\n\n\
         2\n00:00:02,000 --> 00:00:03,250\n<i>Zwei</i>\nZeilen: \u{7A7A}\n",
    )
}

/// One edition with chapters at 0 s, 1.5 s (with a nested one) and 3 s.
pub fn chapters_xml() -> PathBuf {
    text_file("chapters.xml", CHAPTERS_XML)
}

/// [`ref_mkv`] with chapters, a global tag and an attachment (`subs.srt`).
pub fn rich_mkv() -> PathBuf {
    ref_mkv();
    chapters_xml();
    subs_srt();
    text_file("tags.xml", TAGS_XML);
    media(
        "rich.mkv",
        "mkvmerge",
        &[
            "-q",
            "-o",
            OUT,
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

#[rustfmt::skip]
const SOURCES: [&str; 12] = [
    "-nostdin", "-v", "error", "-y",
    "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=24000/1001:duration=4",
    "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=4",
];

const TAGS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Tags>
  <Tag>
    <Targets/>
    <Simple><Name>ARTIST</Name><String>Someone</String></Simple>
  </Tag>
</Tags>
"#;

const CHAPTERS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE Chapters SYSTEM "matroskachapters.dtd">
<Chapters>
  <EditionEntry>
    <EditionUID>1001</EditionUID>
    <EditionFlagDefault>1</EditionFlagDefault>
    <ChapterAtom>
      <ChapterUID>1</ChapterUID>
      <ChapterTimeStart>00:00:00.000000000</ChapterTimeStart>
      <ChapterTimeEnd>00:00:01.500000000</ChapterTimeEnd>
      <ChapterDisplay>
        <ChapterString>Opening</ChapterString>
        <ChapterLanguage>eng</ChapterLanguage>
        <ChapLanguageIETF>en</ChapLanguageIETF>
      </ChapterDisplay>
      <ChapterDisplay>
        <ChapterString>始まり</ChapterString>
        <ChapterLanguage>jpn</ChapterLanguage>
        <ChapLanguageIETF>ja</ChapLanguageIETF>
      </ChapterDisplay>
    </ChapterAtom>
    <ChapterAtom>
      <ChapterUID>2</ChapterUID>
      <ChapterTimeStart>00:00:01.500000000</ChapterTimeStart>
      <ChapterTimeEnd>00:00:03.000000000</ChapterTimeEnd>
      <ChapterDisplay>
        <ChapterString>Rock &amp; Roll</ChapterString>
        <ChapterLanguage>eng</ChapterLanguage>
        <ChapLanguageIETF>en</ChapLanguageIETF>
      </ChapterDisplay>
      <ChapterAtom>
        <ChapterUID>3</ChapterUID>
        <ChapterTimeStart>00:00:02.250000000</ChapterTimeStart>
        <ChapterDisplay>
          <ChapterString>Nested</ChapterString>
          <ChapterLanguage>eng</ChapterLanguage>
          <ChapLanguageIETF>en</ChapLanguageIETF>
        </ChapterDisplay>
      </ChapterAtom>
    </ChapterAtom>
    <ChapterAtom>
      <ChapterUID>4</ChapterUID>
      <ChapterTimeStart>00:00:03.000000000</ChapterTimeStart>
      <ChapterDisplay>
        <ChapterString>End</ChapterString>
        <ChapterLanguage>eng</ChapterLanguage>
        <ChapLanguageIETF>en</ChapLanguageIETF>
      </ChapterDisplay>
    </ChapterAtom>
  </EditionEntry>
</Chapters>
"#;

fn run_in(dir: &Path, name: &str, args: &[&str]) -> String {
    outputs(dir, name, args).0
}

/// Like [`run_in`], but returns stdout and stderr.
fn outputs(dir: &Path, name: &str, args: &[&str]) -> (String, String) {
    let output = Command::new(tool(name))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|err| panic!("cannot run {name}: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "{name} {args:?} failed with {}:\n{stdout}{stderr}",
        output.status,
    );
    (stdout, stderr)
}

/// Returns the path of the file `name` in [`media_dir`] and lets `make` create it first when it
/// does not exist. `make` gets the name of a temporary file with the same extension.
///
/// Tests in other threads and processes may do the same at the same time. The first file to be
/// finished wins and is never replaced, so nobody sees a file change that was already returned.
fn publish(name: &str, make: impl FnOnce(&str)) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = media_dir();
    let path = dir.join(name);
    if path.exists() {
        return path;
    }
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!("tmp-{}-{number}-{name}", std::process::id());
    let temp = dir.join(&temp_name);
    make(&temp_name);
    // Unlike a rename, this fails when the file exists by now.
    match fs::hard_link(&temp, &path) {
        Err(err) if err.kind() != ErrorKind::AlreadyExists => {
            panic!("cannot create {}: {err}", path.display())
        }
        _ => {}
    }
    fs::remove_file(&temp).expect("remove a temporary file");
    path
}
