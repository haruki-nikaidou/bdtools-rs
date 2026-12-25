//! `bdtools merge --split` and `--link` as a program. mkvmerge does the same to compare.

mod muxing;

use std::path::{Path, PathBuf};

use muxing::common::{self, OUT};
use muxing::{Muxed, bdtools, check, frames, identify, out, text};
use serde_json::Value;

/// The files `<stem>-NNN.mkv` in a directory, in order.
fn numbered(dir: &Path, stem: &str) -> Vec<PathBuf> {
    let name = |number| dir.join(format!("{stem}-{number:03}.mkv"));
    (1..).map(name).take_while(|path| path.exists()).collect()
}

fn remove_numbered(dir: &Path, stem: &str) {
    for path in numbered(dir, stem) {
        std::fs::remove_file(path).expect("remove an old output");
    }
}

/// Runs `bdtools merge -o <stem>.mkv <args>` and checks every file it writes.
fn split(stem: &str, args: &[&str]) -> Vec<Muxed> {
    let dir = out("");
    remove_numbered(&dir, stem);
    let output = dir.join(format!("{stem}.mkv"));
    let _ = std::fs::remove_file(&output);
    let run = bdtools(&[&["merge", "-q", "-o", text(&output)], args].concat());
    assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
    assert_eq!((&*run.stdout, &*run.stderr), ("", ""), "{args:?}");
    assert!(!output.exists());
    numbered(&dir, stem).into_iter().map(check).collect()
}

/// The frames of mkvmerge's files for the same split.
fn reference(stem: &str, spec: &str, source: &Path) -> Vec<PathBuf> {
    let dir = common::media_dir();
    remove_numbered(&dir, stem);
    let output = dir.join(format!("{stem}.mkv"));
    let args = ["-q", "-o", text(&output), "--split", spec, text(source)];
    common::run("mkvmerge", &args);
    // It leaves out the number when there can be only one part.
    match numbered(&dir, stem) {
        files if files.is_empty() => vec![output],
        files => files,
    }
}

/// Sizes and checksums of the frames of a track in all files.
fn payloads(files: &[Muxed], track: u64) -> Vec<(u64, String)> {
    let all = files.iter().flat_map(|file| file.frames().remove(&track));
    all.flatten().map(|(_, size, sum)| (size, sum)).collect()
}

/// The numbers of video frames in the files.
fn video_frames(files: &[Muxed]) -> Vec<usize> {
    files.iter().map(|file| file.frames()[&1].len()).collect()
}

/// `Name start` of the chapters, with the start in milliseconds.
fn chapters(file: &Muxed) -> Vec<String> {
    let simple = common::run("mkvextract", &[text(&file.path), "chapters", "-s", "-"]);
    let lines: Vec<&str> = simple.lines().collect();
    let value = |line: &str| line.split_once('=').expect("a value").1.to_owned();
    lines
        .chunks(2)
        .map(|pair| format!("{} {}", value(pair[1]), value(pair[0])))
        .collect()
}

#[test]
fn files_have_the_same_frames_as_those_of_mkvmerge() {
    // Key frames are 1, 25, 49 and 73, at 0.021, 1.022, 2.023 and 3.024 s. Chapters begin at 0,
    // 1.5 and 3 s.
    let source = common::rich_mkv();
    let cases = [
        ("2s", 2),
        ("duration:1s", 4),
        ("00:00:01.500", 2),
        ("timestamps:0s,1.1s,1.2s", 3),
        ("timestamps:500ms,1h", 2),
        ("frames:24", 2),
        ("frames:25", 2),
        ("frames:26,30", 3),
        ("chapters:all", 3),
        ("chapters:1,3", 2),
        ("parts:1s-2s", 1),
        ("parts:1s-2s,3s-", 2),
        ("parts:0s-1s,2s-3s", 2),
        ("parts:1s-2s,+3s-", 1),
        ("parts:-500ms,+1100ms-2100ms", 1),
        ("parts-frames:20-49", 1),
        ("parts-frames:-25,49-", 2),
        ("parts-frames:25-49,+73-", 1),
    ];
    for (index, (spec, count)) in cases.into_iter().enumerate() {
        let stem = format!("same-split-{index}");
        let files = split(&stem, &["--split", spec, text(&source)]);
        let expected = reference(&stem, spec, &source);
        assert_eq!((files.len(), expected.len()), (count, count), "{spec}");
        for (file, expected) in files.iter().zip(&expected) {
            let (ours, theirs) = (file.frames(), frames(expected));
            for track in [1, 2] {
                let (ours, theirs) = (&ours[&track], &theirs[&track]);
                assert_eq!(ours.len(), theirs.len(), "{spec}: track {track}");
                for (ours, theirs) in ours.iter().zip(theirs) {
                    assert_eq!((ours.1, &ours.2), (theirs.1, &theirs.2), "{spec}");
                    // mkvmerge closes the gap between joined parts up to the last frame, not up
                    // to the key frame where the gap began.
                    let tolerance = if spec.contains('+') { 25.0 } else { 1.0 };
                    let difference = (ours.0 - theirs.0).abs();
                    assert!(difference <= tolerance, "{spec}: {ours:?} {theirs:?}");
                }
            }
        }
    }
}

#[test]
fn the_parts_are_the_whole() {
    let source = common::rich_mkv();
    let files = split("whole", &["--split", "duration:2s", text(&source)]);
    assert_eq!(files.len(), 2);
    let original = frames(&source);
    for track in [1, 2] {
        let expected = original[&track].iter().map(|(_, size, sum)| (*size, sum));
        let parts = payloads(&files, track);
        assert!(expected.eq(parts.iter().map(|(size, sum)| (*size, sum))));
    }
    let joined = out("whole-joined.mkv");
    let [first, second] = [&files[0], &files[1]].map(|file| text(&file.path));
    let args = ["-q", "-o", text(&joined), first, "+", second];
    common::run("mkvmerge", &args);
    let joined = frames(&joined);
    for track in [1, 2] {
        assert_eq!(joined[&track].len(), original[&track].len());
        for (joined, original) in joined[&track].iter().zip(&original[&track]) {
            assert_eq!((joined.1, &joined.2), (original.1, &original.2));
            // The first file ends with the audio frame that is still running at the split.
            assert!((joined.0 - original.0).abs() < 25.0);
        }
    }

    // Every file has its own chapters, statistics and index.
    assert_eq!(
        chapters(&files[0]),
        ["Opening 00:00:00.000", "Rock & Roll 00:00:01.500"]
    );
    assert_eq!(
        chapters(&files[1]),
        ["Rock & Roll 00:00:00.000", "End 00:00:00.977"]
    );
    for file in &files {
        assert_eq!(*file.track(0, "tag_number_of_frames"), "48");
        assert_eq!(file.info().matches("+ CuePoint").count(), 2);
        assert_eq!(file.json["attachments"].as_array().unwrap().len(), 1);
        let tags = &file.json["global_tags"][0]["num_entries"];
        assert_eq!(*tags, identify(&source)["global_tags"][0]["num_entries"]);
        assert!(file.frames()[&2][0].0 < 25.0);
    }
    let uid = |file: &Muxed| file.container("segment_uid").clone();
    assert_ne!(uid(&files[0]), uid(&files[1]));
}

#[test]
fn gaps_are_taken_out_of_the_chapters() {
    let source = common::rich_mkv();
    let spec = "parts:0s-1s,+3s-";
    let files = split("gap", &["--split", spec, text(&source)]);
    // The second chapter lies in the gap.
    assert_eq!(
        chapters(&files[0]),
        ["Opening 00:00:00.000", "End 00:00:01.022"]
    );
    let video = &files[0].frames()[&1];
    assert_eq!(video.len(), 48);
    assert!((video[24].0 - 1022.0).abs() < 1.0, "{:?}", video[24]);
}

#[test]
fn sizes_are_limits_for_the_next_key_frame() {
    let source = common::ref_mkv();
    let whole = std::fs::metadata(&source).expect("the sample").len();
    let limit = whole / 3;
    let files = split(
        "size",
        &["--split", &format!("size:{limit}"), text(&source)],
    );
    assert!(files.len() > 1);
    let sizes: Vec<u64> = files
        .iter()
        .map(|file| std::fs::metadata(&file.path).expect("an output").len())
        .collect();
    let (_, full) = sizes.split_last().expect("files");
    for &size in full {
        // One more second of the sample is less than a third of it, too.
        assert!(size >= limit && size < 2 * limit, "{sizes:?}");
    }
    assert_eq!(video_frames(&files).iter().sum::<usize>(), 96);
    // A bare number is a size, and one with an s a duration.
    assert_eq!(split("size-k", &["--split", "1K", text(&source)]).len(), 4);
    assert_eq!(split("size-s", &["--split", "1s", text(&source)]).len(), 4);
}

#[test]
fn linked_files_are_one_timeline() {
    let source = common::rich_mkv();
    let first = "000102030405060708090a0b0c0d0e0f";
    let last = "f00102030405060708090a0b0c0d0e0f";
    let ends = ["--link-to-previous", first, "--link-to-next", last];
    let linked = ["--split", "1500ms", "--link", text(&source)];
    let uid = |file: &Muxed, name: &str| file.container(name).as_str().map(str::to_owned);
    for with_ends in [false, true] {
        let args = if with_ends {
            [&ends[..], &linked].concat()
        } else {
            linked.to_vec()
        };
        let files = split("linked", &args);
        let [one, two] = &files[..] else {
            panic!("{} files", files.len());
        };
        let own = |file| uid(file, "segment_uid");
        assert_eq!(uid(one, "next_segment_uid"), own(two));
        assert_eq!(uid(two, "previous_segment_uid"), own(one));
        let end = |value: &str| with_ends.then(|| value.to_owned());
        assert_eq!(uid(one, "previous_segment_uid"), end(first));
        assert_eq!(uid(two, "next_segment_uid"), end(last));

        let original = frames(&source);
        for track in [1, 2] {
            let parts = [one, two].map(|file| file.frames().remove(&track).expect("frames"));
            let parts = parts.concat();
            assert_eq!(parts.len(), original[&track].len());
            for (part, original) in parts.iter().zip(&original[&track]) {
                assert_eq!((part.1, &part.2), (original.1, &original.2));
                assert!((part.0 - original.0).abs() < 1.0);
            }
        }
        assert_eq!(
            chapters(two),
            ["Rock & Roll 00:00:02.023", "End 00:00:03.000"]
        );
    }
    // Without --link only the ends refer to other files.
    let args = [&ends[..], &["--split", "1500ms", text(&source)]].concat();
    let files = split("ends", &args);
    let links = files.iter().map(|file| {
        let names = ["previous_segment_uid", "next_segment_uid"];
        names.map(|name| uid(file, name))
    });
    let links: Vec<_> = links.collect();
    let [first, last] = [first, last].map(|uid| Some(uid.to_owned()));
    assert_eq!(links, [[first, None], [None, last]]);
}

#[test]
fn a_seed_makes_the_same_files() {
    let source = common::rich_mkv();
    let bytes = |stem: &str| -> Vec<Vec<u8>> {
        let args = [
            "--deterministic",
            "x",
            "--split",
            "1s",
            "--link",
            text(&source),
        ];
        let files = split(stem, &args);
        let read = |file: &Muxed| std::fs::read(&file.path).expect("an output");
        files.iter().map(read).collect()
    };
    assert_eq!(bytes("seed-a"), bytes("seed-b"));
}

#[test]
fn the_number_of_files_can_be_limited() {
    let source = common::ref_mkv();
    let args = ["--split", "1s", "--split-max-files", "3", text(&source)];
    assert_eq!(video_frames(&split("max", &args)), [24, 24, 48]);
}

#[test]
fn names_have_numbers_and_chapters() {
    let source = common::rich_mkv();
    let dir = out("split-names");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).expect("a directory");
    let write = |pattern: &str| {
        let output = dir.join(pattern);
        let args = [
            "merge",
            "-q",
            "-o",
            text(&output),
            "--split",
            "chapters:all",
        ];
        let run = bdtools(&[&args[..], &[text(&source)]].concat());
        assert_eq!(run.code, Some(0), "{}", run.stderr);
    };
    write("%02d of 3 %c.mkv");
    write("plain");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("the directory")
        .map(|entry| entry.expect("an entry").file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    // The first chapter in a file is the one that is running at its start.
    assert_eq!(
        names,
        [
            "01 of 3 Opening.mkv",
            "02 of 3 Rock & Roll.mkv",
            "03 of 3 End.mkv",
            "plain-001",
            "plain-002",
            "plain-003",
        ]
    );
    // Chapters with the same name must not overwrite each other.
    write("%c.mkv");
    let same = common::text_file(
        "same-chapters.txt",
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=A\nCHAPTER02=00:00:02.000\nCHAPTER02NAME=A\n",
    );
    let output = dir.join("%c.mkv");
    let args = [
        "merge",
        "-q",
        "-o",
        text(&output),
        "--split",
        "chapters:all",
    ];
    let rest = ["--chapters", text(&same), "--no-chapters", text(&source)];
    let run = bdtools(&[&args[..], &rest].concat());
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(dir.join("A.mkv").exists() && dir.join("A-002.mkv").exists());
}

#[test]
fn attachments_can_be_in_the_first_file_only() {
    let source = common::rich_mkv();
    let subs = common::subs_srt();
    let names = |file: &Muxed| -> Vec<String> {
        let attachments = file.json["attachments"].as_array().expect("a list");
        let name = |attachment: &Value| attachment["file_name"].as_str().unwrap().to_owned();
        attachments.iter().map(name).collect()
    };
    let attach =
        |flag: &'static str, name: &'static str| ["--attachment-name", name, flag, text(&subs)];
    let args = [
        &["--split", "2s"][..],
        &attach("--attach-file-once", "once"),
        &attach("--attach-file", "all"),
        &["-m", "1:first", text(&source)],
    ];
    let files = split("attached", &args.concat());
    assert_eq!(names(&files[0]), ["once", "all", "subs.srt"]);
    assert_eq!(names(&files[1]), ["all"]);
}

#[test]
fn audio_alone_and_subtitles_are_split() {
    let source = common::ref_mkv();
    let files = split("audio", &["--split", "1s", "-D", text(&source)]);
    // The audio is a little longer than 4 s.
    assert_eq!(files.len(), 5);
    for file in &files {
        assert!(file.frames()[&1][0].0 < 1.0);
    }
    // A subtitle that is running at the split stays where it began.
    common::subs_srt();
    let args = ["-q", "-o", OUT, "subs.srt"];
    let subs = common::media("subs.mkv", "mkvmerge", &args);
    let files = split("subs", &["--split", "2s", text(&source), text(&subs)]);
    let count = |file: &Muxed| file.frames().get(&3).map_or(0, Vec::len);
    let all = split(
        "subs-all",
        &["--split", "duration:1h", text(&source), text(&subs)],
    );
    assert_eq!(count(&files[0]) + count(&files[1]), count(&all[0]));
}

#[test]
fn frames_that_are_shown_before_their_key_frame_go_with_it() {
    common::avc_aac_mp4();
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-i", "avc_aac.mp4", "-c:a", "copy", "-c:v", "libx265",
        "-x265-params", "log-level=error:open-gop=1:keyint=24:min-keyint=24:scenecut=0:bframes=3",
        OUT,
    ];
    let source = common::media("open_gop.mkv", "ffmpeg", &args);
    let output = out("open-gop.mkv");
    let args = [
        "merge",
        "-q",
        "-o",
        text(&output),
        "--split",
        "1s",
        text(&source),
    ];
    let run = bdtools(&args);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let files = numbered(&out(""), "open-gop");
    assert!(files.len() > 2);
    let original = frames(&source);
    for track in [1, 2] {
        let parts = files.iter().flat_map(|file| frames(file).remove(&track));
        let parts: Vec<_> = parts.flatten().map(|frame| (frame.1, frame.2)).collect();
        let expected = original[&track].iter().cloned();
        let expected: Vec<_> = expected.map(|frame| (frame.1, frame.2)).collect();
        assert_eq!(parts, expected, "track {track}");
    }
    let video = &frames(&files[1])[&1];
    // The key frame comes first, but others are shown before it.
    let earliest = video.iter().map(|frame| frame.0).fold(f64::MAX, f64::min);
    assert!(video[0].0 > 0.0 && earliest == 0.0, "{:?}", &video[..4]);
}

#[test]
fn chapters_are_generated_for_the_whole_and_divided() {
    let source = common::ref_mkv();
    let args = [
        "--split",
        "2s",
        "--generate-chapters",
        "interval:1500ms",
        text(&source),
    ];
    let files = split("generated-split", &args);
    assert_eq!(
        chapters(&files[0]),
        ["Chapter 01 00:00:00.000", "Chapter 02 00:00:01.500"]
    );
    assert_eq!(
        chapters(&files[1]),
        ["Chapter 02 00:00:00.000", "Chapter 03 00:00:00.977"]
    );
}

#[test]
fn unusable_splits_are_reported() {
    let source = common::ref_mkv();
    let output = out("no-part.mkv");
    remove_numbered(&out(""), "no-part");
    let split = |spec: &str| {
        let args = [
            "merge",
            "-q",
            "-o",
            text(&output),
            "--split",
            spec,
            text(&source),
        ];
        bdtools(&args)
    };
    let run = split("parts:1h-2h");
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("no output"), "{}", run.stderr);
    assert!(numbered(&out(""), "no-part").is_empty());
    let run = split("chapters:7");
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("chapter 7"), "{}", run.stderr);

    // The name of a part may be that of an input.
    let copy = out("self-002.mkv");
    std::fs::copy(&source, &copy).expect("copy the sample");
    let output = out("self.mkv");
    let args = [
        "merge",
        "-q",
        "-o",
        text(&output),
        "--split",
        "2s",
        text(&copy),
    ];
    let run = bdtools(&args);
    assert_eq!(run.code, Some(2));
    let read = |path: &Path| std::fs::read(path).expect("read");
    assert_eq!(read(&copy), read(&source));
}
