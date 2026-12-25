//! Runs the demuxer in a way that lets tests look inside.

use std::collections::BTreeMap;

use crate::scan::metadata::{ScanClip, ScanPlaylist};
use crate::stream::{Pid, TsAudioStream, TsStream, TsStreamType, TsVideoStream};

use super::packets::tables;
use super::{Demuxer, PidState, ScanPass, TsStreamFile};

pub(super) const AVC: u8 = 0x1B;
pub(super) const MVC: u8 = 0x20;
pub(super) const AC3: u8 = 0x81;
pub(super) const PGS: u8 = 0x90;
pub(super) const TEXT: u8 = 0x92;

pub(super) const FILE_NAME: &str = "00000.M2TS";
pub(super) const VIDEO_PID: u16 = 0x1011;
pub(super) const AUDIO_PID: u16 = 0x1100;

/// A payload unit as the codec scanner got it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unit {
    pub(super) pid: u16,
    /// Bytes for the scanner.
    pub(super) stored: usize,
    /// Bytes counted.
    pub(super) transferred: usize,
    pub(super) bit_rate: i64,
}

/// What is left of a scan.
pub(super) struct Probe {
    pub(super) file: TsStreamFile,
    pub(super) states: BTreeMap<u16, PidState>,
    pub(super) units: Vec<Unit>,
}

impl Probe {
    pub(super) fn stream_type(&self, pid: u16) -> Option<TsStreamType> {
        self.file.streams.get(&pid).map(TsStream::stream_type)
    }

    /// PID and stored bytes of every unit.
    pub(super) fn stored(&self) -> Vec<(u16, usize)> {
        let units = self.units.iter();
        units.map(|unit| (unit.pid, unit.stored)).collect()
    }

    /// Payload bytes of all units of `pid`, including one that is not complete.
    pub(super) fn transferred(&self, pid: u16) -> usize {
        let units = self.units.iter().filter(|unit| unit.pid == pid);
        units.map(|unit| unit.transferred).sum::<usize>()
            + self.states[&pid].buffer.transfer_length()
    }

    pub(super) fn bit_rates(&self) -> Vec<i64> {
        self.units.iter().map(|unit| unit.bit_rate).collect()
    }
}

/// Scans `content` in one chunk.
pub(super) fn probe(content: &[u8], playlist: &mut ScanPlaylist, pass: ScanPass) -> Probe {
    probe_in_chunks(content, playlist, pass, content.len())
}

pub(super) fn probe_in_chunks(
    content: &[u8],
    playlist: &mut ScanPlaylist,
    pass: ScanPass,
    chunk_size: usize,
) -> Probe {
    let mut file = TsStreamFile::new(FILE_NAME);
    let mut demuxer = Demuxer::new(&mut file, std::slice::from_mut(playlist), pass);
    if !content.chunks(chunk_size).any(|chunk| demuxer.parse(chunk)) {
        demuxer.finish();
    }
    let Demuxer { states, units, .. } = demuxer;
    Probe {
        file,
        states,
        units,
    }
}

/// Scans `content` in the full pass without a playlist that plays it.
pub(super) fn probe_full(content: &[u8]) -> Probe {
    probe(content, &mut empty_playlist(), ScanPass::Full)
}

/// Scans the units `units` of (PID, unit) behind the tables for `streams`, in the
/// full pass and for `playlist`.
pub(super) fn probe_units(
    streams: &[(u8, u16)],
    units: &[(u16, Vec<u8>)],
    playlist: &mut ScanPlaylist,
) -> Probe {
    probe(&stream_file(streams, units), playlist, ScanPass::Full)
}

/// The tables for `streams`, then `units` of (PID, unit).
pub(super) fn stream_file(streams: &[(u8, u16)], units: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut content = tables(streams);
    for (pid, unit) in units {
        content.extend(super::packets::unit(*pid, unit));
    }
    content
}

/// A playlist without clips.
pub(super) fn empty_playlist() -> ScanPlaylist {
    ScanPlaylist {
        name: "00000.MPLS".to_owned(),
        ..ScanPlaylist::default()
    }
}

pub(super) fn clip(time_in: f64, time_out: f64) -> ScanClip {
    ScanClip {
        name: FILE_NAME.to_owned(),
        time_in,
        time_out,
        ..ScanClip::default()
    }
}

pub(super) fn video(pid: u16, is_vbr: bool) -> TsStream {
    let mut stream = TsVideoStream::default();
    stream.base.pid = Pid::new(pid);
    stream.base.stream_type = TsStreamType::AvcVideo;
    stream.base.is_vbr = is_vbr;
    TsStream::Video(stream)
}

pub(super) fn audio(stream_type: TsStreamType) -> TsAudioStream {
    let mut stream = TsAudioStream::default();
    stream.base.pid = Pid::new(AUDIO_PID);
    stream.base.stream_type = stream_type;
    stream
}

/// A playlist that plays the file from 0 to 1000 s and presents a video stream of
/// variable and an audio stream of constant bit rate.
pub(super) fn video_playlist() -> ScanPlaylist {
    ScanPlaylist {
        stream_clips: vec![clip(0.0, 1000.0)],
        streams: BTreeMap::from([
            (VIDEO_PID, video(VIDEO_PID, true)),
            (AUDIO_PID, TsStream::Audio(audio(TsStreamType::Ac3Audio))),
        ]),
        ..empty_playlist()
    }
}

/// A sequence parameter set, from which the AVC scanner learns all it needs.
pub(super) const AVC_PARAMETERS: [u8; 8] = [0x00, 0x00, 0x01, 0x67, 100, 0x00, 41, 0x00];
