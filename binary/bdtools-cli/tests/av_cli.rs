//! `bdtools merge` and `identify` with files that FFmpeg reads. Other tools say what is in them.

mod muxing;

use std::path::{Path, PathBuf};

use muxing::common::{self, OUT};
use muxing::{Muxed, bdtools, check, frames, identify, merge, out, text};
use serde_json::Value;

const VIDEO: &str = "testsrc2=size=160x128:rate=25:duration=3";
const AUDIO: &str = "sine=frequency=440:sample_rate=48000:duration=3";

/// The file `name` that ffmpeg makes from a video and an audio source with these options,
/// separated by spaces.
fn sample(name: &str, options: &str) -> PathBuf {
    let mut args = vec!["-nostdin", "-v", "error", "-y"];
    args.extend(["-f", "lavfi", "-i", VIDEO, "-f", "lavfi", "-i", AUDIO]);
    args.extend(options.split_whitespace());
    args.extend(["-strict", "-2", OUT]);
    common::media(name, "ffmpeg", &args)
}

/// The hash of each decoded picture, or of all samples.
fn decoded(file: &Path, stream: &str) -> Vec<String> {
    let format = if stream.starts_with('v') {
        "framemd5"
    } else {
        "md5"
    };
    let map = format!("0:{stream}");
    #[rustfmt::skip]
    let output = common::run("ffmpeg", &[
        "-nostdin", "-v", "error", "-i", text(file), "-map", &map,
        "-fps_mode", "passthrough", "-f", format, "-",
    ]);
    let lines = output.lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| line.rsplit(',').next().expect("a hash").trim().to_owned())
        .collect()
}

/// Compares the number of frames and their times since the first one of the track with what mkvmerge
/// writes. It moves all tracks instead of writing the CodecDelay of the audio, so the times
/// themselves can differ by that.
fn check_times(muxed: &Muxed, input: &Path) {
    let name = input.file_name().expect("a name").to_str().expect("UTF-8");
    let reference = common::media(
        &format!("{name}.mkvmerge.mkv"),
        "mkvmerge",
        &["-q", "-o", OUT, "--disable-lacing", name],
    );
    let (frames, expected) = (muxed.frames(), frames(&reference));
    assert_eq!(frames.len(), expected.len());
    for (track, expected) in expected {
        assert_eq!(frames[&track].len(), expected.len(), "track {track}");
        let (first, first_expected) = (frames[&track][0].0, expected[0].0);
        for (frame, expected) in frames[&track].iter().zip(expected) {
            let difference = (frame.0 - first) - (expected.0 - first_expected);
            assert!(difference.abs() <= 1.0, "{frame:?} {expected:?}");
        }
    }
}

fn muxing_app(muxed: &Muxed) -> &str {
    let app = muxed.container("muxing_application");
    app.as_str().expect("text")
}

#[test]
fn mp4_and_ts_files_keep_their_streams() {
    for (name, input) in [
        ("av-mp4.mkv", common::avc_aac_mp4()),
        ("av-ts.mkv", common::hevc_ac3_ts()),
    ] {
        let muxed = merge(name, &[text(&input)]);
        for stream in ["v:0", "a:0"] {
            assert_eq!(decoded(&muxed.path, stream), decoded(&input, stream));
        }
        check_times(&muxed, &input);
        let app = muxing_app(&muxed);
        assert!(
            app.contains(" (libavformat 63.") && app.ends_with(')'),
            "{app}"
        );
        let writing = muxed.container("writing_application");
        assert!(!writing.as_str().expect("text").contains("libavformat"));
    }
    let native = merge("av-native.mkv", &[text(&common::ref_mkv())]);
    assert!(!muxing_app(&native).contains("libavformat"));
}

#[test]
fn files_in_pieces_are_one_input() {
    let input = common::hevc_ac3_ts();
    let data = std::fs::read(&input).expect("read a sample");
    let (first, second) = data.split_at(60_000);
    let pieces = [("av-piece-1", first), ("av-piece-2", second)].map(|(name, data)| {
        std::fs::write(out(name), data).expect("write a piece");
        out(name)
    });
    let [first, second] = &pieces;
    let muxed = merge("av-pieces.mkv", &["(", text(first), text(second), ")"]);
    let whole = merge("av-whole.mkv", &[text(&input)]);
    assert_eq!(muxed.frames(), whole.frames());
}

/// Video, DTS and subtitles with settings that libavformat does not know.
fn dts_mkv() -> PathBuf {
    common::subs_srt();
    sample("av_dts.mkv", "-c:v libx264 -bf 2 -c:a dca -ac 2");
    #[rustfmt::skip]
    let args = [
        "-q", "-o", OUT, "--track-name", "1:Main", "--stereo-mode", "0:1", "av_dts.mkv", "subs.srt",
    ];
    common::media("dts.mkv", "mkvmerge", &args)
}

#[test]
fn matroska_tracks_can_be_changed_by_ffmpeg() {
    let source = dts_mkv();
    let muxed = merge("av-core.mkv", &["--reduce-to-core", "1", text(&source)]);
    let expected = Muxed {
        json: identify(&source),
        path: source,
    };
    for name in [
        "type",
        "codec",
        "uid",
        "number",
        "track_name",
        "stereo_mode",
        "language",
    ] {
        assert_eq!(muxed.each(name), expected.each(name), "{name}");
    }
    assert_eq!(*muxed.track(1, "track_name"), "Main");
    assert_eq!(decoded(&muxed.path, "a:0"), decoded(&expected.path, "a:0"));
    let (frames, expected) = (muxed.frames(), expected.frames());
    // Only the audio came from FFmpeg.
    assert_eq!((&frames[&1], &frames[&3]), (&expected[&1], &expected[&3]));
    assert_eq!(frames[&2].len(), expected[&2].len());
    for (frame, expected) in frames[&2].iter().zip(&expected[&2]) {
        // mkvmerge laces the frames, and libavformat rounds the times inside of a lace.
        assert!((frame.0 - expected.0).abs() < 2.0, "{frame:?} {expected:?}");
        assert_eq!((frame.1, &frame.2), (expected.1, &expected.2));
    }
    assert!(muxing_app(&muxed).contains("libavformat"));
}

#[test]
fn tracks_are_selected_and_described_by_options() {
    let input = sample(
        "av_two_languages.mp4",
        "-map 0 -map 1 -map 1 -c:v libx264 -c:a aac -metadata:s:a:0 language=jpn \
         -metadata:s:a:1 language=eng -disposition:a:0 0 -disposition:a:1 default",
    );
    let all = merge("av-all.mkv", &[text(&input)]);
    assert_eq!(all.each("language"), ["und", "jpn", "eng"]);
    let default = all.each("default_track");
    assert_eq!(default, [true, false, true]);

    #[rustfmt::skip]
    let args = [
        "--default-language", "fr", "-a", "ja", "--language", "1:de", "--track-name", "0:Picture",
        "--sync", "1:100", text(&input),
    ];
    let muxed = merge("av-options.mkv", &args);
    assert_eq!(muxed.each("type"), ["video", "audio"]);
    assert_eq!(muxed.each("language"), ["fre", "ger"]);
    assert_eq!(*muxed.track(0, "track_name"), "Picture");
    assert_eq!(muxed.frames()[&1], all.frames()[&1]);
    let first = |muxed: &Muxed| muxed.frames()[&2][0].0;
    assert_eq!(first(&muxed), first(&all) + 100.0);
}

#[test]
fn a_raw_stream_gets_the_wanted_frame_rate() {
    let input = sample("av_raw.h264", "-map 0 -c:v libx264 -bf 2 -g 24");
    let plain = merge("av-raw.mkv", &[text(&input)]);
    assert_eq!(*plain.track(0, "default_duration"), 40_000_000);
    let options = [
        "--default-duration",
        "0:24000/1001p",
        "--fix-bitstream-timing-information",
        "0",
    ];
    let slow = merge("av-raw-slow.mkv", &[&options[..], &[text(&input)]].concat());
    assert_eq!(*slow.track(0, "default_duration"), 41_708_333);
    assert_eq!(decoded(&slow.path, "v:0"), decoded(&input, "v:0"));
    let (plain, slow) = (plain.frames(), slow.frames());
    assert_eq!(plain[&1].len(), 75);
    for (plain, slow) in plain[&1].iter().zip(&slow[&1]) {
        let expected = plain.0 / 40.0 * 1001.0 / 24.0;
        assert!((slow.0 - expected).abs() <= 1.0, "{plain:?} {slow:?}");
    }
    // The stream says it, too.
    #[rustfmt::skip]
    let rate = common::run("ffprobe", &[
        "-v", "error", "-show_entries", "stream=r_frame_rate", "-of", "csv=p=0",
        text(&out("av-raw-slow.mkv")),
    ]);
    assert_eq!(rate.trim(), "24000/1001");
}

#[test]
fn codec_options_reach_the_track() {
    let mp4 = common::avc_aac_mp4();
    let frequency = |muxed: &Muxed| {
        let info = muxed.info();
        info.contains("+ OutputSamplingFrequency: 96000")
    };
    let sbr = merge("av-sbr.mkv", &["--aac-is-sbr", "1", text(&mp4)]);
    assert!(frequency(&sbr));
    // The same for a Matroska file, and off again.
    let native = common::ref_mkv();
    let sbr = merge("av-sbr-native.mkv", &["--aac-is-sbr", "1", text(&native)]);
    assert!(frequency(&sbr));
    let plain = merge("av-no-sbr.mkv", &["--aac-is-sbr", "1:0", text(&sbr.path)]);
    assert!(!frequency(&plain));

    let avi = sample(
        "av_mjpeg.avi",
        "-c:v mjpeg -pix_fmt yuvj420p -c:a ac3 -dialnorm -20",
    );
    #[rustfmt::skip]
    let args = [
        "--fourcc", "0:mjpg", "--remove-dialog-normalization-gain", "-1", text(&avi),
    ];
    let muxed = merge("av-fourcc.mkv", &args);
    let private = muxed.track(0, "codec_private_data").as_str().expect("hex");
    assert_eq!(&private[32..40], "6d6a7067");
    assert_eq!(decoded(&muxed.path, "a:0"), decoded(&avi, "a:0"));
    let plain = merge("av-gain.mkv", &[text(&avi)]);
    assert_ne!(muxed.frames()[&2], plain.frames()[&2]);
}

/// The text of the only track.
fn subtitles(muxed: &Path) -> String {
    let file = muxed.with_extension("srt");
    let run = bdtools(&[
        "extract",
        "tracks",
        text(muxed),
        &format!("0:{}", text(&file)),
    ]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    std::fs::read_to_string(file).expect("read subtitles")
}

fn mux_subtitles(name: &str, args: &[&str]) -> PathBuf {
    let path = out(name);
    let run = bdtools(&[&["merge", "-q", "-o", text(&path)], args].concat());
    assert_eq!((run.code, &*run.stderr), (Some(0), ""), "{args:?}");
    path
}

#[test]
fn subtitles_become_utf8() {
    let srt = |text: &[u8]| [b"1\n00:00:01,000 --> 00:00:02,000\n", text, b"\n\n"].concat();
    let shift_jis = common::binary_file("av_shift_jis.srt", &srt(b"\x83\x65\x83\x58\x83\x67"));
    let latin = common::binary_file("av_latin.srt", &srt(b"\x80 caf\xE9"));
    let utf16: Vec<u8> = std::iter::once(0xFEFF)
        .chain("1\n00:00:01,000 --> 00:00:02,000\nテスト\n\n".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let utf16 = common::binary_file("av_utf16.srt", &utf16);
    for (name, args, expected) in [
        (
            "av-sjis.mkv",
            &["--sub-charset", "0:shift_jis", text(&shift_jis)][..],
            "テスト",
        ),
        (
            "av-latin.mkv",
            &["--sub-charset", "0:windows-1252", text(&latin)],
            "€ café",
        ),
        ("av-utf16.mkv", &[text(&utf16)], "テスト"),
    ] {
        let muxed = mux_subtitles(name, args);
        let expected = format!("1\n00:00:01,000 --> 00:00:02,000\n{expected}\n\n");
        assert_eq!(subtitles(&muxed), expected);
    }

    // Without the option the bytes stay, and a Matroska file can still be repaired.
    let raw = out("av-sjis-raw.mkv");
    let run = bdtools(&["merge", "-q", "-o", text(&raw), text(&shift_jis)]);
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("--sub-charset"), "{}", run.stderr);
    let args = ["--sub-charset", "0:shift_jis", text(&raw)];
    let fixed = mux_subtitles("av-sjis-fixed.mkv", &args);
    assert!(subtitles(&fixed).contains("テスト"));
}

#[test]
fn chapters_title_and_cover_are_kept() {
    common::text_file(
        "av_metadata.txt",
        ";FFMETADATA1\ntitle=Film\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=One\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1500\nEND=3000\ntitle=Two\n",
    );
    let cover = sample("av_cover.png", "-map 0 -frames:v 1");
    let input = sample(
        "av_cover.mp4",
        "-i av_cover.png -i av_metadata.txt -map 0 -map 1 -map 2 -map_metadata 3 -map_chapters 3 \
         -c:v:0 libx264 -c:v:1 copy -disposition:v:1 attached_pic -c:a aac",
    );
    let muxed = merge("av-cover.mkv", &[text(&input)]);
    assert_eq!(muxed.each("type"), ["video", "audio"]);
    assert_eq!(*muxed.container("title"), "Film");
    let attachment = &muxed.json["attachments"][0];
    assert_eq!(attachment["file_name"], "cover.png");
    assert_eq!(attachment["content_type"], "image/png");
    let extracted = out("av-cover.png");
    let run = bdtools(&[
        "extract",
        "attachments",
        text(&muxed.path),
        &format!("1:{}", text(&extracted)),
    ]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let read = |path: &Path| std::fs::read(path).expect("read a picture");
    assert!(read(&extracted) == read(&cover));

    let run = bdtools(&["extract", "chapters", "-s", text(&muxed.path)]);
    assert_eq!(
        run.stdout,
        "CHAPTER01=00:00:00.000\nCHAPTER01NAME=One\n\
         CHAPTER02=00:00:01.500\nCHAPTER02NAME=Two\n"
    );
}

#[test]
fn pcm_from_a_disc_becomes_common_pcm() {
    for (name, format, bits) in [("av_pcm16.m2ts", "s16", 16), ("av_pcm24.m2ts", "s32", 24)] {
        let options =
            format!("-c:v mpeg2video -c:a pcm_bluray -ac 2 -sample_fmt {format} -f mpegts");
        let input = sample(name, &options);
        let muxed = merge(&format!("{name}.mkv"), &[text(&input)]);
        assert_eq!(*muxed.track(1, "codec_id"), "A_PCM/INT/LIT");
        assert_eq!(*muxed.track(1, "audio_bits_per_sample"), bits);
        // As 32 bits, so that nothing is rounded away.
        let samples = |file: &Path| {
            #[rustfmt::skip]
            let args = [
                "-nostdin", "-v", "error", "-i", text(file), "-map", "0:a", "-c:a", "pcm_s32le",
                "-f", "md5", "-",
            ];
            common::run("ffmpeg", &args)
        };
        assert_eq!(samples(&muxed.path), samples(&input));
    }
}

#[test]
fn inputs_can_be_appended_and_split() {
    let mp4 = common::avc_aac_mp4();
    let appended = format!("+{}", text(&mp4));
    let muxed = merge("av-appended.mkv", &[text(&mp4), &appended]);
    let once = decoded(&mp4, "v:0");
    assert_eq!(decoded(&muxed.path, "v:0"), [&once[..], &once].concat());

    let ts = sample(
        "av_split.ts",
        "-c:v libx265 -x265-params log-level=none:keyint=25:open-gop=0 -c:a ac3",
    );
    let output = out("av-split-%d.mkv");
    let args = [
        "merge",
        "-q",
        "-o",
        text(&output),
        "--split",
        "duration:1s",
        text(&ts),
    ];
    let run = bdtools(&args);
    assert_eq!((run.code, &*run.stderr), (Some(0), ""));
    let mut pictures = Vec::new();
    for number in 1..=3 {
        let part = check(out(&format!("av-split-{number}.mkv")));
        pictures.extend(decoded(&part.path, "v:0"));
    }
    assert_eq!(pictures, decoded(&ts, "v:0"));
}

fn json(path: &Path, code: i32) -> Value {
    let run = bdtools(&["identify", "-J", text(path)]);
    assert_eq!(run.code, Some(code), "{}", run.stderr);
    serde_json::from_str(&run.stdout).expect("JSON")
}

#[test]
fn files_are_identified() {
    let mp4 = json(&common::avc_aac_mp4(), 0);
    assert_eq!(mp4["container"]["type"], "QuickTime / MOV");
    assert_eq!(mp4["container"]["recognized"], true);
    let video = &mp4["tracks"][0];
    assert_eq!((&video["id"], &video["type"]), (&0.into(), &"video".into()));
    let codec = video["codec"].as_str().expect("text");
    assert!(
        codec.starts_with("H.264") && codec.ends_with("(High)"),
        "{codec}"
    );
    let video = &video["properties"];
    assert_eq!(video["codec_id"], "V_MPEG4/ISO/AVC");
    assert_eq!(video["pixel_dimensions"], "320x240");
    assert_eq!(video["display_dimensions"], "320x240");
    assert_eq!(video["default_duration"], 41_708_333);
    assert_eq!(video["default_track"], true);
    let audio = &mp4["tracks"][1]["properties"];
    assert_eq!(audio["audio_channels"], 1);
    assert_eq!(audio["audio_sampling_frequency"], 48_000);

    let ts = json(&common::hevc_ac3_ts(), 0);
    assert_eq!(ts["tracks"][0]["properties"]["stream_id"], 0x100);
    assert_eq!(ts["tracks"][1]["properties"]["codec_id"], "A_AC3");

    let run = bdtools(&["identify", text(&common::subs_srt())]);
    assert_eq!(run.code, Some(0));
    assert!(
        run.stdout
            .ends_with("Track ID 0: subtitles (SubRip subtitle)\n"),
        "{}",
        run.stdout
    );
}

#[test]
fn tracks_without_a_mapping_are_listed_but_not_copied() {
    let input = sample("av_unmapped.mov", "-c:v libx264 -c:a adpcm_ima_qt");
    let description = json(&input, 1);
    let tracks = &description["tracks"];
    assert_eq!(tracks[0].get("supported"), None);
    assert_eq!(tracks[1]["supported"], false);
    assert_eq!(tracks[1]["codec"], "ADPCM IMA QuickTime");
    assert_eq!(tracks[1]["properties"]["audio_channels"], 1);

    let output = out("av-unmapped.mkv");
    let merge = |args: &[&str]| {
        bdtools(&[&["merge", "-q", "-o", text(&output)], args, &[text(&input)]].concat())
    };
    assert_eq!(merge(&[]).code, Some(1));
    assert_eq!(check(output.clone()).each("type"), ["video"]);
    assert_eq!(merge(&["-a", "1"]).code, Some(2));
}

#[test]
fn damaged_files_are_not_unknown() {
    let data = std::fs::read(common::avc_aac_mp4()).expect("read a sample");
    let cut = out("av-cut.mp4");
    std::fs::write(&cut, &data[..data.len() / 2]).expect("write a file");
    let run = bdtools(&["identify", text(&cut)]);
    assert_eq!(run.code, Some(2));

    // Packets that a transport stream lost are reported when it has been read.
    let mut data = std::fs::read(common::hevc_ac3_ts()).expect("read a sample");
    data.drain(188 * 300..188 * 303);
    let lost = out("av-lost.ts");
    std::fs::write(&lost, &data).expect("write a file");
    let output = out("av-lost.mkv");
    let run = bdtools(&["merge", "-q", "-o", text(&output), text(&lost)]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.stderr.contains("corrupt packet(s) were left out"),
        "{}",
        run.stderr
    );
    assert_eq!(
        identify(&output)["tracks"].as_array().map(Vec::len),
        Some(2)
    );
}

const BIG_BUCK_BUNNY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../library/bdinfo/tests/fixtures/BigBuckBunny"
);

/// The stream file of the disc. Its packets without a payload have wrong continuity counters.
fn disc_stream() -> PathBuf {
    Path::new(BIG_BUCK_BUNNY).join("BDMV/STREAM/00000.m2ts")
}

#[test]
fn transport_streams_from_discs_keep_all_pictures() {
    let playlist = merge(
        "av-disc-playlist.mkv",
        &["--playlist", "00000", BIG_BUCK_BUNNY],
    );
    let expected = playlist.frames();
    assert_eq!(expected[&1].len(), 722);
    let hashes = |path: &Path| ["v:0", "a:0"].map(|stream| decoded(path, stream));
    let expected_hashes = hashes(&playlist.path);

    let timestamped = disc_stream();
    let data = std::fs::read(&timestamped).expect("read the stream file");
    let packets = data
        .as_chunks::<192>()
        .0
        .iter()
        .flat_map(|packet| &packet[4..]);
    // The name does not tell the format.
    let plain = out("av-disc-plain.bin");
    std::fs::write(&plain, packets.copied().collect::<Vec<_>>()).expect("write a file");
    // The second half begins inside a packet.
    let halves = ["av-disc-half-1.m2ts", "av-disc-half-2.m2ts"].map(out);
    let (first, second) = data.split_at(data.len() / 2 + 6);
    std::fs::write(&halves[0], first).expect("write a file");
    std::fs::write(&halves[1], second).expect("write a file");

    let halves = ["(", text(&halves[0]), text(&halves[1]), ")"];
    for (name, input) in [
        ("av-disc-timestamped.mkv", &[text(&timestamped)][..]),
        ("av-disc-plain.mkv", &[text(&plain)]),
        ("av-disc-halves.mkv", &halves),
    ] {
        let muxed = merge(name, input);
        assert!(muxed.frames() == expected, "{name}");
        assert_eq!(hashes(&muxed.path), expected_hashes, "{name}");
    }
}

#[test]
fn a_gap_in_a_transport_stream_is_reported() {
    let data = std::fs::read(disc_stream()).expect("read the stream file");
    // Three packets of the video with a payload from the middle of the file.
    let is_video = |packet: &[u8]| {
        packet[5] & 0x1F == 0x10
            && packet[6] == 0x11
            && packet[5] & 0x40 == 0
            && packet[7] & 0x10 != 0
    };
    let mut dropped = 0;
    let mut damaged = Vec::with_capacity(data.len());
    for (i, packet) in data.as_chunks::<192>().0.iter().enumerate() {
        if i > data.len() / 192 / 2 && dropped < 3 && is_video(packet) {
            dropped += 1;
        } else {
            damaged.extend_from_slice(packet);
        }
    }
    let input = out("av-gap.m2ts");
    std::fs::write(&input, damaged).expect("write a file");
    let run = bdtools(&["merge", "-q", "-o", text(&out("av-gap.mkv")), text(&input)]);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("corrupt packet(s)"), "{}", run.stderr);
}
