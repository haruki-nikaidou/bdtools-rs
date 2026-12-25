//! `bdtools merge` with the playlists of Blu-ray discs. mkvmerge reads the same playlists to
//! compare.

mod authoring;
mod muxing;

use std::fs;
use std::path::{Path, PathBuf};

use authoring::{
    AC3, AUDIO_PID, AVC, Disc, HEVC, Item, LPCM, Stream, TEXT, TEXT_PID, TextPath, VIDEO_PID,
    start_of, stream, text_clip,
};
use muxing::common::{OUT, media, run};
use muxing::{Muxed, bdtools, check, frames, identify, merge, out, text};
use serde_json::{Value, json};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../library/bdinfo/tests/fixtures"
);
/// Milliseconds per picture.
const PICTURE: f64 = 1001.0 / 24.0;
const SECOND: u32 = 45_000;

/// The length of pictures in 45 kHz ticks, rounded down.
fn pictures(count: u32) -> u32 {
    count * 1001 * 15 / 8
}

/// A clip with a picture of its own from ffmpeg: a keyframe every 24 pictures, and sound.
fn clip(name: &str, source: &str, seconds: u32, options: &str) -> PathBuf {
    let video = format!("{source}=size=160x128:rate=24000/1001:duration={seconds}");
    let audio = format!("sine=frequency=440:sample_rate=48000:duration={seconds}");
    let mut args = vec!["-nostdin", "-v", "error", "-y"];
    args.extend(["-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio]);
    args.extend(options.split_whitespace());
    args.extend(["-mpegts_m2ts_mode", "1", "-f", "mpegts", OUT]);
    media(name, "ffmpeg", &args)
}

const AVC_OPTIONS: &str = "-pix_fmt yuv420p -c:v libx264 -bf 2 -g 24 -x264-params \
    scenecut=0:open-gop=0 -ac 2";

fn avc_clip(name: &str, source: &str, seconds: u32, audio: &str) -> PathBuf {
    let options = format!("{AVC_OPTIONS} -c:a {audio}");
    clip(name, source, seconds, &options)
}

fn read(path: &Path) -> Vec<u8> {
    fs::read(path).expect("read a file")
}

const STREAMS: [Stream; 2] = [
    Stream {
        pid: VIDEO_PID,
        coding_type: AVC,
        language: "",
    },
    Stream {
        pid: AUDIO_PID,
        coding_type: AC3,
        language: "jpn",
    },
];

/// Two clips: 00001 is played from its third second on and not to its end, 00002 as a whole.
/// Playlist 00001 has 00002 as its second angle.
fn two_clips(name: &str) -> Disc {
    let disc = Disc::new(name);
    let first = avc_clip("playlist-first.m2ts", "testsrc2", 8, "ac3");
    let second = avc_clip("playlist-second.m2ts", "smptebars", 4, "ac3");
    disc.clip("00001", &read(&first), &STREAMS);
    disc.clip("00002", &read(&second), &STREAMS);
    // 48 pictures are two groups.
    let start = start_of(&first) + pictures(48);
    let items = [
        Item {
            clip: "00001",
            angles: &[],
            times: (start, start + pictures(84)),
        },
        Item {
            clip: "00002",
            angles: &[],
            times: (start_of(&second), start_of(&second) + 4 * SECOND),
        },
    ];
    let marks = [
        (0, start),
        (0, start + SECOND),
        (1, start_of(&second)),
        (1, start_of(&second) + SECOND / 2),
    ];
    disc.playlist("00000", &STREAMS, &items, None, &marks);

    let items = [Item {
        clip: "00001",
        angles: &["00002"],
        times: (start_of(&second), start_of(&second) + 3 * SECOND),
    }];
    disc.playlist("00001", &STREAMS, &items, None, &[]);
    disc
}

/// The output of mkvmerge for a playlist.
fn mkvmerge(name: &str, playlist: &Path) -> PathBuf {
    let path = out(name);
    let args = ["-q", "--disable-lacing", "-o", text(&path), text(playlist)];
    run("mkvmerge", &args);
    path
}

fn chapters(path: &Path) -> String {
    run("mkvextract", &[text(path), "chapters", "--simple"])
}

/// The hash of the decoded pictures or samples of a stream.
fn decoded(path: &Path, stream: &str) -> String {
    let args = ["-v", "error", "-nostdin", "-i", text(path)];
    run(
        "ffmpeg",
        &[&args[..], &["-map", stream, "-f", "md5", "-"]].concat(),
    )
}

fn sorted_times(frames: &[(f64, u64, String)]) -> Vec<f64> {
    let mut times: Vec<f64> = frames.iter().map(|frame| frame.0).collect();
    times.sort_by(f64::total_cmp);
    times
}

fn seconds(muxed: &Muxed) -> f64 {
    muxed.container("duration").as_f64().expect("a number") / 1e9
}

#[test]
fn a_playlist_is_read_like_mkvmerge_does() {
    let folder = format!("{FIXTURES}/BigBuckBunny");
    let image = format!("{FIXTURES}/BigBuckBunny.iso");
    let file = format!("{folder}/BDMV/PLAYLIST/00000.mpls");
    let options = ["--deterministic", "1"];
    let of = |name, args: &[&str]| merge(name, &[&options[..], args].concat());
    let muxed = of("playlist-folder.mkv", &["--playlist", "00000", &folder]);
    let reference = mkvmerge("playlist-reference.mkv", Path::new(&file));
    let (found, expected) = (muxed.frames(), frames(&reference));
    assert_eq!(found[&1].len(), expected[&1].len());
    for (found, expected) in found[&1].iter().zip(&expected[&1]) {
        assert!((found.0 - expected.0).abs() < 1.0);
    }
    assert_eq!(chapters(&muxed.path), chapters(&reference));
    let stream = format!("{folder}/BDMV/STREAM/00000.m2ts");
    let stream = Path::new(&stream);
    for track in ["0:v:0", "0:a:0"] {
        assert_eq!(decoded(&muxed.path, track), decoded(stream, track));
    }

    let expected = read(&muxed.path);
    let from_image = of("playlist-image.mkv", &["--playlist", "00000", &image]);
    assert!(read(&from_image.path) == expected);
    let from_file = of("playlist-file.mkv", &[&file]);
    assert!(read(&from_file.path) == expected);
}

#[test]
fn play_items_follow_each_other() {
    let disc = two_clips("playlist-two");
    let muxed = merge(
        "playlist-two.mkv",
        &["--playlist", "00000", text(&disc.root)],
    );
    // 84 pictures and 4 s.
    let boundary = 84.0 * PICTURE;
    let duration = boundary + 4000.0;
    assert!((seconds(&muxed) * 1000.0 - duration).abs() < PICTURE);

    let found = muxed.frames();
    let reference = mkvmerge("playlist-two-reference.mkv", &disc.playlist_path("00000"));
    let expected = frames(&reference);
    for (track, length) in [(1, PICTURE), (2, 32.0)] {
        let (found, expected) = (
            sorted_times(&found[&track]),
            sorted_times(&expected[&track]),
        );
        assert!(found[0] < length, "track {track}");
        for pair in found.windows(2) {
            let distance = pair[1] - pair[0];
            // No time is there twice, and at most the frame that crosses the boundary is missing.
            assert!(distance > 0.0 && distance < 2.0 * length + 1.0, "{pair:?}");
        }
        assert!(found.len().abs_diff(expected.len()) <= 1, "track {track}");
        let last = found.len().min(expected.len()) - 1;
        for i in [0, last / 2, last] {
            assert!(
                (found[i] - expected[i]).abs() < length + 1.0,
                "{track}: {i}"
            );
        }
    }
    let starts = |clip: &str, frame: usize| extract_frames(&disc.clip_path(clip))[frame].clone();
    // The first picture of each item, and the last one of the first item.
    let pictures = extract_frames(&muxed.path);
    assert_eq!(pictures.len(), 84 + 96);
    assert_eq!(pictures[0], starts("00001", 48));
    assert_eq!(pictures[83], starts("00001", 48 + 83));
    assert_eq!(pictures[84], starts("00002", 0));

    assert_eq!(chapters(&muxed.path), chapters(&reference));
    assert_eq!(muxed.each("language_ietf"), [&json!("und"), &json!("ja")]);
}

/// The hashes of all pictures in the order in which they are shown.
fn extract_frames(path: &Path) -> Vec<String> {
    #[rustfmt::skip]
    let output = run("ffmpeg", &[
        "-v", "error", "-nostdin", "-i", text(path), "-map", "0:v:0", "-fps_mode", "passthrough",
        "-f", "framemd5", "-",
    ]);
    let lines = output.lines().filter(|line| !line.starts_with('#'));
    let hashes = lines.map(|line| line.rsplit(", ").next().expect("a hash"));
    hashes.map(str::to_owned).collect()
}

#[test]
fn bdinfo_and_identify_read_the_authored_disc() {
    let disc = two_clips("playlist-identify");
    let run = bdtools(&[
        "bdinfo",
        "--list",
        text(&disc.root),
        "--short-playlist-seconds",
        "0",
    ]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stdout.contains("00000.MPLS     00:00:07"),
        "{}",
        run.stdout
    );

    let run = bdtools(&["identify", "-J", "--playlist", "00000", text(&disc.root)]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let json: Value = serde_json::from_str(&run.stdout).expect("JSON");
    assert_eq!(json["container"]["type"], "Blu-ray playlist");
    let track = |tid: usize, name: &str| json["tracks"][tid]["properties"][name].clone();
    assert_eq!(track(0, "codec_id"), "V_MPEG4/ISO/AVC");
    assert_eq!(track(0, "stream_id"), VIDEO_PID);
    assert_eq!(track(1, "codec_id"), "A_AC3");
    assert_eq!(track(1, "stream_id"), AUDIO_PID);
    assert_eq!(track(1, "language"), "jpn");
}

#[test]
fn another_angle_is_another_clip() {
    let disc = two_clips("playlist-angle");
    for (angle, clip) in [("1", "00001"), ("2", "00002"), ("3", "00001")] {
        let name = format!("playlist-angle-{angle}.mkv");
        let args = ["--angle", angle, "--playlist", "00001", text(&disc.root)];
        let pictures = extract_frames(&merge(&name, &args).path);
        assert_eq!(pictures[0], extract_frames(&disc.clip_path(clip))[0]);
    }
}

#[test]
fn a_clip_can_be_played_again() {
    let disc = Disc::new("playlist-again");
    let source = avc_clip("playlist-first.m2ts", "testsrc2", 8, "ac3");
    disc.clip("00001", &read(&source), &STREAMS);
    let start = start_of(&source);
    let second_group = start + pictures(120);
    let group = pictures(24);
    let item = |start, length| Item {
        clip: "00001",
        angles: &[],
        times: (start, start + length),
    };
    // On without a gap, back to the start, and into the middle.
    let items = [
        item(start, group),
        item(start + group, group),
        item(start, group),
        item(second_group, group),
        item(second_group, group),
    ];
    disc.playlist("00000", &STREAMS, &items, None, &[]);
    let muxed = merge(
        "playlist-again.mkv",
        &["--playlist", "00000", text(&disc.root)],
    );
    let clip = extract_frames(&source);
    let groups = [0, 24, 0, 120, 120].map(|start| &clip[start..start + 24]);
    assert_eq!(extract_frames(&muxed.path), groups.concat());
    let times = sorted_times(&muxed.frames()[&1]);
    for (i, time) in times.iter().enumerate() {
        assert!((time - i as f64 * PICTURE).abs() < 1.0, "{i}: {time}");
    }
}

#[test]
fn lpcm_becomes_plain_pcm() {
    let disc = Disc::new("playlist-lpcm");
    let streams = [STREAMS[0], stream(AUDIO_PID, LPCM, "eng")];
    for (stem, format, bits) in [("00016", "s16", 16), ("00024", "s32", 24)] {
        let name = format!("playlist-lpcm-{bits}.m2ts");
        let audio = format!("pcm_bluray -sample_fmt {format}");
        let source = avc_clip(&name, "testsrc2", 2, &audio);
        disc.clip(stem, &read(&source), &streams);
        let items = [Item {
            clip: stem,
            angles: &[],
            times: (start_of(&source), start_of(&source) + 3 * SECOND),
        }];
        disc.playlist(stem, &streams, &items, None, &[]);
        let name = format!("playlist-lpcm-{bits}.mkv");
        let muxed = merge(&name, &["--playlist", stem, text(&disc.root)]);
        assert_eq!(muxed.track(1, "codec_id"), "A_PCM/INT/LIT");
        assert_eq!(muxed.track(1, "audio_bits_per_sample"), bits);
        assert_eq!(decoded(&muxed.path, "0:a:0"), decoded(&source, "0:a:0"));
    }
}

#[test]
fn text_subtitles_come_from_a_clip_of_their_own() {
    let disc = Disc::new("playlist-text");
    let source = avc_clip("playlist-first.m2ts", "testsrc2", 8, "ac3");
    disc.clip("00001", &read(&source), &STREAMS);
    // The dialog in front of the start and the one at the end are not a part of the playlist.
    let second = 90_000;
    let dialogs = [
        (9 * second, 10 * second),
        (10 * second, 11 * second),
        (12 * second, 25 * second / 2),
        (16 * second, 17 * second),
    ];
    let text_stream = stream(TEXT_PID, TEXT, "deu");
    disc.clip("00100", &text_clip(&dialogs), &[text_stream]);
    let start = start_of(&source);
    let items = [Item {
        clip: "00001",
        angles: &[],
        times: (start, start + 7 * SECOND),
    }];
    let path = TextPath {
        clip: "00100",
        times: (10 * SECOND, 16 * SECOND),
        sync: start + SECOND,
    };
    let streams = [STREAMS[0], STREAMS[1], text_stream];
    disc.playlist("00000", &streams, &items, Some(&path), &[]);
    let output = out("playlist-text.mkv");
    let args = ["merge", "-q", "-o", text(&output), "--playlist", "00000"];
    let run = bdtools(&[&args[..], &[text(&disc.root)]].concat());
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let json = identify(&output);
    let track = &json["tracks"][2]["properties"];
    assert_eq!(track["codec_id"], "S_HDMV/TEXTST");
    assert_eq!(track["language"], "ger");
    // The style segment.
    assert_eq!(track["codec_private_data"], "81000401020304");
    let frames = &frames(&output)[&3];
    let times: Vec<f64> = frames.iter().map(|frame| frame.0).collect();
    assert_eq!(times, [1000.0, 3000.0]);
    let run = bdtools(&["info", "-s", text(&output)]);
    let line = run
        .stdout
        .lines()
        .find(|line| line.contains("track 3") && line.contains("00:00:03"));
    assert!(
        line.is_some_and(|line| line.contains("duration 00:00:00.500")),
        "{line:?}"
    );
}

#[test]
fn the_layers_of_dolby_vision_become_one_track() {
    let disc = Disc::new("playlist-dovi");
    let sources = "-filter_complex [0:v]split[a][b];[b]negate[c] -map [a] -map [c]";
    let options = format!(
        "{sources} -c:v libx265 -streamid 0:4113 -streamid 1:4117 \
         -x265-params log-level=none:keyint=24:scenecut=0:b-adapt=0"
    );
    let source = clip("playlist-dovi.m2ts", "testsrc2", 3, &options);
    let streams = [stream(VIDEO_PID, HEVC, ""), stream(0x1015, HEVC, "")];
    disc.clip("00001", &read(&source), &streams);
    let start = start_of(&source);
    let items = [Item {
        clip: "00001",
        angles: &[],
        times: (start, start + 3 * SECOND),
    }];
    disc.playlist("00000", &streams, &items, None, &[]);
    let args = ["--playlist", "00000", text(&disc.root)];
    let joined = merge("playlist-dovi.mkv", &args);
    assert_eq!(joined.each("type"), ["video"]);
    let info = joined.info();
    assert!(info.contains("Dolby Vision enhancement-layer"), "{info}");
    assert_eq!(decoded(&joined.path, "0:0"), decoded(&source, "0:0"));

    let flag = ["--keep-dolby-vision-layers-separate"];
    let separate = merge("playlist-layers.mkv", &[&flag[..], &args].concat());
    assert_eq!(separate.each("type"), ["video", "video"]);
    assert_eq!(decoded(&separate.path, "0:1"), decoded(&source, "0:1"));
}

#[test]
fn the_only_long_playlist_is_taken() {
    let disc = two_clips("playlist-only");
    let options = "-pix_fmt yuv420p -c:v libx264 -g 240 -c:a ac3";
    let long = clip("playlist-long.m2ts", "testsrc2", 130, options);
    disc.clip("00003", &read(&long), &STREAMS);
    let items = [Item {
        clip: "00003",
        angles: &[],
        times: (start_of(&long), start_of(&long) + 130 * SECOND),
    }];
    disc.playlist("00800", &STREAMS, &items, None, &[]);
    let output = out("playlist-only.mkv");
    let run = bdtools(&["merge", "-o", text(&output), text(&disc.root)]);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    assert!(
        run.stdout.contains("Using playlist 00800.MPLS\n"),
        "{}",
        run.stdout
    );
    let muxed = check(output);
    assert!((seconds(&muxed) - 130.0).abs() < 0.1);
}

#[test]
fn a_missing_clip_is_named() {
    let disc = two_clips("playlist-missing");
    fs::remove_file(disc.clip_path("00002")).expect("remove a clip");
    let output = out("playlist-missing.mkv");
    let args = ["merge", "-q", "-o", text(&output), "--playlist", "00000"];
    let run = bdtools(&[&args[..], &[text(&disc.root)]].concat());
    assert_eq!(run.code, Some(2));
    assert!(
        run.stderr.to_lowercase().contains("00002.m2ts"),
        "{}",
        run.stderr
    );
}

#[test]
fn playlists_can_be_split_and_appended() {
    let folder = format!("{FIXTURES}/BigBuckBunny");
    let output = out("playlist-part.mkv");
    let args = [
        "merge",
        "-q",
        "-o",
        text(&output),
        "--split",
        "duration:10s",
    ];
    let run = bdtools(&[&args[..], &["--playlist", "00000", &folder]].concat());
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let parts: Vec<Muxed> = (1..=3)
        .map(|number| check(out(&format!("playlist-part-{number:03}.mkv"))))
        .collect();
    let count = |muxed: &Muxed| muxed.frames()[&1].len();
    assert_eq!(parts.iter().map(count).sum::<usize>(), 722);

    let disc = two_clips("playlist-append");
    let one = ["--playlist", "00001", text(&disc.root)];
    let single = merge("playlist-single.mkv", &one);
    let double = merge("playlist-double.mkv", &[&one[..], &["+"], &one].concat());
    assert_eq!(count(&double), 2 * count(&single));
    assert!((seconds(&double) - 2.0 * seconds(&single)).abs() < 0.05);
}
