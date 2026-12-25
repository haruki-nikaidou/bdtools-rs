//! Encodes tracks again and compares the results with the sources, judged by FFmpeg.

mod common;
mod remux;

use std::path::{Path, PathBuf};

use bdtools::av::encode::find_encoder;
use bdtools::av::ffi;
use bdtools::av::io::{AvInput, open};
use bdtools::error::Error;
use bdtools::matroska::schema::ids;
use bdtools::matroska::track;
use bdtools::mux::options::{
    CodecChoice, EncodeOptions, EncodeSpec, InputSpec, MergeJob, TrackOptions, TrackSel,
};
use bdtools::source::av::TrackPlan;
use bdtools::source::transcode::Transcoder;
use common::OUT;
use ffmpeg_next::media;
use serde_json::Value;

fn spec(encoder: &str, options: &[(&str, &str)]) -> EncodeSpec {
    let options = options.iter();
    EncodeSpec {
        encoder: encoder.to_owned(),
        options: options
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        ..EncodeSpec::default()
    }
}

/// Muxes a file with the specs for the tracks with these IDs and returns the warnings.
fn transcode(input: &Path, output: &Path, specs: &[(u64, EncodeSpec)]) -> Vec<String> {
    let options = |spec: &EncodeSpec| {
        let choice = Some(CodecChoice::Encoder(spec.encoder.clone()));
        let base = EncodeOptions {
            options: spec.options.clone(),
            bit_rate: spec.bit_rate,
            pix_fmt: spec.pix_fmt.clone(),
            ..EncodeOptions::default()
        };
        let encode = match find_encoder(&spec.encoder, media::Type::Video) {
            Ok(_) => EncodeOptions {
                video_codec: choice,
                video_filter: spec.filter.clone(),
                ..base
            },
            Err(_) => EncodeOptions {
                audio_codec: choice,
                audio_filter: spec.filter.clone(),
                ..base
            },
        };
        TrackOptions {
            encode,
            ..TrackOptions::default()
        }
    };
    let specs = specs.iter();
    let job = MergeJob {
        output: output.to_owned(),
        inputs: vec![InputSpec {
            paths: vec![input.to_owned()],
            tracks: specs
                .map(|(tid, spec)| (TrackSel::Id(*tid), options(spec)))
                .collect(),
            ..InputSpec::default()
        }],
        ..MergeJob::default()
    };
    remux::remux_job(&job).unwrap()
}

/// An encoded file that is removed at the end of the test.
struct Encoded(PathBuf);

impl Encoded {
    fn new(input: &Path, name: &str, specs: &[(u64, EncodeSpec)]) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("transcode-{name}.mkv"));
        assert_eq!(transcode(input, &path, specs), Vec::<String>::new());
        let errors = common::stderr(
            "ffmpeg",
            &[
                "-nostdin",
                "-v",
                "error",
                "-i",
                text(&path),
                "-f",
                "null",
                "-",
            ],
        );
        assert_eq!(errors, "", "{name}");
        Self(path)
    }
}

impl Drop for Encoded {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// What ffprobe says about a stream, with the number of its decoded frames.
fn probe(path: &Path, stream: &str) -> Value {
    let args = [
        "-v",
        "error",
        "-count_frames",
        "-select_streams",
        stream,
        "-show_streams",
        "-show_format",
        "-of",
        "json",
        text(path),
    ];
    let mut json: Value = serde_json::from_str(&common::run("ffprobe", &args)).unwrap();
    let mut stream = json["streams"][0].take();
    stream["file_duration"] = json["format"]["duration"].take();
    stream
}

fn number(value: &Value) -> f64 {
    value.as_str().unwrap().parse().unwrap()
}

/// The presentation times of the decoded frames in seconds.
fn frame_times(path: &Path, stream: &str) -> Vec<f64> {
    let args = [
        "-v",
        "error",
        "-select_streams",
        stream,
        "-show_entries",
        "frame=pts_time",
        "-of",
        "json",
        text(path),
    ];
    let json: Value = serde_json::from_str(&common::run("ffprobe", &args)).unwrap();
    let frames = json["frames"].as_array().unwrap().iter();
    frames.map(|frame| number(&frame["pts_time"])).collect()
}

/// The checksum of the decoded samples in the given PCM format.
fn audio_md5(path: &Path, stream: &str, codec: &str) -> String {
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-i",
        text(path),
        "-map",
        stream,
        "-c:a",
        codec,
        "-f",
        "md5",
        "-",
    ];
    common::run("ffmpeg", &args)
}

/// All pictures are there at the times they had.
fn assert_same_pictures(source: &Path, encoded: &Encoded) {
    let expected = frame_times(source, "v:0");
    let times = frame_times(&encoded.0, "v:0");
    assert_eq!(times.len(), expected.len());
    // Matroska has milliseconds, and the smallest time of the source need not be 0.
    let shift = times[0] - expected[0];
    for (time, expected) in times.iter().zip(&expected) {
        assert!(
            (time - expected - shift).abs() < 0.0021,
            "{time} {expected}"
        );
    }
    assert!(times.is_sorted_by(|a, b| a < b));
}

#[test]
fn h264_and_flac_keep_every_frame_and_sample() {
    let source = common::ref_mkv();
    let specs = [
        (0, spec("libx264", &[("crf", "30")])),
        (1, spec("flac", &[])),
    ];
    let encoded = Encoded::new(&source, "x264-flac", &specs);
    let video = probe(&encoded.0, "v:0");
    assert_eq!(video["codec_name"], "h264");
    let audio = probe(&encoded.0, "a:0");
    assert_eq!(audio["codec_name"], "flac");
    let duration = |path: &Path| number(&probe(path, "v:0")["file_duration"]);
    let difference = duration(&encoded.0) - duration(&source);
    assert!(difference.abs() <= 0.042, "{difference}");
    // The source has B-frames, and so has the output.
    assert_ne!(video["has_b_frames"], 0);
    assert_same_pictures(&source, &encoded);
    let md5 = |path| audio_md5(path, "0:a:0", "pcm_s16le");
    assert_eq!(md5(&encoded.0), md5(&source));

    // The options are used: more compression makes less data.
    let better = Encoded::new(
        &source,
        "x264-better",
        &[(0, spec("libx264", &[("crf", "18")]))],
    );
    let size = |file: &Encoded| -> usize {
        remux::read_tracks(&file.0)[0]
            .frames
            .iter()
            .map(|(_, data)| data.len())
            .sum()
    };
    assert!(size(&encoded) < size(&better));
}

/// One second of noise as 24-bit PCM.
fn pcm_24() -> PathBuf {
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "anoisesrc=color=pink:sample_rate=48000:seed=5:duration=1",
        "-ac",
        "2",
        "-c:a",
        "pcm_s24le",
        OUT,
    ];
    common::media("noise24.wav", "ffmpeg", &args)
}

#[test]
fn flac_keeps_24_bits() {
    let source = pcm_24();
    let encoded = Encoded::new(&source, "flac24", &[(0, spec("flac", &[]))]);
    let md5 = |path| audio_md5(path, "0:a:0", "pcm_s24le");
    assert_eq!(md5(&encoded.0), md5(&source));
    // The noise does use the lower 8 bits.
    let md5_16 = audio_md5(&source, "0:a:0", "pcm_s16le");
    assert_ne!(md5(&source), md5_16);
    let tracks = remux::read_tracks(&encoded.0);
    assert_eq!(track::bit_depth(&tracks[0].entry), Some(24));
    assert_eq!(probe(&encoded.0, "a:0")["bits_per_raw_sample"], "24");
}

#[test]
fn other_audio_encoders_work() {
    let source = common::ref_mkv();
    let source_duration = number(&probe(&source, "a:0")["file_duration"]);
    for (encoder, codec, bit_rate) in [
        ("libopus", "opus", Some(96_000)),
        ("aac", "aac", Some(128_000)),
        ("ac3", "ac3", Some(192_000)),
        ("eac3", "eac3", None),
        ("pcm_s24le", "pcm_s24le", None),
    ] {
        let spec = EncodeSpec {
            bit_rate,
            ..spec(encoder, &[])
        };
        let encoded = Encoded::new(&source, encoder, &[(1, spec)]);
        let audio = probe(&encoded.0, "a:0");
        assert_eq!(audio["codec_name"], codec);
        assert_eq!(audio["sample_rate"], "48000", "{encoder}");
        assert_eq!(audio["channels"], 1, "{encoder}");
        let times = frame_times(&encoded.0, "a:0");
        assert!(times.is_sorted_by(|a, b| a < b), "{encoder}");
        let duration = number(&audio["file_duration"]);
        // The last frame of an encoder with fixed frames is filled up.
        assert!(
            (duration - source_duration).abs() < 0.06,
            "{encoder}: {duration}"
        );
        if let ("ac3", Some(rate)) = (encoder, bit_rate) {
            assert_eq!(audio["bit_rate"], rate.to_string());
        }
    }
    let lossless = Encoded::new(&source, "pcm", &[(1, spec("pcm_s16le", &[]))]);
    let md5 = |path| audio_md5(path, "0:a:0", "pcm_s16le");
    assert_eq!(md5(&lossless.0), md5(&source));
}

#[test]
fn other_video_encoders_work() {
    let source = common::ref_mkv();
    let x265 = [
        ("preset", "ultrafast"),
        (
            "x265-params",
            "log-level=error:keyint=12:min-keyint=12:scenecut=0",
        ),
    ];
    for (encoder, codec, options) in [
        ("libx265", "hevc", &x265[..]),
        ("ffv1", "ffv1", &[]),
        ("libsvtav1", "av1", &[("preset", "12"), ("crf", "50")]),
        ("mpeg2video", "mpeg2video", &[]),
    ] {
        let encoded = Encoded::new(&source, encoder, &[(0, spec(encoder, options))]);
        assert_eq!(probe(&encoded.0, "v:0")["codec_name"], codec);
        assert_same_pictures(&source, &encoded);
        if encoder == "ffv1" {
            let md5 = |path: &Path| {
                let args = [
                    "-nostdin",
                    "-v",
                    "error",
                    "-i",
                    text(path),
                    "-map",
                    "0:v:0",
                    "-f",
                    "md5",
                    "-",
                ];
                common::run("ffmpeg", &args)
            };
            assert_eq!(md5(&encoded.0), md5(&source));
        }
    }
}

#[test]
fn filters_and_formats_of_the_user_are_used() {
    let source = common::ref_mkv();
    let video = EncodeSpec {
        filter: Some("scale=160:120,setsar=3/2".into()),
        pix_fmt: Some("yuv420p10le".into()),
        bit_rate: Some(100_000),
        ..spec("libx264", &[("preset", "veryfast")])
    };
    let audio = EncodeSpec {
        filter: Some("aresample=44100,pan=stereo|c0=c0|c1=c0".into()),
        ..spec("flac", &[])
    };
    let encoded = Encoded::new(&source, "filters", &[(0, video), (1, audio)]);
    let stream = probe(&encoded.0, "v:0");
    assert_eq!(
        (&stream["width"], &stream["height"]),
        (&160.into(), &120.into())
    );
    assert_eq!(stream["pix_fmt"], "yuv420p10le");
    assert_eq!(stream["sample_aspect_ratio"], "3:2");
    assert_same_pictures(&source, &encoded);
    let tracks = remux::read_tracks(&encoded.0);
    let bytes: usize = tracks[0].frames.iter().map(|(_, data)| data.len()).sum();
    let rate = bytes as f64 * 8.0 / 4.0;
    assert!((60_000.0..150_000.0).contains(&rate), "{rate} bit/s");
    let stream = probe(&encoded.0, "a:0");
    assert_eq!(stream["sample_rate"], "44100");
    assert_eq!(stream["channels"], 2);

    // A filter may change the frame rate and with it the time base.
    let fps = EncodeSpec {
        filter: Some("fps=50".into()),
        ..spec("libx264", &[("preset", "ultrafast")])
    };
    let encoded = Encoded::new(&source, "fps", &[(0, fps)]);
    let times = frame_times(&encoded.0, "v:0");
    assert!((199..=202).contains(&times.len()), "{}", times.len());
    let duration = track::default_duration(&remux::read_tracks(&encoded.0)[0].entry);
    assert_eq!(duration, Some(20_000_000));
}

#[test]
fn a_transport_stream_can_be_encoded() {
    let source = common::hevc_ac3_ts();
    let video = spec("libx264", &[("preset", "ultrafast")]);
    let specs = [(0, video), (1, spec("flac", &[]))];
    let encoded = Encoded::new(&source, "ts", &specs);
    assert_same_pictures(&source, &encoded);
    let md5 = |path| audio_md5(path, "0:a:0", "pcm_s16le");
    assert_eq!(md5(&encoded.0), md5(&source));
}

#[test]
fn adts_audio_can_be_encoded() {
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100:duration=2",
        "-c:a",
        "aac",
        OUT,
    ];
    let source = common::media("plain.aac", "ffmpeg", &args);
    let encoded = Encoded::new(&source, "adts", &[(0, spec("flac", &[]))]);
    let md5 = |path| audio_md5(path, "0:a:0", "pcm_s16le");
    assert_eq!(md5(&encoded.0), md5(&source));
}

/// One second of HDR10 video.
fn hdr10(name: &str) -> PathBuf {
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=24:duration=1",
        "-pix_fmt",
        "yuv420p10le",
        "-c:v",
        "libx265",
        "-color_primaries",
        "bt2020",
        "-color_trc",
        "smpte2084",
        "-colorspace",
        "bt2020nc",
        "-color_range",
        "tv",
        "-x265-params",
        "log-level=error:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:range=limited:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)\
         L(10000000,1):max-cll=1000,400",
        OUT,
    ];
    common::media(name, "ffmpeg", &args)
}

#[test]
fn hdr10_metadata_survives() {
    // Matroska has the metadata in its header; a transport stream has it only in the pictures.
    for name in ["hdr10.mkv", "hdr10.ts"] {
        let x265 = spec(
            "libx265",
            &[("preset", "ultrafast"), ("x265-params", "log-level=error")],
        );
        let encoded = Encoded::new(&hdr10(name), name, &[(0, x265)]);
        let tracks = remux::read_tracks(&encoded.0);
        let video = tracks[0].entry.find(ids::VIDEO).unwrap();
        let colour = video.find(ids::COLOUR).unwrap();
        for (id, value) in [
            (ids::PRIMARIES, 9),
            (ids::TRANSFER_CHARACTERISTICS, 16),
            (ids::MATRIX_COEFFICIENTS, 9),
            (ids::RANGE, 1),
            (ids::MAX_CLL, 1000),
            (ids::MAX_FALL, 400),
        ] {
            assert_eq!(colour.uint_of(id), Some(value), "{name} {id}");
        }
        let mastering = colour.find(ids::MASTERING_METADATA).unwrap();
        assert_eq!(mastering.float_of(ids::LUMINANCE_MAX), Some(1000.0));
        assert_eq!(
            mastering.float_of(ids::PRIMARY_R_CHROMATICITY_X),
            Some(0.68)
        );
        let stream = probe(&encoded.0, "v:0");
        assert_eq!(stream["color_transfer"], "smpte2084");
        assert_eq!(stream["pix_fmt"], "yuv420p10le");
    }
}

#[test]
fn a_change_of_the_format_is_converted() {
    // Two sizes and channel layouts one after the other in the same streams.
    let part = |name: &str, start: &str, size: &str, layout: &str| {
        let video = format!("testsrc2=size={size}:rate=25:duration=1");
        let audio =
            format!("anoisesrc=sample_rate=48000:duration=1,aformat=channel_layouts={layout}");
        #[rustfmt::skip]
        let args = [
            "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio,
            "-c:v", "mpeg2video", "-c:a", "ac3", "-output_ts_offset", start, "-f", "mpegts", OUT,
        ];
        std::fs::read(common::media(name, "ffmpeg", &args)).unwrap()
    };
    let parts = [
        part("change-1.ts", "0", "320x240", "stereo"),
        part("change-2.ts", "1", "160x120", "5.1(side)"),
    ];
    let source = Path::new(env!("CARGO_TARGET_TMPDIR")).join("transcode-change.ts");
    std::fs::write(&source, parts.concat()).unwrap();
    let video = spec("libx264", &[("preset", "ultrafast")]);
    // A fixed frame size, which must also hold at the change.
    let specs = [(0, video), (1, spec("aac", &[]))];
    let path = source.with_extension("mkv");
    let warnings = transcode(&source, &path, &specs);
    // One format all over: the one that probing finds.
    let (before, after) = (probe(&source, "v:0"), probe(&path, "v:0"));
    assert_eq!(after["width"], before["width"]);
    assert_eq!(after["height"], before["height"]);
    // The packet where the parts meet is damaged, and the audio of the parts overlaps.
    let missing = number(&before["nb_read_frames"]) - number(&after["nb_read_frames"]);
    assert!((0.0..=1.0).contains(&missing), "{missing}");
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("1 corrupt packet"), "{warnings:?}");
    assert!(warnings[1].contains("track 1: "), "{warnings:?}");
    let channels = &probe(&source, "a:0")["channels"];
    assert_eq!(&probe(&path, "a:0")["channels"], channels);
    let args = [
        "-nostdin",
        "-v",
        "error",
        "-i",
        text(&path),
        "-f",
        "null",
        "-",
    ];
    assert_eq!(common::stderr("ffmpeg", &args), "");
    // No frame in the middle is short.
    let times = frame_times(&path, "a:0");
    for pair in times.windows(2) {
        let step = pair[1] - pair[0];
        assert!((step - 1024.0 / 48_000.0).abs() < 0.0021, "{pair:?}");
    }
    std::fs::remove_file(source).unwrap();
    std::fs::remove_file(path).unwrap();
}

/// The error of setting up a transcoder for a stream of `ref.mkv`.
fn setup_error(stream: usize, spec: &EncodeSpec) -> String {
    bdtools::av::init(0);
    let input = open(AvInput::Path(common::ref_mkv()), None, &[]).unwrap();
    let stream = input.stream(stream).unwrap();
    let (parameters, info) = (stream.parameters().clone(), ffi::stream_info(&stream));
    match Transcoder::new(parameters, &info, spec) {
        Err(Error::Invalid(message)) => message,
        Err(other) => panic!("{spec:?}: {other:?}"),
        Ok(_) => panic!("{spec:?} was accepted"),
    }
}

#[test]
fn mistakes_are_found_before_anything_is_encoded() {
    let filter = |encoder, filter: &str| EncodeSpec {
        filter: Some(filter.to_owned()),
        ..spec(encoder, &[])
    };
    let pix_fmt = |encoder, name: &str| EncodeSpec {
        pix_fmt: Some(name.to_owned()),
        ..spec(encoder, &[])
    };
    for (stream, spec, expected) in [
        (0, spec("nonsense", &[]), "unknown encoder 'nonsense'"),
        (0, spec("flac", &[]), "'flac' does not encode video"),
        (1, spec("libx264", &[]), "'libx264' does not encode audio"),
        // A decoder is not an encoder.
        (0, spec("vc1", &[]), "unknown encoder 'vc1'"),
        (
            0,
            spec("libx264", &[("nonsense", "1")]),
            "no option 'nonsense'",
        ),
        (
            0,
            spec("libx264", &[("preset", "nonsense")]),
            "cannot open the encoder 'libx264'",
        ),
        (
            0,
            spec("libx264", &[("crf", "x")]),
            "cannot open the encoder 'libx264'",
        ),
        (
            0,
            filter("libx264", "nonsense=1"),
            "filter graph 'nonsense=1'",
        ),
        (0, filter("libx264", "volume=2"), "filter graph 'volume=2'"),
        (1, filter("flac", "scale=2:2"), "filter graph 'scale=2:2'"),
        (0, pix_fmt("libx264", "nonsense"), "pixel format 'nonsense'"),
        (
            0,
            pix_fmt("libsvtav1", "yuv444p"),
            "does not take the pixel format yuv444p",
        ),
    ] {
        let message = setup_error(stream, &spec);
        assert!(message.contains(expected), "{message}");
    }
}

#[test]
fn an_encoded_base_layer_has_no_enhancement() {
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=24:duration=1",
        "-c:v", "libx265", "-x265-params", "log-level=error", OUT,
    ];
    let source = common::media("layer.ts", "ffmpeg", &args);
    let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("transcode-layers.mkv");
    let x264 = spec("libx264", &[("preset", "ultrafast")]);
    let plan = TrackPlan::Encode(x264);
    let warnings = remux::remux_layers(&source, &source, &output, |_| {}, &plan).unwrap();
    let [warning] = &warnings[..] else {
        panic!("{warnings:?}");
    };
    assert!(
        warning.contains("enhancement layer is left out"),
        "{warning}"
    );
    let tracks = remux::read_tracks(&output);
    assert_eq!(tracks.len(), 1);
    assert_eq!(track::codec_id(&tracks[0].entry), "V_MPEG4/ISO/AVC");
    assert_eq!(tracks[0].frames.len(), frame_times(&source, "v:0").len());
    std::fs::remove_file(output).unwrap();
}
