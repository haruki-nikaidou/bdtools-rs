//! Prints small hand-built files.

use std::io::Cursor;

use super::*;
use crate::matroska::schema::ElementId;
use crate::matroska::test_segment::{bytes, file, known, unknown};

fn print(data: &[u8], opts: &InfoOptions) -> String {
    let mut out = Vec::new();
    print_file(Cursor::new(data), opts, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

/// A video track with number 1 and an audio track with number 5, one frame per 40 ms.
fn tracks() -> Vec<u8> {
    let entry = |number, track_type, media| {
        Element::master(
            ids::TRACK_ENTRY,
            vec![
                Element::uint(ids::TRACK_NUMBER, number),
                Element::uint(ids::TRACK_TYPE, track_type),
                Element::text(ids::CODEC_ID, "X_TEST"),
                Element::uint(ids::DEFAULT_DURATION, 40_000_000),
                media,
            ],
        )
    };
    let video = vec![
        Element::uint(ids::PIXEL_WIDTH, 720),
        Element::uint(ids::PIXEL_HEIGHT, 576),
        Element::uint(ids::DISPLAY_WIDTH, 1024),
    ];
    let audio = vec![
        Element::float(ids::SAMPLING_FREQUENCY, 44_100.0),
        Element::uint(ids::BIT_DEPTH, 16),
    ];
    bytes(&Element::master(
        ids::TRACKS,
        vec![
            entry(1, 1, Element::master(ids::VIDEO, video)),
            entry(5, 2, Element::master(ids::AUDIO, audio)),
        ],
    ))
}

/// Timestamp 1000; a key SimpleBlock, a discardable one, a laced audio block, a BlockGroup with
/// two references and an element the schema does not know.
fn cluster_payload() -> Vec<u8> {
    let long: Vec<u8> = [0x81, 0, 0, 0x80].into_iter().chain(0..17).collect();
    let children = [
        Element::uint(ids::TIMESTAMP, 1000),
        Element::binary(ids::SIMPLE_BLOCK, long),
        Element::binary(ids::SIMPLE_BLOCK, [0x81, 0, 40, 0x01, 7]),
        Element::binary(ids::SIMPLE_BLOCK, [0x85, 0, 0, 0x82, 1, 1, 8, 9, 9]),
        Element::master(
            ids::BLOCK_GROUP,
            vec![
                Element::binary(ids::BLOCK, [0x81, 0, 80, 0, 1, 2]),
                Element::uint(ids::BLOCK_DURATION, 60),
                Element::int(ids::REFERENCE_BLOCK, -80),
                Element::int(ids::REFERENCE_BLOCK, -40),
            ],
        ),
        Element::binary(ElementId(0x4DBC), [1, 2]),
    ];
    children.iter().flat_map(bytes).collect()
}

fn sample() -> Vec<u8> {
    let cues = bytes(&Element::master(ids::CUES, vec![]));
    let cluster = known(ids::CLUSTER, &cluster_payload());
    file(known, &[&tracks(), &cluster, &cues])
}

#[test]
fn the_tree_stops_at_the_first_cluster() {
    let segment_size = tracks().len() + known(ids::CLUSTER, &cluster_payload()).len() + 5;
    let expected = format!(
        "\
+ EBML
|+ DocType: matroska
+ Segment: size {segment_size}
|+ Tracks
| + TrackEntry
|  + TrackNumber: 1 (track ID 0)
|  + TrackType: 1 (video)
|  + CodecID: X_TEST
|  + DefaultDuration: 00:00:00.040000000 (25.000 fps)
|  + Video
|   + PixelWidth: 720
|   + PixelHeight: 576
|   + DisplayWidth: 1024
| + TrackEntry
|  + TrackNumber: 5 (track ID 1)
|  + TrackType: 2 (audio)
|  + CodecID: X_TEST
|  + DefaultDuration: 00:00:00.040000000
|  + Audio
|   + SamplingFrequency: 44100
|   + BitDepth: 16
|+ Cluster
"
    );
    assert_eq!(print(&sample(), &InfoOptions::default()), expected);
}

const CLUSTER_TREE: &str = "\
|+ Cluster
| + Timestamp: 00:00:01.000000000
| + SimpleBlock: track 1, 1 frame(s), timestamp 00:00:01.000000000, key
|  + Frame: size 17
| + SimpleBlock: track 1, 1 frame(s), timestamp 00:00:01.040000000, discardable
|  + Frame: size 1
| + SimpleBlock: track 5, 2 frame(s), timestamp 00:00:01.000000000, key
|  + Frame: size 1
|  + Frame: size 2
| + BlockGroup
|  + Block: track 1, 1 frame(s), timestamp 00:00:01.080000000
|   + Frame: size 2
|  + BlockDuration: 00:00:00.060000000
|  + ReferenceBlock: -80
|  + ReferenceBlock: -40
| + Unknown element 0x4DBC: length 2, data: 0x01 0x02
";

#[test]
fn continuing_prints_the_blocks_and_skips_the_cues() {
    let opts = InfoOptions {
        continue_walk: true,
        ..InfoOptions::default()
    };
    let text = print(&sample(), &opts);
    let expected = format!("{CLUSTER_TREE}|+ Cues (children skipped)\n");
    assert!(text.ends_with(&expected), "{text}");
    let all = InfoOptions {
        all: true,
        ..InfoOptions::default()
    };
    let text = print(&sample(), &all);
    assert!(
        text.ends_with(&format!("{CLUSTER_TREE}|+ Cues\n")),
        "{text}"
    );
}

#[test]
fn unknown_sizes_are_printed_as_such() {
    let cluster = unknown(ids::CLUSTER, &cluster_payload());
    let cues = bytes(&Element::master(ids::CUES, vec![]));
    let data = file(unknown, &[&tracks(), &cluster, &cluster, &cues]);
    let opts = InfoOptions {
        all: true,
        ..InfoOptions::default()
    };
    let text = print(&data, &opts);
    assert!(text.contains("\n+ Segment: size unknown\n"), "{text}");
    let tail = format!("{CLUSTER_TREE}{CLUSTER_TREE}|+ Cues\n");
    assert!(text.ends_with(&tail), "{text}");

    let opts = InfoOptions {
        positions: Positions::Hex,
        sizes: true,
        ..opts
    };
    let text = print(&data, &opts);
    let pos = data.len() - cues.len();
    let last = format!("|+ Cues at 0x{pos:x} size 5 data size 0\n");
    assert!(text.ends_with(&last), "{text}");
    let pos = pos - cluster.len();
    let line = format!("|+ Cluster at 0x{pos:x} size unknown\n");
    assert!(text.contains(&line), "{text}");
}

#[test]
fn frames_show_checksums_and_bytes() {
    let opts = |hexdump| InfoOptions {
        continue_walk: true,
        checksums: true,
        hexdump,
        ..InfoOptions::default()
    };
    let adler = format::adler32(&(0..17).collect::<Vec<u8>>());
    let start = "00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f";
    for (hexdump, dump) in [
        (Hexdump::None, String::new()),
        (Hexdump::Start, format!(" hexdump {start} ...")),
        (Hexdump::Full, format!(" hexdump {start} 10")),
    ] {
        let line = format!("|  + Frame: size 17 (adler: 0x{adler:08x}){dump}\n");
        let text = print(&sample(), &opts(hexdump));
        assert!(text.contains(&line), "{text}");
    }
}

#[test]
fn the_summary_lists_tracks_frames_and_totals() {
    let opts = InfoOptions {
        summary: true,
        track_info: true,
        ..InfoOptions::default()
    };
    let long = format::adler32(&(0..17).collect::<Vec<u8>>());
    let expected = format!(
        "\
Track 1: video, X_TEST, ID 0, language eng, default duration 40.000 ms, pixels 720x576, display 1024x576
Track 5: audio, X_TEST, ID 1, language eng, default duration 40.000 ms, 44100 Hz, 1 channels, 16 bits
I track 1, timestamp 00:00:01.000000000, duration 00:00:00.040000000, size 17, adler 0x{long:08x}
B track 1, timestamp 00:00:01.040000000, duration 00:00:00.040000000, size 1, adler 0x00080008
I track 5, timestamp 00:00:01.000000000, duration 00:00:00.040000000, size 1, adler 0x00090009
I track 5, timestamp 00:00:01.040000000, duration 00:00:00.040000000, size 2, adler 0x001d0013
B track 1, timestamp 00:00:01.080000000, duration 00:00:00.060000000, size 2, adler 0x00060004
Track 1: 3 blocks, 20 bytes, 1.140000000 s, 140 bit/s
Track 5: 1 blocks, 3 bytes, 1.080000000 s, 22 bit/s
"
    );
    assert_eq!(print(&sample(), &opts), expected);
}

#[test]
fn track_info_alone_follows_the_whole_tree() {
    let opts = InfoOptions {
        track_info: true,
        ..InfoOptions::default()
    };
    let text = print(&sample(), &opts);
    let tail = "|+ Cues (children skipped)
Track 1: 3 blocks, 20 bytes, 1.140000000 s, 140 bit/s
Track 5: 1 blocks, 3 bytes, 1.080000000 s, 22 bit/s
";
    assert!(text.ends_with(tail), "{text}");
}

#[test]
fn a_block_of_an_unlisted_track_gets_its_own_totals() {
    let block = Element::binary(ids::SIMPLE_BLOCK, [0x83, 0, 0, 0x80, 1]);
    let payload = [bytes(&Element::uint(ids::TIMESTAMP, 0)), bytes(&block)].concat();
    let data = file(known, &[&tracks(), &known(ids::CLUSTER, &payload)]);
    let opts = InfoOptions {
        track_info: true,
        ..InfoOptions::default()
    };
    let text = print(&data, &opts);
    let last = "Track 3: 1 blocks, 1 bytes, 0.000000000 s, 0 bit/s\n";
    assert!(text.ends_with(last), "{text}");
}
