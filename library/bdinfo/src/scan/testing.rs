//! Synthetic discs for the tests of the scan.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

use crate::clpi::clips::build_clpi;
use crate::disc::testing::disc_with;
use crate::error::ScanError;
use crate::mpls::playlists::{build_item_codec, build_mpls, chapter_entry, pl_stream};
use crate::ts::ScanPass;
use crate::ts::packets::{packet, pes_dts, tables};
use crate::vfs::{DiscFs, Entry, MemFs, ReadSeek};

/// 1080p video with 24 frames per second in a clip information file.
pub(super) const VIDEO: (u16, u8, [u8; 4]) = (0x1011, 0x1B, [0x62, 0x30, 0, 0]);
/// English AC-3 audio in a clip information file.
pub(super) const AUDIO: (u16, u8, [u8; 4]) = (0x1100, 0x81, [0x61, b'e', b'n', b'g']);

/// A clip information file with entries of (PID, coding type, coding info).
pub(super) fn clip_file(entries: &[(u16, u8, [u8; 4])]) -> Vec<u8> {
    build_clpi(*b"HDMV0300", entries)
}

/// A playlist in which every item plays the same part of its clip.
pub(super) struct PlaylistFile<'a> {
    pub(super) clips: &'a [&'a str],
    pub(super) codec: [u8; 4],
    /// Ticks of the 45 kHz clock.
    pub(super) in_time: u32,
    pub(super) out_time: u32,
    pub(super) angles: &'a [&'a str],
    /// PIDs of AC-3 streams that the playlist declares.
    pub(super) audio: &'a [u16],
    /// Kind, play item and time of the marks.
    pub(super) marks: &'a [(u8, u16, u32)],
}

impl Default for PlaylistFile<'_> {
    /// Plays 100 s of the clip 00000.
    fn default() -> Self {
        Self {
            clips: &["00000"],
            codec: *b"M2TS",
            in_time: 0,
            out_time: 4_500_000,
            angles: &[],
            audio: &[],
            marks: &[],
        }
    }
}

impl PlaylistFile<'_> {
    pub(super) fn build(&self) -> Vec<u8> {
        let coding = AUDIO.2;
        let streams: Vec<u8> = self
            .audio
            .iter()
            .flat_map(|&pid| pl_stream(1, pid, 0x81, coding))
            .collect();
        let counts = [0, self.audio.len() as u8, 0, 0, 0, 0, 0];
        let angles = (!self.angles.is_empty()).then_some(self.angles);
        let (start, end) = (self.in_time, self.out_time);
        let items: Vec<_> = self
            .clips
            .iter()
            .map(|clip| build_item_codec(clip, self.codec, start, end, angles, counts, &streams))
            .collect();
        let marks: Vec<_> = self
            .marks
            .iter()
            .map(|&(kind, item, time)| chapter_entry(kind, item, time))
            .collect();
        build_mpls(0, &items, &marks)
    }
}

/// The start of an AVC stream: a parameter set of High Profile 4.1 in 100 bytes.
pub(super) fn parameter_set() -> Vec<u8> {
    let mut data = vec![0x00, 0x00, 0x01, 0x67, 100, 0x00, 41];
    data.resize(100, 0xAA);
    data
}

/// A packet with a video frame at `second`.
pub(super) fn frame(second: u64) -> Vec<u8> {
    let time = second * 90_000;
    packet(0x1011, true, &pes_dts(0xE0, time, time, &parameter_set()))
}

/// A stream file with one frame at each of `seconds`. A frame is counted when the
/// next one comes.
pub(super) fn video_file(seconds: &[u64]) -> Vec<u8> {
    let mut file = tables(&[(0x1B, 0x1011)]);
    file.extend(seconds.iter().flat_map(|&second| frame(second)));
    file
}

/// Bytes that the full pass reads at once.
pub(super) const CHUNK: usize = ScanPass::Full.chunk_size();

/// A stream file that needs two chunks: frames at the seconds `head` are in the
/// first one, those at `tail` in the second.
pub(super) fn two_chunk_file(streams: &[(u8, u16)], head: &[u64], tail: &[u64]) -> Vec<u8> {
    let mut file = tables(streams);
    file.extend(head.iter().flat_map(|&second| frame(second)));
    while file.len() <= CHUNK {
        file.extend(packet(0x1FFF, false, &[0; 184]));
    }
    file.extend(tail.iter().flat_map(|&second| frame(second)));
    file
}

/// A clip with video and what its stream file holds.
pub(super) struct Clip<'a> {
    pub(super) stem: &'a str,
    pub(super) data: Vec<u8>,
    /// From where on the stream file cannot be read.
    pub(super) fault: Option<usize>,
}

impl<'a> Clip<'a> {
    pub(super) fn new(stem: &'a str, data: Vec<u8>) -> Self {
        Self {
            stem,
            data,
            fault: None,
        }
    }

    pub(super) fn with_fault(self, offset: usize) -> Self {
        Self {
            fault: Some(offset),
            ..self
        }
    }
}

/// A disc with playlists that play 100 s of each of their clips and have chapters
/// at 0 s and 45 s of the first one.
pub(super) fn disc_of(clips: &[Clip<'_>], playlists: &[(&str, &[&str])]) -> MemFs {
    let mut disc = disc_with(&[]);
    for Clip { stem, data, .. } in clips {
        let info = clip_file(&[VIDEO]);
        disc.add_file(&["BDMV", "CLIPINF"], &format!("{stem}.clpi"), info);
        let name = format!("{stem}.m2ts");
        disc.add_file(&["BDMV", "STREAM"], &name, data.as_slice());
    }
    for (stem, clips) in playlists {
        let file = PlaylistFile {
            clips,
            marks: &[(1, 0, 0), (1, 0, 2_025_000)],
            ..PlaylistFile::default()
        };
        disc.add_file(&["BDMV", "PLAYLIST"], &format!("{stem}.mpls"), file.build());
    }
    for Clip { stem, fault, .. } in clips {
        if let Some(offset) = fault {
            let name = format!("{stem}.m2ts");
            disc = disc.with_read_fault(&["BDMV", "STREAM", &name], *offset as u64);
        }
    }
    disc
}

/// A disc with the playlist 00000 of the clip 00000.
pub(super) fn one_clip_disc(clip: Vec<u8>, fault: Option<usize>) -> MemFs {
    let clip = Clip {
        fault,
        ..Clip::new("00000", clip)
    };
    disc_of(&[clip], &[("00000", &["00000"])])
}

/// Three playlists over three clips, one of which two playlists share.
pub(super) fn shared_clip_disc() -> MemFs {
    disc_of(
        &[
            Clip::new("00011", video_file(&[1, 2, 3])),
            Clip::new("00022", video_file(&[1, 2])),
            Clip::new("00033", video_file(&[1])),
        ],
        &[
            ("00000", &["00011"]),
            ("00001", &["00022"]),
            ("00002", &["00033", "00011"]),
        ],
    )
}

/// A disc on which some stream files cannot be opened, with a record of all reads.
#[derive(Debug)]
pub(super) struct WatchedFs {
    disc: MemFs,
    /// Extensions of the files that do not open.
    unopenable: &'static [&'static str],
    /// The sizes of the buffers that were to be filled from stream files.
    reads: Arc<Mutex<Vec<usize>>>,
}

impl WatchedFs {
    pub(super) fn new(disc: MemFs) -> Self {
        Self::with_unopenable(disc, &[])
    }

    pub(super) fn with_unopenable(disc: MemFs, extensions: &'static [&'static str]) -> Self {
        Self {
            disc,
            unopenable: extensions,
            reads: Arc::default(),
        }
    }

    /// The reads since the last call.
    pub(super) fn take_reads(&self) -> Vec<usize> {
        std::mem::take(&mut self.reads.lock().unwrap())
    }
}

impl DiscFs for WatchedFs {
    fn volume_label(&self) -> String {
        self.disc.volume_label()
    }

    fn list(&self, dir: &[&str]) -> io::Result<Vec<Entry>> {
        self.disc.list(dir)
    }

    fn open(&self, path: &[&str]) -> io::Result<Box<dyn ReadSeek + Send>> {
        let name = path[path.len() - 1];
        if self.unopenable.iter().any(|end| name.ends_with(end)) {
            return Err(io::Error::other("injected io failure"));
        }
        let source = self.disc.open(path)?;
        if !path.contains(&"STREAM") {
            return Ok(source);
        }
        let reads = Arc::clone(&self.reads);
        Ok(Box::new(WatchedReader { source, reads }))
    }

    fn take_errors(&self) -> Vec<ScanError> {
        Vec::new()
    }
}

struct WatchedReader {
    source: Box<dyn ReadSeek + Send>,
    reads: Arc<Mutex<Vec<usize>>>,
}

impl Read for WatchedReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads.lock().unwrap().push(buf.len());
        self.source.read(buf)
    }
}

impl Seek for WatchedReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.source.seek(position)
    }
}
