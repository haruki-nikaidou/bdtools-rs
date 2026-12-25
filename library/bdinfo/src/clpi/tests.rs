use super::clips::{build_clpi, entry_bytes, program_header, wrap_clip_data};
use super::*;
use crate::stream::{
    TsAspectRatio, TsChannelLayout, TsFrameRate, TsStream, TsStreamType, TsVideoFormat,
    coded_stream,
};

const EOF: &str = "unexpected end of input";

fn built(stream: &ClipStream) -> Option<TsStream> {
    coded_stream(
        stream.pid,
        stream.coding_type,
        stream.format,
        stream.rate,
        Some(stream.aspect),
        stream.language.as_deref(),
    )
}

fn pids(info: &ClipInfo) -> Vec<u16> {
    info.streams.iter().map(|stream| stream.pid).collect()
}

fn entry(
    pid: u16,
    coding_type: u8,
    format: u8,
    rate: u8,
    aspect: u8,
    language: Option<&str>,
) -> ClipStream {
    ClipStream {
        pid,
        coding_type,
        format,
        rate,
        aspect,
        language: language.map(str::to_owned),
    }
}

#[test]
fn parses_every_stream_kind() {
    let file = build_clpi(
        *b"HDMV0300",
        &[
            (0x1011, 0x1B, [0x62, 0x30, 0x00, 0x00]), // AVC, 1080p, 24 fps, 16:9
            (0x1100, 0x86, [0x61, b'd', b'e', b'u']), // DTS-HD MA, multichannel, 48 kHz
            (0x1200, 0x90, [b'e', b'n', b'g', 0x00]), // presentation graphics
            (0x1A00, 0x92, [0x00, b'f', b'r', b'a']), // text subtitles
            (0x1B00, 0x20, [0x00, 0x00, 0x00, 0x00]), // MVC
            (0x1C00, 0x99, [0x00, 0x00, 0x00, 0x00]), // unknown
        ],
    );
    let info = parse("00000.clpi", &file).unwrap();

    assert_eq!(info.version, *b"0300");
    assert_eq!(info.name, "00000.CLPI");
    assert_eq!(
        info.streams,
        [
            entry(0x1011, 0x1B, 6, 2, 3, None),
            entry(0x1100, 0x86, 6, 1, 0, Some("deu")),
            entry(0x1200, 0x90, 0, 0, 0, Some("eng")),
            entry(0x1A00, 0x92, 0, 0, 0, Some("fra")),
            entry(0x1B00, 0x20, 0, 0, 0, None),
            entry(0x1C00, 0x99, 0, 0, 0, None),
        ]
    );

    let streams: Vec<Option<TsStream>> = info.streams.iter().map(built).collect();
    let [
        Some(TsStream::Video(video)),
        Some(TsStream::Audio(audio)),
        Some(TsStream::Graphics(graphics)),
        Some(TsStream::Text(text)),
        None,
        None,
    ] = streams.as_slice()
    else {
        panic!("unexpected stream kinds: {streams:?}");
    };
    assert_eq!(video.base.pid.get(), 0x1011);
    assert_eq!(video.base.stream_type, TsStreamType::AvcVideo);
    assert_eq!(video.video_format(), TsVideoFormat::Videoformat1080p);
    assert_eq!(video.frame_rate(), TsFrameRate::Framerate24);
    assert_eq!(video.aspect_ratio, TsAspectRatio::Aspect16_9);
    assert_eq!(audio.base.stream_type, TsStreamType::DtsHdMasterAudio);
    assert_eq!(audio.channel_layout, TsChannelLayout::ChannellayoutMulti);
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(audio.base.language_code(), Some("deu"));
    assert_eq!(
        graphics.base.stream_type,
        TsStreamType::PresentationGraphics
    );
    assert_eq!(graphics.base.language_code(), Some("eng"));
    assert_eq!(text.base.stream_type, TsStreamType::Subtitle);
    assert_eq!(text.base.language_code(), Some("fra"));
}

#[test]
fn accepts_all_four_versions() {
    for version in [*b"0100", *b"0200", *b"0240", *b"0300"] {
        let mut file = build_clpi(*b"HDMV0300", &[(0x1011, 0x1B, [0x62, 0x30, 0, 0])]);
        file.splice(4..8, version);
        let info = parse("x.clpi", &file).unwrap();
        assert_eq!(info.version, version);
        assert_eq!(info.streams.len(), 1);
    }
}

#[test]
fn walks_every_program_sequence() {
    let mut clip_data = vec![0, 2];
    clip_data.extend(program_header(1));
    clip_data.extend(entry_bytes(0x1011, 0x1B, [0x62, 0x30, 0, 0]));
    clip_data.extend(program_header(1));
    clip_data.extend(entry_bytes(0x1100, 0x86, [0x61, b'd', b'e', b'u']));
    let info = parse("p.clpi", &wrap_clip_data(&clip_data)).unwrap();
    assert_eq!(pids(&info), [0x1011, 0x1100]);
    assert_eq!(info.streams[1].coding_type, 0x86);
}

#[test]
fn keeps_both_entries_of_a_redeclared_pid_in_file_order() {
    let mut clip_data = vec![0, 2];
    clip_data.extend(program_header(1));
    clip_data.extend(entry_bytes(0x1011, 0x1B, [0x62, 0x30, 0, 0])); // AVC
    clip_data.extend(program_header(1));
    clip_data.extend(entry_bytes(0x1011, 0x24, [0x62, 0x30, 0, 0])); // HEVC
    let info = parse("p.clpi", &wrap_clip_data(&clip_data)).unwrap();
    assert_eq!(
        info.streams,
        [
            entry(0x1011, 0x1B, 6, 2, 3, None),
            entry(0x1011, 0x24, 6, 2, 3, None),
        ]
    );
}

#[test]
fn a_clip_without_program_sequences_has_no_streams() {
    // What follows looks like a stream count and an entry but must not be read.
    let mut clip_data = vec![0, 0];
    clip_data.extend_from_slice(&[0; 6]);
    clip_data.push(1);
    clip_data.push(0);
    clip_data.extend(entry_bytes(0x1011, 0x1B, [0x62, 0x30, 0, 0]));
    let info = parse("p.clpi", &wrap_clip_data(&clip_data)).unwrap();
    assert!(info.streams.is_empty());
}

#[test]
fn rejects_an_unknown_file_type() {
    let file = build_clpi(*b"XXXX0100", &[]);
    assert_eq!(
        parse("bad.clpi", &file).unwrap_err().to_string(),
        "unknown file type: XXXX0100"
    );
}

/// The file header with the program info address, followed by `rest`.
fn with_program_info_at(address: u32, rest: &[u8]) -> Vec<u8> {
    let mut file = b"HDMV0100".to_vec();
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&address.to_be_bytes());
    file.extend_from_slice(rest);
    file
}

#[test]
fn rejects_truncated_files() {
    let cases = [
        ("empty", Vec::new()),
        ("only the type indicator", b"HDMV0100".to_vec()),
        ("address out of range", with_program_info_at(100, &[])),
        (
            "block longer than the file",
            with_program_info_at(16, &100_u32.to_be_bytes()),
        ),
        (
            "no program sequence count",
            with_program_info_at(16, &[0, 0, 0, 1, 0]),
        ),
        (
            "no stream count",
            with_program_info_at(16, &[0, 0, 0, 5, 0, 1, 0, 0, 0]),
        ),
        (
            "no stream entry",
            with_program_info_at(16, &[0, 0, 0, 10, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0]),
        ),
    ];
    for (case, file) in cases {
        assert_eq!(parse("e", &file).unwrap_err().to_string(), EOF, "{case}");
    }
}

/// A block with one entry of `coding_type`, cut to `length` bytes.
fn one_entry_truncated(coding_type: u8, length: usize) -> Vec<u8> {
    let mut clip_data = vec![0; 10];
    clip_data[1] = 1; // program sequence count
    clip_data[8] = 1; // stream count
    clip_data.extend_from_slice(&0x1011_u16.to_be_bytes());
    clip_data.push(5);
    clip_data.push(coding_type);
    clip_data.extend_from_slice(&[0; 8]);
    clip_data.truncate(length);
    wrap_clip_data(&clip_data)
}

#[test]
fn rejects_truncation_within_each_stream_entry() {
    let cases = [
        (0x1B, 10), // PID
        (0x1B, 12), // coding info length
        (0x1B, 13), // coding type
        (0x1B, 14), // video format
        (0x1B, 15), // aspect ratio
        (0x81, 14), // channel layout
        (0x81, 15), // audio language
        (0x90, 14), // graphics language
        (0x92, 14), // text language
    ];
    for (coding_type, length) in cases {
        let file = one_entry_truncated(coding_type, length);
        assert_eq!(
            parse("t.clpi", &file).unwrap_err().to_string(),
            EOF,
            "type {coding_type:#04X} length {length}"
        );
    }
}

#[test]
fn entries_of_unknown_kind_may_lack_their_coding_info() {
    for coding_type in [0x20, 0x99] {
        let info = parse("t.clpi", &one_entry_truncated(coding_type, 14)).unwrap();
        assert_eq!(info.streams, [entry(0x1011, coding_type, 0, 0, 0, None)]);
    }
}

#[test]
fn parses_the_fixture_clips() {
    let info = parse(
        "00000.clpi",
        include_bytes!("../../tests/fixtures/BigBuckBunny/BDMV/CLIPINF/00000.clpi"),
    )
    .unwrap();
    assert_eq!(info.name, "00000.CLPI");
    assert_eq!(info.version, *b"0200");
    // The coding info is 21 bytes long; the language of the LPCM stream is unset.
    assert_eq!(
        info.streams,
        [
            entry(0x1011, 0x1B, 6, 1, 3, None),
            entry(0x1100, 0x80, 3, 1, 0, Some("\0\0\0")),
        ]
    );

    let clips: [(&str, &[u8]); 3] = [
        (
            "00011.clpi",
            include_bytes!("../../tests/fixtures/MultiPlaylist/BDMV/CLIPINF/00011.clpi"),
        ),
        (
            "00022.clpi",
            include_bytes!("../../tests/fixtures/MultiPlaylist/BDMV/CLIPINF/00022.clpi"),
        ),
        (
            "00033.clpi",
            include_bytes!("../../tests/fixtures/MultiPlaylist/BDMV/CLIPINF/00033.clpi"),
        ),
    ];
    for (name, data) in clips {
        let info = parse(name, data).unwrap();
        assert_eq!(info.name, name.to_ascii_uppercase());
        assert_eq!(info.version, *b"0200");
        assert_eq!(
            info.streams,
            [
                entry(0x1011, 0x1B, 6, 2, 3, None),
                entry(0x1100, 0x81, 6, 1, 0, Some("eng")),
            ]
        );
    }
}
