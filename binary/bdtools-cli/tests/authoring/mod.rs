//! Writes small Blu-ray discs with clips from ffmpeg.

#![allow(dead_code, reason = "every test binary uses a part of this module")]

use std::fs;
use std::path::{Path, PathBuf};

use super::muxing::common::run;
use super::muxing::out;

pub const VIDEO_PID: u16 = 0x1011;
pub const AUDIO_PID: u16 = 0x1100;
pub const TEXT_PID: u16 = 0x1800;

/// The `stream_coding_type` of the format.
pub const AVC: u8 = 0x1B;
pub const HEVC: u8 = 0x24;
pub const AC3: u8 = 0x81;
pub const LPCM: u8 = 0x80;
pub const TEXT: u8 = 0x92;

/// A stream as the stream number table and the clip information describe it.
#[derive(Clone, Copy)]
pub struct Stream {
    pub pid: u16,
    pub coding_type: u8,
    pub language: &'static str,
}

pub fn stream(pid: u16, coding_type: u8, language: &'static str) -> Stream {
    Stream {
        pid,
        coding_type,
        language,
    }
}

impl Stream {
    /// The coding type and its details.
    fn coding(&self) -> Vec<u8> {
        let mut coding = vec![self.coding_type];
        match self.coding_type {
            // 1080p at 24000/1001.
            AVC | HEVC => coding.extend([0x61, 0x30]),
            // UTF-8.
            TEXT => coding.push(1),
            // Stereo at 48 kHz.
            _ => coding.push(0x31),
        }
        coding.extend(self.language.bytes());
        coding.resize(5, 0);
        [vec![5], coding].concat()
    }
}

/// A play item. The times are 45 kHz ticks on the clock of the clip.
pub struct Item<'a> {
    pub clip: &'a str,
    pub angles: &'a [&'a str],
    pub times: (u32, u32),
}

/// A clip of text subtitles that starts at `sync` on the clock of the first play item.
pub struct TextPath<'a> {
    pub clip: &'a str,
    pub times: (u32, u32),
    pub sync: u32,
}

pub struct Disc {
    pub root: PathBuf,
}

impl Disc {
    /// Every test needs a name of its own.
    pub fn new(name: &str) -> Self {
        let root = out(name);
        let _ = fs::remove_dir_all(&root);
        for dir in ["PLAYLIST", "CLIPINF", "STREAM"] {
            fs::create_dir_all(root.join("BDMV").join(dir)).expect("create a directory");
        }
        let disc = Self { root };
        let mut index = b"INDX0200".to_vec();
        index.resize(128, 0);
        disc.write("index.bdmv", &index);
        disc
    }

    fn write(&self, name: &str, data: &[u8]) {
        fs::write(self.root.join("BDMV").join(name), data).expect("write a file");
    }

    pub fn playlist_path(&self, stem: &str) -> PathBuf {
        self.root.join(format!("BDMV/PLAYLIST/{stem}.mpls"))
    }

    pub fn clip_path(&self, stem: &str) -> PathBuf {
        self.root.join(format!("BDMV/STREAM/{stem}.m2ts"))
    }

    pub fn clip(&self, stem: &str, data: &[u8], streams: &[Stream]) {
        self.write(&format!("STREAM/{stem}.m2ts"), data);
        // One program, whose map has the PID 0x0100.
        let mut program = vec![0, 1, 0, 0, 0, 0, 1, 0, streams.len() as u8, 0];
        for stream in streams {
            program.extend(stream.pid.to_be_bytes());
            program.extend(stream.coding());
        }
        let mut info = b"HDMV0200\0\0\0\0".to_vec();
        info.extend(16_u32.to_be_bytes());
        info.extend((program.len() as u32).to_be_bytes());
        info.extend(program);
        self.write(&format!("CLIPINF/{stem}.clpi"), &info);
    }

    /// `marks` are chapters: the number of the play item and the time.
    pub fn playlist(
        &self,
        stem: &str,
        streams: &[Stream],
        items: &[Item],
        text: Option<&TextPath>,
        marks: &[(u16, u32)],
    ) {
        const START: usize = 0x3C;
        let mut body = vec![0, 0];
        body.extend((items.len() as u16).to_be_bytes());
        body.extend(u16::from(text.is_some()).to_be_bytes());
        for item in items {
            body.extend(short_block(&play_item(item, streams)));
        }
        if let Some(text) = text {
            let mut item = clip_ref(text.clip);
            item.extend([0, 0, 0, 2, 0]);
            item.extend(text.times.0.to_be_bytes());
            item.extend(text.times.1.to_be_bytes());
            item.extend([0, 0]);
            item.extend(text.sync.to_be_bytes());
            let path = [vec![0, 4, 0, 0, 0, 1], short_block(&item)].concat();
            body.extend(block(&path));
        }
        let body = block(&body);

        let mut table = (marks.len() as u16).to_be_bytes().to_vec();
        for (item, time) in marks {
            table.extend([0, 1]);
            table.extend(item.to_be_bytes());
            table.extend(time.to_be_bytes());
            table.extend([0xFF, 0xFF, 0, 0, 0, 0]);
        }

        let mut file = b"MPLS0200".to_vec();
        file.extend((START as u32).to_be_bytes());
        file.extend(((START + body.len()) as u32).to_be_bytes());
        file.resize(START, 0);
        file.extend(body);
        file.extend(block(&table));
        self.write(&format!("PLAYLIST/{stem}.mpls"), &file);
    }
}

fn play_item(item: &Item, streams: &[Stream]) -> Vec<u8> {
    let mut body = clip_ref(item.clip);
    // Not seamless.
    body.extend([0, if item.angles.is_empty() { 1 } else { 0x11 }, 0]);
    body.extend(item.times.0.to_be_bytes());
    body.extend(item.times.1.to_be_bytes());
    body.extend([0; 12]);
    if !item.angles.is_empty() {
        body.extend([item.angles.len() as u8 + 1, 0]);
        for angle in item.angles {
            body.extend(clip_ref(angle));
            body.push(0);
        }
    }
    let of = |wanted: &[u8]| {
        let streams = streams.iter();
        let streams = streams.filter(|stream| wanted.contains(&stream.coding_type));
        streams.copied().collect::<Vec<_>>()
    };
    let kinds = [of(&[AVC, HEVC]), of(&[AC3, LPCM]), of(&[TEXT])];
    let mut table = vec![0, 0];
    table.extend(kinds.iter().map(|streams| streams.len() as u8));
    table.resize(14, 0);
    for stream in kinds.concat() {
        let [high, low] = stream.pid.to_be_bytes();
        // Text subtitles are in a clip of the first sub-path, the others in that of the item.
        table.extend(match stream.coding_type {
            TEXT => [9, 2, 0, 0, high, low, 0, 0, 0, 0],
            _ => [9, 1, high, low, 0, 0, 0, 0, 0, 0],
        });
        table.extend(stream.coding());
    }
    body.extend(short_block(&table));
    body
}

fn clip_ref(stem: &str) -> Vec<u8> {
    format!("{stem}M2TS").into_bytes()
}

/// The data behind its length in 2 bytes.
fn short_block(data: &[u8]) -> Vec<u8> {
    [&(data.len() as u16).to_be_bytes(), data].concat()
}

/// The data behind its length in 4 bytes.
fn block(data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32).to_be_bytes(), data].concat()
}

/// The start of the video of a clip in 45 kHz ticks.
pub fn start_of(clip: &Path) -> u32 {
    #[rustfmt::skip]
    let output = run("ffprobe", &[
        "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=start_pts",
        "-of", "csv=p=0", clip.to_str().expect("UTF-8"),
    ]);
    let line = output.lines().next().expect("a stream");
    let ticks: u32 = line.trim_end_matches(',').parse().expect("a number");
    ticks / 2
}

/// A clip with nothing but text subtitles: a style segment and dialogs from (start, end) in
/// 90 kHz ticks, which contain their number.
pub fn text_clip(dialogs: &[(u32, u32)]) -> Vec<u8> {
    const MAP_PID: u16 = 0x0100;
    let table = |id, extension: u16, body: &[u8]| {
        let len = body.len() as u16 + 9;
        let mut section = vec![id];
        section.extend((0xB000 | len).to_be_bytes());
        section.extend(extension.to_be_bytes());
        section.extend([0xC1, 0, 0]);
        section.extend(body);
        section.extend(crc(&section).to_be_bytes());
        [vec![0], section].concat()
    };
    let [high, low] = MAP_PID.to_be_bytes();
    let programs = table(0, 1, &[0, 1, 0xE0 | high, low]);
    let [high, low] = TEXT_PID.to_be_bytes();
    // No clock; the registration of the HDMV formats; the stream.
    let mut map = vec![0xFF, 0xFF, 0xF0, 6, 5, 4, b'H', b'D', b'M', b'V'];
    map.extend([TEXT, 0xE0 | high, low, 0xF0, 0]);
    let mut file = packet(0, 0, &programs);
    file.extend(packet(MAP_PID, 0, &table(2, 1, &map)));

    let mut segments = vec![vec![0x81, 0, 4, 1, 2, 3, 4]];
    for (number, (start, end)) in dialogs.iter().enumerate() {
        let mut segment = vec![0x82, 0, 11, 0];
        segment.extend(start.to_be_bytes());
        segment.push(0);
        segment.extend(end.to_be_bytes());
        segment.push(number as u8);
        segments.push(segment);
    }
    for (counter, segment) in segments.iter().enumerate() {
        // The private stream 1 without times.
        let mut pes = vec![0, 0, 1, 0xBD];
        pes.extend((segment.len() as u16 + 3).to_be_bytes());
        pes.extend([0x80, 0, 0]);
        pes.extend(segment);
        file.extend(packet(TEXT_PID, counter as u8, &pes));
    }
    file
}

/// A transport packet of 192 bytes in which a payload starts and ends.
fn packet(pid: u16, counter: u8, payload: &[u8]) -> Vec<u8> {
    let [high, low] = pid.to_be_bytes();
    let mut packet = vec![0, 0, 0, 0, 0x47, 0x40 | high, low, 0x30 | counter & 15];
    let stuffing = 184 - 1 - payload.len();
    packet.push(stuffing as u8);
    if stuffing > 0 {
        packet.push(0);
        packet.resize(packet.len() + stuffing - 1, 0xFF);
    }
    packet.extend(payload);
    packet
}

/// The checksum of tables in transport streams.
fn crc(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            let carry = crc >> 31;
            crc = crc << 1 ^ (carry * 0x04C1_1DB7);
        }
    }
    crc
}
