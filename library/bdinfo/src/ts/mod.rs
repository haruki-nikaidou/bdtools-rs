//! Demuxer for the transport stream of a clip (`*.m2ts`, `*.ssif`).
//!
//! [`TsStreamFile::scan`] finds the elementary streams through the program tables,
//! has the codec scanners describe them and counts packets and bytes for the
//! playlists that play the file. Data that makes no sense never fails a scan: the
//! demuxer looks for the next sync byte and goes on.
//!
//! The interleaved file of a 3D clip holds the packets of both views and needs no
//! special treatment.

mod packet;
mod pes;
mod psi;
mod rates;
mod threaded;

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::atomic::AtomicBool;

use crate::error::BdError;
use crate::scan::measured::{self, MeasuredSnapshot};
use crate::scan::metadata::{self, ScanPlaylist};
use crate::stream::{Pid, StreamKind, TsStream, TsStreamType};

use packet::{PacketEvent, PacketWalk};
use pes::{PesEvent, PidState};
use psi::ProgramTables;

/// What was counted between two frames of a video stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TsStreamDiagnostics {
    /// Payload bytes.
    pub bytes: u64,
    /// Transport packets.
    pub packets: u64,
    /// Presentation time in seconds, on the clip's own timeline, of the frame
    /// that ended the interval. The last sample of a file has the latest video
    /// time of any stream instead, so in a 3D file a dependent view can end with
    /// the base view's time.
    pub marker: f64,
    /// Length of the interval in seconds.
    pub interval: f64,
    /// Picture type as named by the codec scanner; `None` when it saw no frame.
    pub tag: Option<String>,
}

/// How much of a stream file is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPass {
    /// Until the codec scanners know all streams.
    Quick,
    /// The whole file, to measure it.
    Full,
}

impl ScanPass {
    /// Bytes per read. This bounds what a damaged spot in the file costs: how long
    /// a read can hang, how late a scan is cancelled, and how much of the file is
    /// lost.
    #[must_use]
    pub const fn chunk_size(self) -> usize {
        match self {
            Self::Quick => 16_384,
            Self::Full => 262_144,
        }
    }
}

/// A stream file and what a scan found in it.
#[derive(Debug, Clone, PartialEq)]
pub struct TsStreamFile {
    /// Name of the `*.m2ts` file in upper case, also when the clip is read from
    /// its interleaved file. Clips of the playlists are matched by it.
    pub name: String,
    /// Name of the interleaved file in upper case if the clip is read from that.
    pub interleaved_name: Option<String>,
    /// Bytes read, without the chunk in which a quick pass ended.
    pub size: u64,
    /// Seconds between the first and the last decoding time.
    pub length: f64,
    /// The elementary streams by PID.
    pub streams: BTreeMap<u16, TsStream>,
    /// Their PIDs in the order in which the map table introduced them.
    pub stream_order: Vec<u16>,
    /// The frames of every video stream. PIDs of other streams, and PIDs of
    /// unknown coding type, have an empty list.
    pub stream_diagnostics: BTreeMap<u16, Vec<TsStreamDiagnostics>>,
    /// Whether to copy what the codec scanners find into the playlists after every
    /// chunk, see [`metadata::backfill_playlist_detail`]. For a full pass without a
    /// quick one before it.
    pub backfill_detail: bool,
}

impl TsStreamFile {
    /// A file that has not been scanned.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_ascii_uppercase(),
            interleaved_name: None,
            size: 0,
            length: 0.0,
            streams: BTreeMap::new(),
            stream_order: Vec::new(),
            stream_diagnostics: BTreeMap::new(),
            backfill_detail: false,
        }
    }

    /// The name to show: that of the file the clip is read from.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.interleaved_name.as_deref().unwrap_or(&self.name)
    }

    /// Demuxes the content that `reader` yields, replacing the results of an
    /// earlier scan, and adds what it counts to those of `playlists` that play the
    /// file. Without any playlist nothing is read.
    ///
    /// `reader` and `watcher` are called on the current thread. `watcher` gets the
    /// counts after every chunk of a full pass, but not those that the end of the
    /// file adds; a quick pass does not call it. `cancel` is polled before every
    /// chunk.
    ///
    /// # Errors
    ///
    /// [`BdError::Io`] when reading fails and [`BdError::ScanCancelled`] when
    /// `cancel` is set. Both leave the results of the chunks before in place.
    pub fn scan(
        &mut self,
        reader: &mut dyn Read,
        playlists: &mut [ScanPlaylist],
        pass: ScanPass,
        cancel: &AtomicBool,
        watcher: Option<&mut (dyn FnMut(MeasuredSnapshot) + '_)>,
    ) -> Result<(), BdError> {
        if playlists.is_empty() {
            return Ok(());
        }
        let mut watcher = match pass {
            ScanPass::Quick => None,
            ScanPass::Full => watcher,
        };
        let chunk_size = pass.chunk_size();
        let demuxer = Demuxer::new(self, playlists, pass);
        let result =
            threaded::scan_threaded(demuxer, reader, chunk_size, cancel, watcher.as_deref_mut());
        result.unwrap_or_else(|_| {
            let demuxer = Demuxer::new(self, playlists, pass);
            threaded::scan_sequential(demuxer, reader, chunk_size, cancel, watcher)
        })
    }
}

/// The state of a scan between two chunks.
struct Demuxer<'a> {
    file: &'a mut TsStreamFile,
    /// The playlists that play the file.
    playlists: Vec<&'a mut ScanPlaylist>,
    pass: ScanPass,
    packets: PacketWalk,
    tables: ProgramTables,
    states: BTreeMap<u16, PidState>,
    /// Earliest and latest decoding time of the video streams, in ticks.
    decode_times: Option<(i64, i64)>,
    /// The units that were handed to the codec scanners.
    #[cfg(test)]
    units: Vec<testing::Unit>,
}

impl<'a> Demuxer<'a> {
    fn new(file: &'a mut TsStreamFile, playlists: &'a mut [ScanPlaylist], pass: ScanPass) -> Self {
        file.size = 0;
        file.length = 0.0;
        file.streams.clear();
        file.stream_order.clear();
        file.stream_diagnostics.clear();
        Self {
            playlists: playlists
                .iter_mut()
                .filter(|playlist| playlist.plays(&file.name))
                .collect(),
            file,
            pass,
            packets: PacketWalk::new(),
            tables: ProgramTables::new(),
            states: BTreeMap::new(),
            decode_times: None,
            #[cfg(test)]
            units: Vec::new(),
        }
    }

    /// Reads the next chunk of the file. Returns whether the quick pass is done;
    /// the rest of the chunk is not read then.
    fn parse(&mut self, chunk: &[u8]) -> bool {
        let mut rest = chunk;
        while let Some(event) = self.packets.next(&mut rest) {
            let is_done = match event {
                PacketEvent::Packet => {
                    self.state().window_packets += 1;
                    false
                }
                PacketEvent::UnitStart => self.start_unit(),
                PacketEvent::Payload(payload) => self.read_payload(payload),
            };
            if is_done {
                return true;
            }
        }
        self.file.size += chunk.len() as u64;
        if self.file.backfill_detail {
            for playlist in &mut self.playlists {
                metadata::backfill_playlist_detail(playlist, &self.file.streams);
            }
            // A stream that has just turned out to be of variable rate would
            // otherwise have none until the next window.
            rates::apply_variable_rates(&mut self.playlists);
        }
        false
    }

    /// The state of the current packet's PID.
    fn state(&mut self) -> &mut PidState {
        self.states.entry(self.packets.pid).or_default()
    }

    fn start_unit(&mut self) -> bool {
        let pid = self.packets.pid;
        if self.tables.has(pid) {
            self.tables.start_unit(pid);
            return false;
        }
        std::mem::take(&mut self.state().in_unit) && self.finish_unit(pid)
    }

    fn read_payload(&mut self, mut payload: &[u8]) -> bool {
        let pid = self.packets.pid;
        if self.tables.has(pid) {
            let (file, states, pass) = (&mut *self.file, &mut self.states, self.pass);
            self.tables.read(pid, payload, |coding_type, pid| {
                register_stream(file, states, pass, coding_type, pid);
            });
            return false;
        }
        loop {
            let state = self.states.entry(pid).or_default();
            if state.kind == StreamKind::Unknown || self.packets.is_scrambled {
                self.packets.payload_skipped();
                return false;
            }
            match state.read(&mut payload, &mut self.packets.adaptation_seen) {
                Some(PesEvent::UnitComplete) => {
                    if self.finish_unit(pid) {
                        return true;
                    }
                }
                Some(PesEvent::VideoTime {
                    time,
                    interval,
                    decode_time,
                }) => {
                    self.close_windows(pid, time, interval);
                    self.extend_length(decode_time);
                }
                None => return false,
            }
        }
    }

    fn extend_length(&mut self, decode_time: i64) {
        let (first, last) = self.decode_times.unwrap_or((decode_time, decode_time));
        let (first, last) = (first.min(decode_time), last.max(decode_time));
        self.decode_times = Some((first, last));
        self.file.length = seconds(last - first);
    }

    /// Closes the last window of every video stream, at the end of the file.
    fn finish(&mut self) {
        let video_pids: Vec<u16> = self
            .file
            .streams
            .iter()
            .filter(|(_, stream)| stream.base().is_video_stream())
            .map(|(&pid, _)| pid)
            .collect();
        let mut time = 0;
        let mut interval = 0;
        for pid in video_pids {
            if let Some(state) = self.states.get(&pid)
                && state.latest_pts > time
            {
                time = state.latest_pts;
                interval = time - state.previous_time;
            }
            self.close_windows(pid, time, interval);
        }
    }

    fn snapshot(&self) -> MeasuredSnapshot {
        measured::snapshot(
            &self.file.name,
            self.playlists.iter().map(|playlist| &**playlist),
        )
    }
}

/// Adds the stream of a map table entry, unless its PID is known already. For an
/// unknown coding type only the list of frames is created.
fn register_stream(
    file: &mut TsStreamFile,
    states: &mut BTreeMap<u16, PidState>,
    pass: ScanPass,
    coding_type: u8,
    pid: u16,
) {
    if file.streams.contains_key(&pid) {
        return;
    }
    file.stream_diagnostics.entry(pid).or_default();
    let stream_type = TsStreamType::from_u8(coding_type);
    let Some(mut stream) = stream_type.default_stream() else {
        return;
    };
    let state = states.entry(pid).or_default();
    state.kind = stream_type.kind();
    state.is_initialized = stream.base().is_initialized;
    let base = stream.base_mut();
    base.pid = Pid::new(pid);
    base.stream_type = stream_type;
    base.descriptors = Some(Vec::new());
    if base.is_graphics_stream() {
        // Only the full pass scans graphics, so a quick one must not wait for them.
        base.is_initialized = pass == ScanPass::Quick;
    }
    file.stream_order.push(pid);
    file.streams.insert(pid, stream);
}

/// Size in bytes of `packets` source packets: 188 bytes each, behind a 4-byte
/// arrival timestamp.
pub(crate) const fn packet_size(packets: u64) -> u64 {
    packets.wrapping_mul(192)
}

/// A byte count for rate arithmetic; exact below 2^53.
pub(crate) const fn bytes_to_f64(bytes: u64) -> f64 {
    bytes as f64
}

/// Rounds a rate to an integer, ties to even. Values out of range saturate and
/// NaN gives 0.
pub(crate) const fn round_long(value: f64) -> i64 {
    value.round_ties_even() as i64
}

/// Ticks of the 90 kHz clock as seconds.
const fn seconds(ticks: i64) -> f64 {
    ticks as f64 / 90_000.0
}

#[cfg(test)]
pub(crate) mod packets;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
