//! `bdtools::info` on a file made by mkvmerge, checked against the file itself and other tools.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use bdtools::ebml::{read_id, read_size};
use bdtools::info::{InfoOptions, Positions, info};
use bdtools::matroska::schema;

fn print(path: &Path, opts: &InfoOptions) -> String {
    let mut out = Vec::new();
    info(path, opts, &mut out).expect("print the file");
    String::from_utf8(out).expect("UTF-8")
}

#[test]
fn every_track_has_a_track_entry_line() {
    let path = common::ref_mkv();
    let json = common::run("mkvmerge", &["-J", path.to_str().unwrap()]);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    let text = print(&path, &InfoOptions::default());
    let entries = text
        .lines()
        .filter(|line| *line == "| + TrackEntry")
        .count();
    assert_eq!(entries, json["tracks"].as_array().unwrap().len());
    assert_eq!(entries, 2);
}

/// The part of a tree line after `marker`, up to the next space.
fn number_after(line: &str, marker: &str) -> Option<u64> {
    let (_, rest) = line.rsplit_once(marker)?;
    rest.split(' ').next()?.parse().ok()
}

#[test]
fn printed_positions_and_sizes_match_the_file() {
    let path = common::ref_mkv();
    let data = std::fs::read(&path).unwrap();
    let opts = InfoOptions {
        all: true,
        positions: Positions::Decimal,
        sizes: true,
        ..InfoOptions::default()
    };
    let text = print(&path, &opts);
    // The payload ranges of the elements around the current line.
    let mut open: Vec<(u64, u64)> = vec![(0, data.len() as u64)];
    let mut elements = 0;
    for line in text.lines() {
        let (indent, rest) = line.split_once("+ ").unwrap();
        let name = rest.split([':', ' ']).next().unwrap();
        if name == "Frame" {
            assert!(!line.contains(" at "), "{line}");
            continue;
        }
        let pos = number_after(line, " at ").expect(line);
        let data_size = number_after(line, " data size ").expect(line);
        let sizes = line.rsplit_once(" data size ").unwrap().0;
        let total = number_after(sizes, " size ").expect(line);

        let mut header = &data[usize::try_from(pos).unwrap()..];
        let (id, id_len) = read_id(&mut header).unwrap().unwrap();
        let (size, size_len) = read_size(&mut header).unwrap();
        assert_eq!(schema::by_name(name).expect(line).id, id, "{line}");
        assert_eq!(size, Some(data_size), "{line}");
        let header_len = u64::from(id_len + size_len);
        assert_eq!(header_len + data_size, total, "{line}");

        open.truncate(indent.len() + 1);
        let &(start, end) = open.last().unwrap();
        assert_eq!(open.len(), indent.len() + 1, "{line}");
        assert_eq!(pos, start, "a gap before {line}");
        assert!(pos + total <= end, "{line}");
        open.last_mut().unwrap().0 = pos + total;
        open.push((pos + header_len, pos + total));
        elements += 1;
    }
    // The last element of every level ends where its parent does.
    let end = data.len() as u64;
    assert_eq!(open[0], (end, end));
    assert!(elements > 285, "{elements} elements");
}

#[derive(Debug, PartialEq)]
struct Frame {
    timestamp_ms: f64,
    size: u64,
    key: bool,
}

/// The frames of `-s` lines by track number, and the letters in front of them.
fn summary_frames(text: &str) -> (BTreeMap<u64, Vec<Frame>>, String) {
    let mut frames: BTreeMap<u64, Vec<Frame>> = BTreeMap::new();
    let mut letters = String::new();
    for line in text.lines().filter(|line| !line.starts_with("Track ")) {
        let fields: Vec<&str> = line.split(", ").collect();
        let [track, timestamp, _, size, _] = fields[..] else {
            panic!("{line}");
        };
        let (letter, track) = track.split_once(" track ").unwrap();
        letters.push_str(letter);
        let timestamp = timestamp.strip_prefix("timestamp ").unwrap();
        let ns = bdtools::time::parse_timestamp(timestamp).unwrap();
        frames
            .entry(track.parse().unwrap())
            .or_default()
            .push(Frame {
                timestamp_ms: ns as f64 / 1e6,
                size: size.strip_prefix("size ").unwrap().parse().unwrap(),
                key: letter == "I",
            });
    }
    (frames, letters)
}

#[test]
fn summary_frames_match_the_packets_of_ffprobe() {
    let path = common::ref_mkv();
    let opts = InfoOptions {
        summary: true,
        ..InfoOptions::default()
    };
    let (frames, letters) = summary_frames(&print(&path, &opts));
    let packets = common::run(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "packet=stream_index,pts_time,size,flags",
            "-of",
            "json",
            path.to_str().unwrap(),
        ],
    );
    let packets: serde_json::Value = serde_json::from_str(&packets).unwrap();
    let mut expected: BTreeMap<u64, Vec<Frame>> = BTreeMap::new();
    for packet in packets["packets"].as_array().unwrap() {
        let text = |key: &str| packet[key].as_str().unwrap();
        // mkvmerge numbers the tracks from 1 in stream order.
        let track = packet["stream_index"].as_u64().unwrap() + 1;
        expected.entry(track).or_default().push(Frame {
            timestamp_ms: text("pts_time").parse::<f64>().unwrap() * 1000.0,
            size: text("size").parse().unwrap(),
            key: text("flags").contains('K'),
        });
    }
    assert_eq!(frames.len(), expected.len());
    for (track, expected) in &expected {
        let frames = &frames[track];
        assert_eq!(frames.len(), expected.len(), "track {track}");
        for (frame, expected) in frames.iter().zip(expected) {
            let difference = (frame.timestamp_ms - expected.timestamp_ms).abs();
            assert!(difference <= 1.0, "{frame:?} {expected:?}");
            assert_eq!((frame.size, frame.key), (expected.size, expected.key));
        }
    }
    // The video has reference and non-reference frames between its keyframes.
    for letter in ['I', 'P', 'B'] {
        assert!(letters.contains(letter), "no {letter} frame");
    }
}

#[test]
fn track_totals_are_the_sums_of_the_frames() {
    let opts = InfoOptions {
        summary: true,
        track_info: true,
        ..InfoOptions::default()
    };
    let text = print(&common::ref_mkv(), &opts);
    let (frames, _) = summary_frames(&text);
    let totals: Vec<&str> = text
        .lines()
        .filter(|line| line.ends_with(" bit/s"))
        .collect();
    assert_eq!(totals.len(), frames.len());
    for (line, (track, frames)) in totals.iter().zip(&frames) {
        let bytes: u64 = frames.iter().map(|frame| frame.size).sum();
        let start = format!("Track {track}: {} blocks, {bytes} bytes, ", frames.len());
        assert!(line.starts_with(&start), "{line}");
    }
}
