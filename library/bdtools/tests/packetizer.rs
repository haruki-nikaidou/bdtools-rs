//! The packetizers on real streams: what they write must decode to the same pictures and samples
//! as the input and have the timestamps that mkvmerge finds.

mod common;
mod remux;

use std::fs;
use std::path::{Path, PathBuf};

use bdtools::matroska::schema::ids;
use bdtools::matroska::track::{self, TrackKind};
use bdtools::mux::options::TrackOptions;
use bdtools::packetizer::PacketizerOptions;
use bdtools::source::av::TrackPlan;

use common::{OUT, media, run};
use remux::{ReadTrack, read_tracks, remux, remux_layers};

const VIDEO: &str = "testsrc2=size=160x128:rate=24000/1001:duration=2";
const AUDIO: &str = "sine=frequency=440:sample_rate=48000:duration=1,volume=0.5";
const MS: i64 = 1_000_000;

/// The file `name` that ffmpeg makes from `source` with the given options, separated by spaces.
fn sample(name: &str, source: &str, options: &str) -> PathBuf {
    let mut args = vec!["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", source];
    args.extend(options.split_whitespace());
    // Experimental encoders and codec tags.
    args.extend(["-strict", "-2", OUT]);
    media(name, "ffmpeg", &args)
}

fn output_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("packetizer-{name}.mkv"))
}

/// The hash of every decoded picture, or one of all samples.
fn decoded(file: &Path, stream: usize, kind: TrackKind) -> Vec<String> {
    let map = format!("0:{stream}");
    let format = match kind {
        TrackKind::Video => "framemd5",
        _ => "md5",
    };
    let file = file.to_str().unwrap();
    #[rustfmt::skip]
    let output = run("ffmpeg", &[
        "-nostdin", "-v", "error", "-i", file, "-map", &map, "-fps_mode", "passthrough", "-f", format, "-",
    ]);
    output
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.rsplit(',').next().unwrap().trim().to_owned())
        .collect()
}

/// Remuxes the file, compares what ffmpeg decodes and checks that it finds no errors.
fn check_decoding(input: &Path, opts: TrackOptions, codec_ids: &[&str]) -> Vec<ReadTrack> {
    let name = input.file_name().unwrap().to_str().unwrap();
    let output = output_path(name);
    let remuxed = remux(input, &output, opts).unwrap_or_else(|err| panic!("{name}: {err}"));
    assert_eq!(remuxed, [""; 0], "{name}");
    let messages = common::stderr(
        "ffmpeg",
        &[
            "-nostdin",
            "-v",
            "error",
            "-i",
            output.to_str().unwrap(),
            "-f",
            "null",
            "-",
        ],
    );
    assert_eq!(messages, "", "{name}");
    let tracks = read_tracks(&output);
    let found: Vec<_> = tracks
        .iter()
        .map(|track| track::codec_id(&track.entry))
        .collect();
    assert_eq!(found, codec_ids, "{name}");
    for (i, track) in tracks.iter().enumerate() {
        assert!(!track.frames.is_empty(), "{name}");
        let kind = track::kind(&track.entry).unwrap();
        assert_eq!(
            decoded(input, i, kind),
            decoded(&output, i, kind),
            "{name}, stream {i}"
        );
    }
    tracks
}

/// Compares the number of frames, their times and, for audio, the duration of the frames with
/// what mkvmerge writes, too.
fn check(input: &Path, codec_ids: &[&str]) {
    let tracks = check_decoding(input, TrackOptions::default(), codec_ids);
    let name = input.file_name().unwrap().to_str().unwrap();
    let reference = media(
        &format!("{name}.mkvmerge.mkv"),
        "mkvmerge",
        &["-q", "-o", OUT, "--disable-lacing", name],
    );
    let expected = read_tracks(&reference);
    assert_eq!(tracks.len(), expected.len(), "{name}");
    for (track, expected) in tracks.iter().zip(&expected) {
        assert_eq!(track.frames.len(), expected.frames.len(), "{name}");
        for (i, (frame, expected)) in track.frames.iter().zip(&expected.frames).enumerate() {
            let (time, expected) = (frame.0, expected.0);
            assert!(
                (time - expected).abs() <= MS,
                "{name}, frame {i}: {time} and {expected}"
            );
        }
        if track::kind(&track.entry) == Some(TrackKind::Audio) {
            assert_eq!(
                track::default_duration(&track.entry),
                track::default_duration(&expected.entry),
                "{name}"
            );
        }
    }
}

#[test]
fn avc() {
    // Closed groups of pictures, whose counts start again.
    let options = "-c:v libx264 -bf 3 -g 24 -x264-params open-gop=0";
    for name in ["avc.ts", "avc.mp4", "avc.h264"] {
        check(&sample(name, VIDEO, options), &["V_MPEG4/ISO/AVC"]);
    }
    let options = "-c:v libx264 -flags +ildct+ilme -bf 2 -g 24";
    check(&sample("mbaff.h264", VIDEO, options), &["V_MPEG4/ISO/AVC"]);
}

#[test]
fn hevc() {
    let options = "-c:v libx265 -x265-params log-level=none:keyint=24";
    for name in ["hevc.ts", "hevc.mp4", "hevc.hevc"] {
        check(&sample(name, VIDEO, options), &["V_MPEGH/ISO/HEVC"]);
    }
}

#[test]
fn hevc_with_hdr_metadata() {
    let options = "-c:v libx265 -pix_fmt yuv420p10le -x265-params log-level=none:hdr10=1:\
        master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):\
        max-cll=1000,400";
    let input = sample("hdr.ts", VIDEO, options);
    let opts = TrackOptions::default();
    let tracks = check_decoding(&input, opts.clone(), &["V_MPEGH/ISO/HEVC"]);
    let video = tracks[0].entry.find(ids::VIDEO).unwrap();
    let colour = video.find(ids::COLOUR).unwrap();
    assert_eq!(colour.uint_of(ids::MAX_CLL), Some(1000));
    assert_eq!(colour.uint_of(ids::MAX_FALL), Some(400));
    let mastering = colour.find(ids::MASTERING_METADATA).unwrap();
    assert_eq!(mastering.float_of(ids::LUMINANCE_MAX), Some(1000.0));
}

#[test]
fn dolby_vision_in_two_layers() {
    // The layers of a disc have the same types of pictures in the same order.
    let options = "-c:v libx265 -x265-params log-level=none:keyint=24:scenecut=0:b-adapt=0";
    let base = sample("dovi-base.ts", VIDEO, options);
    let source = "testsrc=size=96x64:rate=24000/1001:duration=2";
    let enhancement = sample("dovi-enhancement.ts", source, options);
    let output = output_path("dovi");
    const RPU: [u8; 8] = [0, 0, 0, 1, 0x7C, 1, 0x19, 8];
    let add_metadata = |data: &mut Vec<u8>| data.extend_from_slice(&RPU);
    let plan = TrackPlan::Copy(PacketizerOptions::default());
    let warnings = remux_layers(&base, &enhancement, &output, add_metadata, &plan).unwrap();
    assert_eq!(warnings, [""; 0]);

    // Players without Dolby Vision show the base layer.
    let output_name = output.to_str().unwrap();
    let args = ["-nostdin", "-v", "error", "-i", output_name];
    let messages = common::stderr("ffmpeg", &[&args[..], &["-f", "null", "-"]].concat());
    assert_eq!(messages, "");
    let video = TrackKind::Video;
    assert_eq!(decoded(&output, 0, video), decoded(&base, 0, video));

    // FFmpeg finds the other layer.
    let extracted = output.with_extension("hevc");
    let extracted_name = extracted.to_str().unwrap();
    let filter = ["-map", "0:0", "-c", "copy", "-bsf:v", "dovi_split=mode=el"];
    let to = ["-f", "hevc", "-y", extracted_name];
    run("ffmpeg", &[&args[..], &filter, &to].concat());
    assert_eq!(
        decoded(&extracted, 0, video),
        decoded(&enhancement, 0, video)
    );

    // Without the added units the frames are those of the base layer.
    let plain = output_path("dovi-plain");
    remux(&base, &plain, TrackOptions::default()).unwrap();
    let (plain, tracks) = (read_tracks(&plain), read_tracks(&output));
    let mut frames = tracks[0].frames.clone();
    for (_, data) in &mut frames {
        let mut rest = data.as_slice();
        let mut kept = Vec::new();
        let mut metadata = 0;
        while let Some((len, _)) = rest.split_first_chunk() {
            let (unit, next) = rest.split_at(4 + u32::from_be_bytes(*len) as usize);
            match unit[4] >> 1 {
                62 => metadata += 1,
                63 => {}
                _ => kept.extend_from_slice(unit),
            }
            rest = next;
        }
        assert_eq!(metadata, 1);
        *data = kept;
    }
    let times = |frames: &[(i64, Vec<u8>)]| frames.iter().map(|frame| frame.0).collect::<Vec<_>>();
    assert_eq!(times(&frames), times(&plain[0].frames));
    assert!(frames == plain[0].frames);
    let count = |track: &ReadTrack| track.entry.find_all(ids::BLOCK_ADDITION_MAPPING).count();
    assert_eq!((count(&plain[0]), count(&tracks[0])), (0, 2));
}

#[test]
fn vvc_without_a_container() {
    let options = "-c:v libvvenc -preset faster -period 1";
    let input = sample("vvc.vvc", VIDEO, options);
    let opts = TrackOptions::default();
    let tracks = check_decoding(&input, opts.clone(), &["V_MPEGI/ISO/VVC"]);
    // The MP4 file has the times from the encoder.
    let expected = sample("vvc.mp4", VIDEO, options);
    #[rustfmt::skip]
    let expected = run("ffprobe", &[
        "-v", "error", "-show_entries", "packet=pts_time", "-of", "csv=p=0", expected.to_str().unwrap(),
    ]);
    let expected: Vec<f64> = expected
        .lines()
        .map(|line| line.trim_end_matches(',').parse().unwrap())
        .collect();
    assert_eq!(tracks[0].frames.len(), expected.len());
    for (frame, expected) in tracks[0].frames.iter().zip(expected) {
        assert!((frame.0 as f64 / 1e9 - expected).abs() < 0.001);
    }
}

#[test]
fn mpeg_video() {
    let options = "-c:v mpeg2video -bf 2 -g 12";
    for name in ["mpeg2.ts", "mpeg2.mpg", "mpeg2.m2v"] {
        check(&sample(name, VIDEO, options), &["V_MPEG2"]);
    }
    let options = "-c:v mpeg1video -bf 2 -g 12";
    check(&sample("mpeg1.m1v", VIDEO, options), &["V_MPEG1"]);
    // mkvmerge takes MPEG-4 from AVI for something else. Xvid packs two pictures in one packet.
    for (name, options) in [
        ("mpeg4.avi", "-c:v mpeg4 -bf 2"),
        ("xvid.avi", "-c:v libxvid -bf 2"),
    ] {
        let input = sample(name, VIDEO, options);
        let opts = TrackOptions::default();
        let tracks = check_decoding(&input, opts.clone(), &["V_MPEG4/ISO/ASP"]);
        let mut times: Vec<_> = tracks[0].frames.iter().map(|frame| frame.0).collect();
        times.sort_unstable();
        for (i, time) in times.into_iter().enumerate() {
            let expected = i as i64 * 1_001_000_000 / 24;
            assert!((time - expected).abs() <= MS, "{name}, frame {i}: {time}");
        }
    }
}

#[test]
fn other_video() {
    for (name, options, codec_id) in [
        ("av1.mp4", "-c:v libsvtav1 -preset 12", "V_AV1"),
        ("av1.obu", "-c:v libsvtav1 -preset 12", "V_AV1"),
        ("vp8.ivf", "-c:v libvpx -deadline realtime", "V_VP8"),
        ("vp9.ivf", "-c:v libvpx-vp9 -deadline realtime", "V_VP9"),
        ("theora.ogv", "-c:v libtheora", "V_THEORA"),
        ("prores.mov", "-c:v prores_ks", "V_PRORES"),
        (
            "mjpeg.avi",
            "-c:v mjpeg -pix_fmt yuvj420p",
            "V_MS/VFW/FOURCC",
        ),
        ("wmv2.avi", "-c:v wmv2", "V_MS/VFW/FOURCC"),
    ] {
        check(&sample(name, VIDEO, options), &[codec_id]);
    }
    let input = sample("ffv1.avi", VIDEO, "-c:v ffv1");
    check_decoding(&input, TrackOptions::default(), &["V_FFV1"]);
}

#[test]
fn lossy_audio() {
    for (name, options, codec_id) in [
        ("aac.ts", "-c:a aac", "A_AAC"),
        ("aac.m4a", "-c:a aac", "A_AAC"),
        ("aac.aac", "-c:a aac", "A_AAC"),
        ("ac3.ts", "-c:a ac3", "A_AC3"),
        ("eac3.mp4", "-c:a eac3", "A_EAC3"),
        ("dts.dts", "-c:a dca -ac 2", "A_DTS"),
        ("mp2.mp2", "-c:a mp2", "A_MPEG/L2"),
        ("mp3.ts", "-c:a libmp3lame", "A_MPEG/L3"),
        ("opus.mp4", "-c:a libopus", "A_OPUS"),
        ("opus.opus", "-c:a libopus", "A_OPUS"),
    ] {
        check(&sample(name, AUDIO, options), &[codec_id]);
    }
}

#[test]
fn lossless_audio() {
    for (name, options, codec_id) in [
        ("flac.flac", "-c:a flac", "A_FLAC"),
        ("alac.m4a", "-c:a alac", "A_ALAC"),
        ("wavpack.wv", "-c:a wavpack", "A_WAVPACK4"),
    ] {
        check(&sample(name, AUDIO, options), &[codec_id]);
    }
    // mkvmerge cuts the packets differently, rounds them or does not know them.
    for (name, options, codec_id) in [
        ("truehd.thd", "-c:a truehd -ac 2", "A_TRUEHD"),
        ("mlp.mlp", "-c:a mlp -ac 2", "A_MLP"),
        ("tta.tta", "-c:a tta", "A_TTA1"),
        ("s24.wav", "-c:a pcm_s24le", "A_PCM/INT/LIT"),
        ("f32.wav", "-c:a pcm_f32le", "A_PCM/FLOAT/IEEE"),
        ("s16.aiff", "-c:a pcm_s16be", "A_PCM/INT/BIG"),
        ("adpcm.wav", "-c:a adpcm_ms", "A_MS/ACM"),
        ("vorbis.ogg", "-c:a libvorbis", "A_VORBIS"),
    ] {
        let input = sample(name, AUDIO, options);
        check_decoding(&input, TrackOptions::default(), &[codec_id]);
    }
}

#[test]
fn audio_without_dialogue_normalization_stays_valid() {
    let opts = TrackOptions {
        remove_dialog_normalization_gain: true,
        ..TrackOptions::default()
    };
    for (name, options, codec_id) in [
        ("quiet.ac3", "-c:a ac3 -dialnorm -20", "A_AC3"),
        ("quiet.eac3", "-c:a eac3 -dialnorm -20 -ac 6", "A_EAC3"),
        ("quiet.thd", "-c:a truehd -ac 2", "A_TRUEHD"),
    ] {
        let input = sample(name, AUDIO, options);
        // ffmpeg does not apply the value when it decodes.
        let tracks = check_decoding(&input, opts.clone(), &[codec_id]);
        let output = output_path(name);
        let output = output.to_str().unwrap();
        let strict = ["-v", "error", "-err_detect", "crccheck+explode"];
        run(
            "ffmpeg",
            &[&strict[..], &["-i", output, "-f", "null", "-"]].concat(),
        );
        let original = fs::read(&input).unwrap();
        let changed: Vec<u8> = tracks[0]
            .frames
            .iter()
            .flat_map(|(_, data)| data.iter().copied())
            .collect();
        assert_eq!(original.len(), changed.len(), "{name}");
        assert_ne!(original, changed, "{name}");
    }
}

#[test]
fn a_written_frame_rate_does_not_change_the_pictures() {
    let opts = TrackOptions {
        fix_bitstream_timing_information: Some(true),
        ..TrackOptions::default()
    };
    let input = sample("rate.mp4", VIDEO, "-c:v libx264 -bf 2");
    check_decoding(&input, opts.clone(), &["V_MPEG4/ISO/AVC"]);
    let input = sample("rate.ts", VIDEO, "-c:v libx265 -x265-params log-level=none");
    check_decoding(&input, opts.clone(), &["V_MPEGH/ISO/HEVC"]);
}

/// The time in milliseconds and the text of all frames of the only track.
fn text_frames(input: &Path, codec_id: &str) -> Vec<(i64, String)> {
    let output = output_path(input.file_name().unwrap().to_str().unwrap());
    remux(input, &output, TrackOptions::default()).unwrap();
    let mut tracks = read_tracks(&output);
    assert_eq!(tracks.len(), 1);
    let track = tracks.remove(0);
    assert_eq!(track::codec_id(&track.entry), codec_id);
    track
        .frames
        .into_iter()
        .map(|(time, data)| (time / MS, String::from_utf8(data).unwrap()))
        .collect()
}

#[test]
fn text_subtitles() {
    let expected = [
        (500, "Hello".to_owned()),
        (2000, "<i>Zwei</i>\nZeilen: \u{7A7A}".to_owned()),
    ];
    let srt = common::subs_srt();
    assert_eq!(text_frames(&srt, "S_TEXT/UTF8"), expected);
    let convert = |name: &str, codec| {
        let args = ["-v", "error", "-y", "-i", "subs.srt", "-c:s", codec, OUT];
        media(name, "ffmpeg", &args)
    };
    let mp4 = convert("subs.mp4", "mov_text");
    let frames = text_frames(&mp4, "S_TEXT/UTF8");
    // MP4 stores the style apart from the text and has samples without text for the time between,
    // which are left out.
    assert_eq!(frames[0], expected[0]);
    assert_eq!(frames[1..], [(2000, "Zwei\nZeilen: \u{7A7A}".to_owned())]);
    let vtt = convert("subs.vtt", "webvtt");
    assert_eq!(text_frames(&vtt, "S_TEXT/WEBVTT"), expected);
    let ass = convert("subs.ass", "ass");
    let expected = [
        (500, "0,0,Default,,0,0,0,,Hello".to_owned()),
        (
            2000,
            "1,0,Default,,0,0,0,,{\\i1}Zwei{\\i0}\\NZeilen: \u{7A7A}".to_owned(),
        ),
    ];
    assert_eq!(text_frames(&ass, "S_TEXT/ASS"), expected);
}

/// Two pictures that are shown for a second, as a file with PGS segments.
fn pgs_file() -> Vec<u8> {
    let mut file = Vec::new();
    let mut segment = |ms: u32, kind: u8, data: &[u8]| {
        file.extend_from_slice(b"PG");
        file.extend_from_slice(&(ms * 90).to_be_bytes());
        file.extend_from_slice(&[0; 4]);
        file.push(kind);
        file.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
        file.extend_from_slice(data);
    };
    let window = [1, 0, 0, 100, 0, 200, 0, 8, 0, 2];
    let palette = [0, 0, 1, 235, 128, 128, 255];
    // Two lines of 8 pixels with the colour 1.
    let line = [0, 0x88, 1, 0, 0];
    let object = [&[0, 0, 0, 0xC0, 0, 0, 14, 0, 8, 0, 2][..], &line, &line].concat();
    for (number, start) in [(0, 500), (2, 2000)] {
        let composition = [1, 64, 0, 240, 0x10, 0, number, 0x80, 0, 0, 1];
        let place = [0, 0, 0, 0, 0, 100, 0, 200];
        segment(start, 0x16, &[&composition[..], &place].concat());
        segment(start, 0x17, &window);
        segment(start, 0x14, &palette);
        segment(start, 0x15, &object);
        segment(start, 0x80, &[]);
        let end = start + 1000;
        segment(end, 0x16, &[1, 64, 0, 240, 0x10, 0, number + 1, 0, 0, 0, 0]);
        segment(end, 0x17, &window);
        segment(end, 0x80, &[]);
    }
    file
}

#[test]
fn pgs_frames_are_whole_display_sets() {
    let input = Path::new(env!("CARGO_TARGET_TMPDIR")).join("subs.sup");
    fs::write(&input, pgs_file()).unwrap();
    let output = output_path("subs.sup");
    remux(&input, &output, TrackOptions::default()).unwrap();
    let tracks = read_tracks(&output);
    assert_eq!(track::codec_id(&tracks[0].entry), "S_HDMV/PGS");
    let frames: Vec<_> = tracks[0]
        .frames
        .iter()
        .map(|(time, data)| (time / MS, data[0], &data[data.len() - 3..]))
        .collect();
    let end = &[0x80, 0, 0][..];
    let expected = [500, 1500, 2000, 3000].map(|time| (time, 0x16, end));
    assert_eq!(frames, expected);
}
