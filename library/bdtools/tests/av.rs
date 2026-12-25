//! `bdtools::av` on generated files, checked against what ffprobe says about them.

mod common;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bdtools::av::PacketReader;
use bdtools::av::demux::Demuxer;
use bdtools::av::ffi::{self, Bsf};
use bdtools::av::io::{AvInput, ConcatReader, open};
use bdtools::av::stream_info::AvStreamInfo;
use bdtools::av::ts_repair::{Layout, RepairedStream};
use bdtools::error::Error;
use common::OUT;
use ffmpeg_next::codec::packet::side_data::Type as SideData;
use ffmpeg_next::format::context::Input;
use ffmpeg_next::{Packet, codec, media};
use serde_json::Value;

fn open_path(path: &Path) -> Input {
    bdtools::av::init(0);
    open(AvInput::Path(path.into()), None, &[]).expect("open a path")
}

fn reader(path: &Path) -> AvInput {
    AvInput::Reader {
        reader: Box::new(File::open(path).unwrap()),
        name: path.file_name().unwrap().to_str().unwrap().to_owned(),
    }
}

fn stream_infos(input: &Input) -> Vec<AvStreamInfo> {
    input
        .streams()
        .map(|stream| ffi::stream_info(&stream))
        .collect()
}

fn read_all(input: &mut Input) -> Vec<Packet> {
    let mut packets = Vec::new();
    loop {
        let mut packet = Packet::empty();
        match packet.read(input) {
            Ok(()) => packets.push(packet),
            Err(ffmpeg_next::Error::Eof) => return packets,
            Err(err) => panic!("{err}"),
        }
    }
}

fn of_stream(packets: &[Packet], stream: usize) -> Vec<&Packet> {
    packets
        .iter()
        .filter(|packet| packet.stream() == stream)
        .collect()
}

fn ffprobe(path: &Path, args: &[&str]) -> Value {
    let args = [
        &["-v", "error", "-of", "json"],
        args,
        &[path.to_str().unwrap()],
    ]
    .concat();
    serde_json::from_str(&common::run("ffprobe", &args)).unwrap()
}

/// The sample files, each with the demuxer that reads it.
fn samples() -> [(PathBuf, &'static str); 3] {
    [
        (common::avc_aac_mp4(), "mov,mp4,m4a,3gp,3g2,mj2"),
        (common::hevc_ac3_ts(), "mpegts"),
        (common::ref_mkv(), "matroska,webm"),
    ]
}

/// A Matroska file whose video track has a name, a language, a pixel aspect ratio and HDR values.
fn tagged_mkv() -> PathBuf {
    common::avc_aac_mp4();
    #[rustfmt::skip]
    let args = [
        "-q", "-o", OUT,
        "--track-name", "0:Gr\u{F6}\u{DF}e", "--language", "0:ja", "--forced-display-flag", "0:1",
        "--display-dimensions", "0:640x240",
        "--color-primaries", "0:9", "--color-transfer-characteristics", "0:16",
        "--color-matrix-coefficients", "0:9", "--color-range", "0:1",
        "--max-content-light", "0:1000", "--max-frame-light", "0:400",
        "avc_aac.mp4",
    ];
    common::media("tagged.mkv", "mkvmerge", &args)
}

/// The streams of the MP4 sample as Annex B and ADTS.
fn avc_aac_ts() -> PathBuf {
    common::avc_aac_mp4();
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y", "-i", "avc_aac.mp4", "-c", "copy", "-f", "mpegts", OUT,
    ];
    common::media("avc_aac.ts", "ffmpeg", &args)
}

fn pcm_wav() -> PathBuf {
    #[rustfmt::skip]
    let args = [
        "-nostdin", "-v", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-ac", "2", "-c:a", "pcm_s24le", OUT,
    ];
    common::media("pcm_s24le.wav", "ffmpeg", &args)
}

fn assert_like_ffprobe(info: &AvStreamInfo, expected: &Value, path: &Path) {
    let context = format!("{} stream {}: {expected}", path.display(), info.index);
    let number = |key: &str| expected[key].as_i64().unwrap_or(0);
    let ratio = |key: &str, separator: char| {
        let text = expected[key].as_str().expect(&context);
        let (num, den) = text.split_once(separator).expect(&context);
        (num.parse().unwrap(), den.parse().unwrap())
    };

    assert_eq!(info.index as i64, number("index"), "{context}");
    let medium = match info.medium {
        media::Type::Video => "video",
        media::Type::Audio => "audio",
        other => panic!("{other:?}: {context}"),
    };
    assert_eq!(expected["codec_type"], medium, "{context}");
    assert_eq!(expected["codec_name"], info.codec.name(), "{context}");
    let tag = format!("0x{:04x}", info.codec_tag);
    assert_eq!(expected["codec_tag"], tag, "{context}");
    assert_eq!(info.time_base, ratio("time_base", '/'), "{context}");
    assert_eq!(info.start_time, expected["start_pts"].as_i64(), "{context}");
    assert_eq!(
        info.extradata.len() as i64,
        number("extradata_size"),
        "{context}"
    );
    assert_eq!(
        info.avg_frame_rate,
        ratio("avg_frame_rate", '/'),
        "{context}"
    );
    assert_eq!(info.r_frame_rate, ratio("r_frame_rate", '/'), "{context}");
    if let Some(id) = expected["id"].as_str() {
        assert_eq!(format!("{:#x}", info.id), id, "{context}");
    }
    if let Some(profile) = expected["profile"].as_str() {
        let name = ffi::profile_name(info.codec, info.profile);
        assert_eq!(name.as_deref(), Some(profile), "{context}");
    }
    if let Some(bit_rate) = expected["bit_rate"].as_str() {
        assert_eq!(info.bit_rate.to_string(), bit_rate, "{context}");
    }

    assert_eq!(i64::from(info.width), number("width"), "{context}");
    assert_eq!(i64::from(info.height), number("height"), "{context}");
    if info.medium == media::Type::Video {
        assert_eq!(i64::from(info.level), number("level"), "{context}");
        if expected["sample_aspect_ratio"].is_string() {
            let sar = ratio("sample_aspect_ratio", ':');
            assert_eq!(info.sar, sar, "{context}");
        }
    } else {
        let rate = info.sample_rate.to_string();
        assert_eq!(expected["sample_rate"], rate, "{context}");
        assert_eq!(i64::from(info.channels), number("channels"), "{context}");
        assert_eq!(info.channel_mask.count_ones(), info.channels, "{context}");
    }

    let mut disposition = 0;
    for (bit, name) in [(0, "default"), (6, "forced"), (10, "attached_pic")] {
        disposition |= u32::from(expected["disposition"][name] == 1) << bit;
    }
    assert_eq!(info.disposition, disposition, "{context}");
    let metadata: BTreeMap<&str, &str> = info
        .metadata
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let tags: BTreeMap<&str, &str> = expected["tags"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.as_str(), value.as_str().unwrap()))
        .collect();
    assert_eq!(metadata, tags, "{context}");
}

#[test]
fn stream_info_agrees_with_ffprobe() {
    let mut paths: Vec<PathBuf> = samples().into_iter().map(|(path, _)| path).collect();
    paths.push(tagged_mkv());
    for path in paths {
        let expected = ffprobe(&path, &["-show_streams"]);
        let expected = expected["streams"].as_array().unwrap();
        let infos = stream_infos(&open_path(&path));
        assert_eq!(infos.len(), 2);
        assert_eq!(infos.len(), expected.len());
        for (info, expected) in infos.iter().zip(expected) {
            assert_like_ffprobe(info, expected, &path);
        }
    }
}

#[test]
fn stream_info_has_container_values() {
    let infos = stream_infos(&open_path(&tagged_mkv()));
    let video = &infos[0];
    assert_eq!(video.sar, (2, 1));
    assert_eq!(
        (video.color_primaries, video.color_trc, video.color_space),
        (9, 16, 9)
    );
    assert_eq!(video.color_range, 1);
    let light = video
        .side_data
        .iter()
        .find(|(kind, _)| *kind == SideData::ContentLightLevel)
        .map(|(_, data)| data.as_slice());
    let expected = [1000_u32.to_ne_bytes(), 400_u32.to_ne_bytes()].concat();
    assert_eq!(light, Some(expected.as_slice()));
}

#[test]
fn all_ways_to_open_give_the_same_streams() {
    for (path, format) in samples() {
        let by_path = open_path(&path);
        assert_eq!(by_path.format().name(), format);
        let expected = stream_infos(&by_path);
        let forced = format.split(',').next();
        for (input, format) in [
            (reader(&path), None),
            (reader(&path), forced),
            (AvInput::Path(path.clone()), forced),
        ] {
            let input = open(input, format, &[]).unwrap();
            assert_eq!(stream_infos(&input), expected, "{}", path.display());
        }
    }
}

#[cfg(unix)]
#[test]
fn a_file_name_need_not_be_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(OsStr::from_bytes(b"av-\xFF\xFE.mkv"));
    fs::copy(common::ref_mkv(), &path).unwrap();
    assert!(path.to_str().is_none());
    let expected = stream_infos(&open_path(&common::ref_mkv()));
    for format in [None, Some("matroska")] {
        let input = open(AvInput::Path(path.clone()), format, &[]).unwrap();
        assert_eq!(stream_infos(&input), expected);
    }
    fs::remove_file(path).unwrap();
}

/// A reader that shows, by the count of its token, whether it was dropped.
struct Tracked(Cursor<Vec<u8>>, #[expect(dead_code)] Arc<()>);

impl Read for Tracked {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for Tracked {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn a_reader_is_dropped_with_its_input_or_when_opening_fails() {
    bdtools::av::init(0);
    let token = Arc::new(());
    let open_bytes = |bytes: Vec<u8>, format| {
        let mut cursor = Cursor::new(bytes);
        // Where the reader is when it is handed over must not matter.
        cursor.seek(SeekFrom::End(0)).unwrap();
        let reader = Box::new(Tracked(cursor, Arc::clone(&token)));
        let name = String::new();
        open(AvInput::Reader { reader, name }, format, &[])
    };

    let mkv = fs::read(common::ref_mkv()).unwrap();
    for format in [None, Some("matroska")] {
        let input = open_bytes(mkv.clone(), format).unwrap();
        assert_eq!(Arc::strong_count(&token), 2);
        drop(input);
        assert_eq!(Arc::strong_count(&token), 1);
    }

    let garbage = vec![b'x'; 5000];
    for (format, text) in [
        (None, "Invalid data found when processing input"),
        (Some("matroska"), "Invalid data found when processing input"),
        (Some("nonsense"), "Demuxer not found: nonsense"),
    ] {
        match open_bytes(garbage.clone(), format) {
            Err(Error::Av(message)) => assert_eq!(message, text),
            Err(err) => panic!("{err}"),
            Ok(_) => panic!("garbage was opened"),
        }
        assert_eq!(Arc::strong_count(&token), 1);
    }
}

#[test]
fn a_missing_file_is_an_io_error() {
    let result = open(AvInput::Path("no/such/file.mkv".into()), None, &[]);
    let Err(Error::Io(err)) = result else {
        panic!("not an IO error");
    };
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn only_transport_streams_have_discontinuous_times() {
    let discont = samples().map(|(path, _)| ffi::is_ts_discont(&open_path(&path)));
    assert_eq!(discont, [false, true, false]);
}

#[test]
fn position_and_size_follow_the_file() {
    let path = common::hevc_ac3_ts();
    let size = fs::metadata(&path).unwrap().len();
    for input in [reader(&path), AvInput::Path(path.clone())] {
        let mut input = open(input, None, &[]).unwrap();
        assert_eq!(ffi::io_size(&input), size);
        ffi::seek_stream(&mut input, 0, 0, true).unwrap();
        let start = ffi::io_position(&input);
        assert!(start < size / 2, "{start} of {size}");
        let mut last = start;
        let mut packet = Packet::empty();
        while packet.read(&mut input).is_ok() {
            let position = ffi::io_position(&input);
            assert!((last..=size).contains(&position), "{position} after {last}");
            last = position;
            packet = Packet::empty();
        }
        assert_eq!(last, size);
        assert_eq!(ffi::io_size(&input), size);
    }
}

#[test]
fn packets_and_their_flags_agree_with_ffprobe() {
    for (path, _) in samples() {
        let expected = ffprobe(&path, &["-show_packets"]);
        let expected = expected["packets"].as_array().unwrap();
        let packets = read_all(&mut open_path(&path));
        assert_eq!(packets.len(), expected.len());
        for (packet, expected) in packets.iter().zip(expected) {
            let flags = ffi::packet_flags(packet);
            let text: String = [(flags.key, 'K'), (flags.discard, 'D'), (flags.corrupt, 'C')]
                .map(|(set, letter)| if set { letter } else { '_' })
                .into_iter()
                .collect();
            assert_eq!(expected["flags"], text, "{expected}");
            assert_eq!(expected["stream_index"], packet.stream());
            assert_eq!(expected["size"], packet.size().to_string());
            assert_eq!(expected["pts"].as_i64(), packet.pts());
            assert_eq!(expected["dts"].as_i64(), packet.dts());
        }
        let video = of_stream(&packets, 0);
        let keyframes = video
            .iter()
            .filter(|packet| ffi::packet_flags(packet).key)
            .count();
        assert!((1..video.len()).contains(&keyframes));
    }
}

/// The first packets of a Matroska file have no `dts`.
fn decoding_time(packet: &Packet) -> i64 {
    packet.dts().or(packet.pts()).unwrap()
}

#[test]
fn a_discarded_stream_has_no_packets() {
    for (path, format) in samples() {
        let all = read_all(&mut open_path(&path));
        for (discarded, kept) in [(0, 1), (1, 0)] {
            let expected = of_stream(&all, kept);
            let start = decoding_time(expected[0]);
            let mut input = open_path(&path);
            ffi::set_discard(&mut input, discarded, true);
            // Without a seek the packets that were read for probing come first.
            ffi::seek_stream(&mut input, kept, start, true).unwrap();
            let packets = read_all(&mut input);
            assert_eq!(of_stream(&packets, discarded).len(), 0, "{format}");
            assert_eq!(packets.len(), expected.len(), "{format}");

            ffi::set_discard(&mut input, discarded, false);
            ffi::seek_stream(&mut input, kept, start, true).unwrap();
            let packets = read_all(&mut input);
            assert_ne!(of_stream(&packets, discarded).len(), 0, "{format}");
        }
    }
}

#[test]
#[should_panic(expected = "no stream 2")]
fn discarding_a_missing_stream_panics() {
    ffi::set_discard(&mut open_path(&common::ref_mkv()), 2, true);
}

#[test]
fn a_seek_goes_to_the_right_side_of_the_target() {
    for (path, format) in samples() {
        let mut input = open_path(&path);
        let info = stream_infos(&input).swap_remove(0);
        let second = i64::from(info.time_base.1) / i64::from(info.time_base.0);
        let target = info.start_time.unwrap() + second * 5 / 2;
        let mut first_after = |backward| {
            ffi::seek_stream(&mut input, 0, target, backward).unwrap();
            let packets = read_all(&mut input);
            let packet = of_stream(&packets, 0)[0];
            (decoding_time(packet), ffi::packet_flags(packet).key)
        };
        // Keyframes are 24 frames apart, so there is one in the second before the target.
        let (dts, key) = first_after(true);
        let before = target - second * 11 / 10..=target;
        assert!(before.contains(&dts), "{format}: {dts} for {target}");
        assert!(key || format == "mpegts", "{format}");
        let (later, _) = first_after(false);
        assert!(later > dts, "{format}: {later} after {dts}");
    }
}

#[test]
fn seeking_in_a_missing_stream_fails() {
    let mut input = open_path(&common::ref_mkv());
    for index in [2, usize::MAX] {
        let result = ffi::seek_stream(&mut input, index, 0, true);
        assert!(matches!(result, Err(Error::Invalid(_))), "{index}");
    }
}

/// Everything the filter makes of the packets.
fn filter(bsf: &mut Bsf, packets: &[&Packet]) -> Vec<Packet> {
    let mut filtered = Vec::new();
    for packet in packets.iter().copied().map(Some).chain([None]) {
        bsf.send(packet).unwrap();
        while let Some(packet) = bsf.receive().unwrap() {
            filtered.push(packet);
        }
    }
    filtered
}

/// A filter for a stream of the input, and the packets of that stream. The input is closed: both
/// must live without it.
fn filter_for(path: &Path, stream: usize, name: &str, args: Option<&str>) -> (Bsf, Vec<Packet>) {
    let mut input = open_path(path);
    let parameters = input.stream(stream).unwrap().parameters();
    let time_base = stream_infos(&input)[stream].time_base;
    let mut packets = read_all(&mut input);
    packets.retain(|packet| packet.stream() == stream);
    drop(input);
    (
        Bsf::new(name, args, &parameters, time_base).unwrap(),
        packets,
    )
}

#[test]
fn adts_headers_become_extradata() {
    let (mut bsf, packets) = filter_for(&avc_aac_ts(), 1, "aac_adtstoasc", None);
    assert!(bsf.out_extradata().is_empty());
    let packets: Vec<&Packet> = packets.iter().collect();
    let filtered = filter(&mut bsf, &packets);
    assert_eq!(filtered.len(), packets.len());

    // The result is what the MP4 file has. Its config also says that there is no SBR.
    let mut mp4 = open_path(&common::avc_aac_mp4());
    let config = &stream_infos(&mp4)[1].extradata;
    assert_eq!(bsf.out_extradata(), config[..2]);
    let expected = read_all(&mut mp4);
    let expected = of_stream(&expected, 1);
    assert_eq!(filtered.len(), expected.len());
    for ((filtered, original), expected) in filtered.iter().zip(packets).zip(expected) {
        assert_eq!(filtered.data(), expected.data());
        assert_eq!(filtered.pts(), original.pts());
        assert_eq!(&original.data().unwrap()[..2], [0xFF, 0xF1]);
    }
}

#[test]
fn length_prefixes_become_start_codes() {
    let mp4 = common::avc_aac_mp4();
    let (mut bsf, packets) = filter_for(&mp4, 0, "h264_mp4toannexb", None);
    let packets: Vec<&Packet> = packets.iter().collect();
    let filtered = filter(&mut bsf, &packets);
    assert_eq!(filtered.len(), packets.len());
    for (filtered, original) in filtered.iter().zip(packets) {
        assert!(filtered.data().unwrap().starts_with(&[0, 0, 0, 1]));
        // The sent packet is not changed.
        let data = original.data().unwrap();
        let first = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        assert!((2..=data.len() - 4).contains(&first));
    }
    assert!(bsf.out_extradata().starts_with(&[0, 0, 0, 1, 0x67]));
}

#[test]
fn a_filter_takes_options() {
    let mp4 = common::avc_aac_mp4();
    let (bsf, _) = filter_for(
        &mp4,
        0,
        "h264_metadata",
        Some("level=5.1:colour_primaries=9"),
    );
    // This filter always writes start codes, also when the input has an avcC record.
    let extradata = bsf.out_extradata();
    assert!(extradata.starts_with(&[0, 0, 0, 1, 0x67]));
    assert_eq!(extradata[7], 51);
}

#[test]
fn a_filter_reports_wrong_use() {
    let input = open_path(&common::avc_aac_mp4());
    let parameters = input.stream(0).unwrap().parameters();
    let message = |name, args| match Bsf::new(name, args, &parameters, (1, 1000)) {
        Err(Error::Av(message)) => message,
        Err(err) => panic!("{err}"),
        Ok(_) => panic!("{name} was made"),
    };
    // An error of a filter is also logged.
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Quiet);
    assert_eq!(
        message("nonsense", None),
        "Bitstream filter not found: nonsense"
    );
    assert_eq!(
        message("h264_metadata", Some("level=4:nonsense=1")),
        "Option not found: nonsense"
    );
    assert_eq!(message("h264_metadata", Some("level")), "Invalid argument");
    assert_eq!(message("aac_adtstoasc", None), "Invalid argument");

    let mut bsf = Bsf::new("null", None, &parameters, (1, 1000)).unwrap();
    let packet = Packet::copy(b"data");
    bsf.send(Some(&packet)).unwrap();
    assert!(bsf.send(Some(&packet)).is_err());
    assert_eq!(bsf.receive().unwrap().unwrap().data(), packet.data());
    assert!(bsf.receive().unwrap().is_none());
    // An empty packet is not the end of the stream.
    bsf.send(Some(&Packet::empty())).unwrap();
    assert!(bsf.receive().unwrap().is_some());
    bsf.send(None).unwrap();
    assert!(bsf.receive().unwrap().is_none());
    assert!(bsf.send(Some(&packet)).is_err());
}

#[test]
fn pcm_parameters_describe_the_stream() {
    let mut input = open_path(&pcm_wav());
    let info = stream_infos(&input).swap_remove(0);
    assert_eq!(info.codec, codec::Id::PCM_S24LE);
    let decoder = |info: &AvStreamInfo| {
        let parameters = ffi::pcm_parameters(info);
        assert_eq!(parameters.medium(), media::Type::Audio);
        assert_eq!(parameters.bit_rate(), 48000 * 2 * 24);
        let context = codec::Context::from_parameters(parameters).unwrap();
        context.decoder().audio().unwrap()
    };

    // What the source of the decoded audio had there does not matter.
    let synthesized = AvStreamInfo {
        bit_rate: 1,
        block_align: 1,
        bits_per_coded_sample: 1,
        extradata: vec![1],
        ..info.clone()
    };
    let mut audio = decoder(&synthesized);
    assert_eq!((audio.rate(), audio.channels()), (48000, 2));
    assert_eq!(audio.channel_layout().bits(), info.channel_mask);
    let mut samples = 0;
    let mut frame = ffmpeg_next::frame::Audio::empty();
    for packet in read_all(&mut input) {
        audio.send_packet(&packet).unwrap();
        while audio.receive_frame(&mut frame).is_ok() {
            samples += frame.samples();
        }
    }
    assert_eq!(samples, 48000);

    // Without a layout only the number of channels is known.
    let unknown = AvStreamInfo {
        channel_mask: 0,
        ..info
    };
    assert_eq!(decoder(&unknown).channels(), 2);
}

#[test]
fn the_library_version_is_the_one_of_the_tools() {
    let text = common::run("ffmpeg", &["-version"]);
    let line = text
        .lines()
        .find(|line| line.starts_with("libavformat"))
        .unwrap();
    let (_, loaded) = line.split_once('/').unwrap();
    let numbers: Vec<u32> = loaded
        .split('.')
        .map(|number| number.trim().parse().unwrap())
        .collect();
    let (major, minor, micro) = ffi::libavformat_version();
    assert_eq!(numbers, [major, minor, micro]);
}

#[test]
fn a_split_transport_stream_is_read_as_one() {
    let whole = common::hevc_ac3_ts();
    let data = fs::read(&whole).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    // The cut is inside a transport packet.
    let (first, second) = data.split_at(data.len() / 2 / 188 * 188 + 100);
    let paths = [("av-part1.ts", first), ("av-part2.ts", second)].map(|(name, part)| {
        let path = dir.join(name);
        fs::write(&path, part).unwrap();
        path
    });

    let mut expected = open_path(&whole);
    let input = AvInput::Reader {
        reader: Box::new(ConcatReader::open(&paths).unwrap()),
        name: "av-part1.ts".into(),
    };
    let mut joined = open(input, Some("mpegts"), &[]).unwrap();
    assert_eq!(stream_infos(&joined), stream_infos(&expected));
    assert_eq!(ffi::io_size(&joined), data.len() as u64);
    let joined = read_all(&mut joined);
    let expected = read_all(&mut expected);
    assert_eq!(joined.len(), expected.len());
    for (joined, expected) in joined.iter().zip(&expected) {
        assert_eq!(joined.data(), expected.data());
        assert_eq!(joined.pts(), expected.pts());
    }
    for path in paths {
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_demuxer_reads_on_from_another_place() {
    let input = AvInput::Path(common::hevc_ac3_ts());
    let mut demuxer = Demuxer::open(input, None, &[], true).unwrap();
    let time_base = demuxer.streams()[0].time_base;
    assert_eq!(time_base, (1, 90_000));
    let starts: Vec<_> = demuxer
        .streams()
        .iter()
        .map(|info| info.start_time)
        .collect();
    // The audio begins a little earlier than the video.
    assert!(starts[0] > Some(0) && starts[1] == Some(0), "{starts:?}");

    let first_video = |demuxer: &mut Demuxer| loop {
        let (stream, packet) = demuxer.next().unwrap().unwrap();
        if stream == 0 {
            return packet.dts().unwrap();
        }
    };
    while demuxer.next().unwrap().is_some() {}
    assert_eq!(demuxer.position().0, demuxer.position().1);
    demuxer.seek(0, 2 * 90_000, true).unwrap();
    let time = first_video(&mut demuxer);
    assert!((90_000..=2 * 90_000).contains(&time), "{time}");
    demuxer.seek(0, 0, true).unwrap();
    assert!(first_video(&mut demuxer) <= 0);
}

#[test]
fn a_correct_transport_stream_is_not_repaired() {
    let path = common::hevc_ac3_ts();
    let mut file = File::open(&path).unwrap();
    assert_eq!(Layout::of(&mut file).unwrap(), Some(Layout::Plain));
    let mut data = Vec::new();
    RepairedStream::new(Box::new(file), Layout::Plain)
        .read_to_end(&mut data)
        .unwrap();
    assert!(data == fs::read(&path).unwrap());

    for path in [common::avc_aac_mp4(), common::ref_mkv(), common::subs_srt()] {
        let mut file = File::open(&path).unwrap();
        assert_eq!(Layout::of(&mut file).unwrap(), None, "{}", path.display());
    }
}
