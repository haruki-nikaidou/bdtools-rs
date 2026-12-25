//! `bdtools encode`: tracks are encoded on their way into the output. Other tools say what is in it.

mod authoring;
mod muxing;

use std::path::{Path, PathBuf};

use authoring::{Disc, HEVC, Item, VIDEO_PID, start_of, stream};
use muxing::common::{self, OUT, run};
use muxing::{Muxed, Run, bdtools, check, merge, out, text};

const FRAME: f64 = 1001.0 / 24_000.0;

const DISC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../library/bdinfo/tests/fixtures/BigBuckBunny"
);

fn run_encode(output: &Path, args: &[&str]) -> Run {
    bdtools(&[&["encode", "-q", "-o", text(output)], args].concat())
}

/// Runs `bdtools encode -o <name> <args>`, which must exit with 0 and print no warning, and checks
/// the output.
fn encode(name: &str, args: &[&str]) -> Muxed {
    let path = out(name);
    let run = run_encode(&path, args);
    // Some encoders write their settings to stderr, whatever the log level.
    assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
    assert!(!run.stderr.contains("Warning"), "{args:?}: {}", run.stderr);
    assert_eq!(run.stdout, "", "{args:?}");
    check(path)
}

/// Entries of a stream as ffprobe prints them.
fn probe(file: &Path, stream: &str, entries: &str) -> Vec<String> {
    #[rustfmt::skip]
    let output = run("ffprobe", &[
        "-v", "error", "-select_streams", stream, "-show_entries", entries, "-of", "csv=p=0",
        text(file),
    ]);
    let line = output.lines().next().expect("a stream");
    line.split(',').map(str::to_owned).collect()
}

fn codecs(file: &Path) -> [String; 2] {
    ["v:0", "a:0"].map(|stream| probe(file, stream, "stream=codec_name").remove(0))
}

fn duration(file: &Path) -> f64 {
    probe(file, "v:0", "format=duration")[0]
        .parse()
        .expect("a number")
}

/// The hash of all decoded samples.
fn samples(file: &Path) -> String {
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-i", text(file), "-map", "0:a:0", "-f", "md5", "-",
    ];
    run("ffmpeg", &args)
}

/// The hash of each decoded picture.
fn pictures(file: &Path) -> Vec<String> {
    #[rustfmt::skip]
    let output = run("ffmpeg", &[
        "-nostdin", "-v", "error", "-i", text(file), "-map", "0:v:0", "-fps_mode", "passthrough",
        "-f", "framemd5", "-",
    ]);
    let lines = output.lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| line.rsplit(',').next().expect("a hash").trim().to_owned())
        .collect()
}

#[test]
fn video_and_audio_are_encoded() {
    for (name, input) in [
        ("encode-mkv.mkv", common::ref_mkv()),
        ("encode-mp4.mkv", common::avc_aac_mp4()),
        ("encode-ts.mkv", common::hevc_ac3_ts()),
    ] {
        #[rustfmt::skip]
        let encoded = encode(name, &[
            "--video-codec", "0:libx264", "--crf", "0:30", "--audio-codec", "1:flac", text(&input),
        ]);
        assert_eq!(codecs(&encoded.path), ["h264", "flac"]);
        assert_eq!(samples(&encoded.path), samples(&input), "{name}");
        assert_eq!(pictures(&encoded.path).len(), pictures(&input).len());
        let copy = merge(&format!("{name}-copy.mkv"), &[text(&input)]);
        let difference = duration(&encoded.path) - duration(&copy.path);
        assert!(difference.abs() <= FRAME, "{name}: {difference}");
        assert_eq!(
            encoded.track(0, "default_duration"),
            copy.track(0, "default_duration")
        );
        // The frames of the tracks take turns, although the encoder keeps many of them back.
        let packets = run(
            "ffprobe",
            &[
                "-v",
                "error",
                "-show_entries",
                "packet=codec_type,dts_time",
                "-of",
                "csv=p=0",
                text(&encoded.path),
            ],
        );
        let mut newest = 0.0_f64;
        for packet in packets.lines() {
            let time = packet.split(',').nth(1).expect("a time");
            let time: f64 = time.parse().unwrap_or(newest);
            assert!(time > newest - 0.3, "{name}: {time} after {newest}");
            newest = newest.max(time);
        }
    }
}

#[test]
fn statistics_describe_the_encoded_frames() {
    let input = common::ref_mkv();
    let args = ["--audio-codec", "1:flac", text(&input)];
    let encoded = encode("encode-statistics.mkv", &args);
    for (index, frames) in encoded.frames().into_values().enumerate() {
        let bytes: u64 = frames.iter().map(|(_, size, _)| size).sum();
        let tag = |name| encoded.track(index, name).as_str().expect("a tag");
        assert_eq!(tag("tag_number_of_bytes"), bytes.to_string());
        assert_eq!(tag("tag_number_of_frames"), frames.len().to_string());
    }
}

#[test]
fn tracks_that_are_not_encoded_stay_as_they_are() {
    for (name, input) in [
        ("encode-audio-mkv.mkv", common::ref_mkv()),
        ("encode-audio-mp4.mkv", common::avc_aac_mp4()),
    ] {
        #[rustfmt::skip]
        let encoded = encode(name, &[
            "--audio-codec", "1:libopus", "--bitrate", "1:96k", text(&input),
        ]);
        assert_eq!(codecs(&encoded.path), ["h264", "opus"]);
        assert_eq!(pictures(&encoded.path), pictures(&input));
    }
    // Without any encoding option it is a merge.
    let input = common::ref_mkv();
    #[rustfmt::skip]
    let args = ["--video-codec", "-1:copy", "--audio-codec", "1:copy", text(&input)];
    let copy = encode("encode-copy.mkv", &args);
    let merged = merge("encode-merged.mkv", &[text(&input)]);
    assert_eq!(copy.frames(), merged.frames());
}

#[test]
fn encoders_filters_and_formats_can_be_set() {
    let input = common::ref_mkv();
    #[rustfmt::skip]
    let encoded = encode("encode-options.mkv", &[
        "--threads", "2", "--video-codec", "-1:libx264", "--audio-codec", "-1:flac",
        "--preset", "0:veryfast", "--codec-option", "0:x264-params=keyint=5:scenecut=0",
        "--video-filter", "0:scale=160:120", "--pix-fmt", "0:yuv420p10le",
        "--audio-filter", "1:aresample=44100", "--stereo-mode", "0:1", text(&input),
    ]);
    let video = probe(
        &encoded.path,
        "v:0",
        "stream=codec_name,width,height,pix_fmt",
    );
    assert_eq!(video, ["h264", "160", "120", "yuv420p10le"]);
    assert_eq!(*encoded.track(0, "pixel_dimensions"), "160x120");
    assert_eq!(*encoded.track(0, "display_dimensions"), "160x120");
    assert_eq!(*encoded.track(0, "stereo_mode"), 1);
    assert_eq!(*encoded.track(1, "audio_sampling_frequency"), 44_100);
    let run = bdtools(&["info", "-s", text(&encoded.path)]);
    let lines = run.stdout.lines();
    let keyframes = lines.filter(|line| line.starts_with("I track 1,")).count();
    assert_eq!(keyframes, 96_usize.div_ceil(5));
}

#[test]
fn matroska_details_of_an_encoded_track_are_kept_or_renewed() {
    let input = common::ref_mkv();
    #[rustfmt::skip]
    let source = merge("encode-details-source.mkv", &[
        "--track-name", "0:Film", "--language", "0:ja", "--stereo-mode", "0:1",
        "--cropping", "0:2,2,2,2", "--display-dimensions", "0:640x240", text(&input),
    ]);
    // The ffmpeg command refuses H.264 that says the stereo mode in the stream, too, even its own.
    let args = ["--video-codec", "0:ffv1", text(&source.path)];
    let same_size = encode("encode-details.mkv", &args);
    for name in [
        "track_name",
        "language",
        "uid",
        "stereo_mode",
        "cropping",
        "display_dimensions",
    ] {
        assert_eq!(same_size.track(0, name), source.track(0, name), "{name}");
    }
    #[rustfmt::skip]
    let smaller = encode("encode-details-small.mkv", &[
        "--video-codec", "0:ffv1", "--video-filter", "0:scale=160:120", text(&source.path),
    ]);
    assert_eq!(*smaller.track(0, "display_dimensions"), "640x240");
    assert!(smaller.track(0, "cropping").is_null());
    assert_eq!(*smaller.track(0, "track_name"), "Film");

    // Without a display size of its own, the picture keeps its shape or gets that of the filter.
    for (filter, size) in [
        ("scale=160:120", "160x120"),
        ("scale=320:120", "320x240"),
        ("crop=160:240", "160x240"),
        ("setsar=2", "640x240"),
    ] {
        let filter = format!("0:{filter}");
        #[rustfmt::skip]
        let shaped = encode("encode-shape.mkv", &[
            "--video-codec", "0:ffv1", "--video-filter", &filter, text(&input),
        ]);
        assert_eq!(*shaped.track(0, "display_dimensions"), size, "{filter}");
    }
}

#[test]
fn static_hdr_metadata_survives() {
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=24:duration=1",
        "-pix_fmt", "yuv420p10le", "-c:v", "libx265", "-x265-params",
        "log-level=error:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:\
         range=limited:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)\
         L(10000000,1):max-cll=1000,400",
        OUT,
    ];
    // The transport stream has the metadata only in the pictures.
    for name in ["encode_hdr10.mkv", "encode_hdr10.ts"] {
        let input = common::media(name, "ffmpeg", &args);
        #[rustfmt::skip]
        let encoded = encode(&format!("{name}-encoded.mkv"), &[
            "--video-codec", "0:libx265", "--preset", "0:ultrafast",
            "--codec-option", "0:x265-params=log-level=error", text(&input),
        ]);
        assert_eq!(*encoded.track(0, "max_content_light"), 1000);
        assert_eq!(*encoded.track(0, "max_frame_light"), 400);
        assert_eq!(*encoded.track(0, "max_luminance"), 1000.0);
        assert_eq!(*encoded.track(0, "color_transfer_characteristics"), 16);
        assert!(encoded.track(0, "chromaticity_coordinates").is_string());
    }
}

#[test]
fn encoded_tracks_can_be_split_and_appended() {
    let mp4 = common::avc_aac_mp4();
    let output = out("encode-split-%d.mkv");
    #[rustfmt::skip]
    let run = run_encode(&output, &[
        "--split", "duration:2s", "--video-codec", "0:libx264", "--codec-option", "0:g=24",
        "--audio-codec", "1:flac", text(&mp4),
    ]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let parts = [1, 2].map(|number| check(out(&format!("encode-split-{number}.mkv"))));
    assert!(!out("encode-split-3.mkv").exists());
    let count: usize = parts.iter().map(|part| pictures(&part.path).len()).sum();
    assert_eq!(count, 96);
    // The audio is divided at the same time as the video.
    for part in &parts {
        let frames = part.frames();
        let end = |track| {
            frames[&track]
                .iter()
                .fold(0.0_f64, |end, frame| end.max(frame.0))
        };
        assert!((end(1) - end(2)).abs() < 150.0, "{} {}", end(1), end(2));
    }

    #[rustfmt::skip]
    let options = ["--video-codec", "0:libx264", "--audio-codec", "1:flac", text(&mp4)];
    let twice = encode(
        "encode-appended.mkv",
        &[&options[..], &["+"], &options].concat(),
    );
    assert_eq!(pictures(&twice.path).len(), 2 * 96);
}

#[test]
fn a_disc_can_be_encoded() {
    #[rustfmt::skip]
    let encoded = encode("encode-disc.mkv", &[
        "--playlist", "00000", "--video-codec", "0:libx264", "--crf", "0:30",
        "--preset", "0:ultrafast", "--audio-codec", "1:flac", DISC,
    ]);
    assert_eq!(codecs(&encoded.path), ["h264", "flac"]);
    let clip = Path::new(DISC).join("BDMV/STREAM/00000.m2ts");
    assert_eq!(samples(&encoded.path), samples(&clip));
    let count = pictures(&encoded.path).len();
    assert!((721..=723).contains(&count), "{count}");
    let copy = merge("encode-disc-copy.mkv", &["--playlist", "00000", DISC]);
    let difference = duration(&encoded.path) - duration(&copy.path);
    assert!(difference.abs() <= FRAME, "{difference}");
}

/// A clip with both layers of a video, which are the same here.
fn layers_clip() -> PathBuf {
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i",
        "testsrc2=size=320x240:rate=24000/1001:duration=2", "-map", "0", "-map", "0",
        "-c:v", "libx265", "-x265-params", "log-level=error", "-streamid", "0:4113",
        "-streamid", "1:4117", "-mpegts_m2ts_mode", "1", "-f", "mpegts", OUT,
    ];
    common::media("encode_layers.m2ts", "ffmpeg", &args)
}

#[test]
fn an_encoded_base_layer_loses_its_enhancement() {
    let clip = layers_clip();
    let disc = Disc::new("encode-layers-disc");
    let streams = [stream(VIDEO_PID, HEVC, ""), stream(0x1015, HEVC, "")];
    disc.clip(
        "00001",
        &std::fs::read(&clip).expect("read a clip"),
        &streams,
    );
    let start = start_of(&disc.clip_path("00001"));
    let item = Item {
        clip: "00001",
        angles: &[],
        times: (start, start + 2 * 45_000),
    };
    disc.playlist("00001", &streams, &[item], None, &[]);
    let output = out("encode-layers.mkv");
    #[rustfmt::skip]
    let run = run_encode(&output, &[
        "--playlist", "00001", "--video-codec", "0:libx264", text(&disc.root),
    ]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    let warnings = run
        .stderr
        .lines()
        .filter(|line| line.starts_with("Warning"));
    let warnings: Vec<_> = warnings.collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("enhancement layer is left out"),
        "{warnings:?}"
    );
    assert_eq!(check(output).each("codec"), ["AVC/H.264/MPEG-4p10"]);
}

#[test]
fn mistakes_leave_no_output() {
    let (mkv, mp4) = (common::ref_mkv(), common::avc_aac_mp4());
    let output = out("encode-mistake.mkv");
    let _ = std::fs::remove_file(&output);
    for input in [text(&mkv), text(&mp4)] {
        for (args, message) in [
            (
                &["--video-codec", "1:libx264", input][..],
                "--video-codec cannot be used for track 1",
            ),
            (
                &["--audio-codec", "0:flac", input],
                "--audio-codec cannot be used for track 0",
            ),
            (
                &["--video-codec", "0:nonsense", input],
                "unknown encoder 'nonsense'",
            ),
            (
                &["--video-codec", "0:flac", input],
                "'flac' does not encode video",
            ),
            (&["--crf", "0:30", input], "it is not encoded"),
            (
                &[
                    "--video-codec",
                    "0:libx264",
                    "--video-filter",
                    "0:nonsense",
                    input,
                ],
                "nonsense",
            ),
            (
                &[
                    "--video-codec",
                    "0:libx264",
                    "--codec-option",
                    "0:x=1",
                    input,
                ],
                "no option 'x'",
            ),
            (
                &[input, "--video-codec", "0:libx264"],
                "needs an input behind it",
            ),
            (&["--threads", "x", input], "--threads"),
        ] {
            let run = run_encode(&output, args);
            assert_eq!(run.code, Some(2), "{args:?}: {}", run.stderr);
            assert!(run.stderr.contains(message), "{args:?}: {}", run.stderr);
            assert!(!output.exists(), "{args:?}");
        }
        let run = bdtools(&[
            "merge",
            "-o",
            text(&output),
            "--video-codec",
            "0:libx264",
            input,
        ]);
        assert_eq!(run.code, Some(2));
        assert!(!output.exists());
    }
}

#[test]
fn the_progress_shows_the_speed() {
    let input = common::ref_mkv();
    let output = out("encode-progress.mkv");
    let args = [
        "encode",
        "-o",
        text(&output),
        "--video-codec",
        "0:libx264",
        text(&input),
    ];
    let run = bdtools(&args);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let last = run.stdout.lines().last().expect("a line");
    assert!(
        last.starts_with("Progress: 100% (") && last.ends_with(" fps)"),
        "{last}"
    );
    // Without encoded video there is no speed.
    let run = bdtools(&["merge", "-o", text(&output), text(&input)]);
    assert_eq!(run.stdout.lines().last(), Some("Progress: 100%"));
}
