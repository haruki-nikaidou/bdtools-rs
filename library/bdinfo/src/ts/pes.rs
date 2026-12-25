//! Packetized elementary streams: assembles the payload units of each PID, reads
//! their timestamps and hands every complete unit to the codec scanner.

use crate::bits::BitBuffer;
use crate::codec;
use crate::stream::{StreamKind, TsStream, TsStreamType};

use super::{Demuxer, ScanPass, bytes_to_f64, round_long, seconds};

/// Where the reading of a payload unit stops for something to be done first.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PesEvent {
    /// The unit has all the bytes its header announced.
    UnitComplete,
    /// The header of a video unit gave a time. The first unit of a PID does not
    /// have this event.
    VideoTime {
        /// Decoding time, or presentation time in a unit that has only that.
        time: i64,
        /// Ticks since the time of the previous unit.
        interval: i64,
        /// The last decoding time read, which can be from an earlier unit.
        decode_time: i64,
    },
}

/// What is kept for a PID. Times are ticks of the 90 kHz clock.
///
/// The counters of the header run down one after the other, in the order in which
/// they are declared. A damaged header may leave several of them set.
#[derive(Default)]
pub(super) struct PidState {
    /// `Unknown` until the map table lists the PID.
    pub(super) kind: StreamKind,
    /// Whether the codec scanner has read all it needs of the stream.
    pub(super) is_initialized: bool,
    /// Transport packets since the last bit rate window was closed.
    pub(super) window_packets: u64,
    /// Payload bytes since the last bit rate window was closed.
    pub(super) window_bytes: u64,
    /// The unit that is being assembled.
    pub(super) buffer: BitBuffer,
    /// Kind of frame that the codec scanner saw in the last complete unit.
    pub(super) tag: Option<String>,
    /// The reader is behind the header of a unit.
    pub(super) in_unit: bool,

    /// The last four bytes read, for the start code.
    recent: u32,
    /// Bytes to read of the unit's length field.
    length_left: u8,
    /// Bytes to read of the two flag bytes and the header length.
    flags_left: u8,
    flags: u8,
    /// Bytes to read of a presentation time that stands alone.
    pts_left: u8,
    /// Bytes to read of a presentation time followed by a decoding time.
    dts_left: u8,
    /// Bytes to the end of the header.
    header_left: u8,

    /// Bytes to the end of the unit; negative when the header was longer than the
    /// unit. Wraps.
    unit_left: i32,
    /// The unit has no length. It ends where the next one starts, unless a packet
    /// with an adaptation field comes first.
    is_unbounded: bool,

    pts: i64,
    dts: i64,
    /// Whether an earlier unit had a time.
    has_time: bool,
    /// Decoding time of the last unit, or its presentation time.
    pub(super) previous_time: i64,
    /// Latest presentation time.
    pub(super) latest_pts: i64,
    /// Ticks between the last two presentation times that advanced; 0 before.
    pub(super) pts_interval: i64,
}

impl PidState {
    /// Reads `payload` up to the next event, taking the bytes from its front;
    /// `None` when it is used up. For `adaptation_seen` see
    /// [`PacketWalk::adaptation_seen`](super::packet::PacketWalk::adaptation_seen).
    pub(super) fn read(
        &mut self,
        payload: &mut &[u8],
        adaptation_seen: &mut bool,
    ) -> Option<PesEvent> {
        while let Some((&byte, rest)) = payload.split_first() {
            // Of the unit's content, only the first byte of every run gets here.
            self.recent = self.recent << 8 | u32::from(byte);
            if self.in_unit {
                *payload = self.collect(payload, adaptation_seen);
                if self.unit_left == 0 {
                    self.in_unit = false;
                    return Some(PesEvent::UnitComplete);
                }
            } else {
                *payload = rest;
                let event = self.read_header(byte, adaptation_seen);
                if event.is_some() {
                    return event;
                }
            }
        }
        None
    }

    /// Adds the front of `payload` to the unit and returns what is behind it.
    fn collect<'p>(&mut self, payload: &'p [u8], adaptation_seen: &mut bool) -> &'p [u8] {
        let length = match usize::try_from(self.unit_left) {
            Ok(left) if left > 0 && !self.is_unbounded => left.min(payload.len()),
            _ => payload.len(),
        };
        // An initialized audio stream has nothing more to tell.
        if self.is_initialized && !matches!(self.kind, StreamKind::Video | StreamKind::Graphics) {
            self.buffer.add_transfer_length(length);
        } else {
            self.buffer.add(payload, 0, length);
        }
        self.window_bytes += length as u64;
        self.unit_left = self.unit_left.wrapping_sub(length as i32);
        if self.is_unbounded && *adaptation_seen {
            *adaptation_seen = false;
            self.is_unbounded = false;
        }
        &payload[length..]
    }

    /// Reads a byte outside a unit's content.
    fn read_header(&mut self, byte: u8, adaptation_seen: &mut bool) -> Option<PesEvent> {
        if is_start_code(self.kind, self.recent) {
            self.length_left = 2;
        } else if self.length_left > 0 {
            self.length_left -= 1;
            if self.length_left == 0 {
                self.unit_left = (self.recent & 0xFFFF) as i32;
                if self.unit_left == 0 {
                    *adaptation_seen = false;
                    self.is_unbounded = true;
                }
                self.flags_left = 3;
            }
        } else if self.flags_left > 0 {
            self.flags_left -= 1;
            self.unit_left = self.unit_left.wrapping_sub(1);
            match self.flags_left {
                1 => self.flags = byte,
                0 => {
                    match self.flags >> 6 {
                        0b10 => self.pts_left = 5,
                        0b11 => self.dts_left = 10,
                        _ => {}
                    }
                    self.header_left = byte;
                    self.in_unit = self.header_left == 0;
                }
                _ => {}
            }
        } else if self.pts_left > 0 {
            self.pts_left -= 1;
            self.count_header_byte();
            add_time_byte(&mut self.pts, 4 - self.pts_left, byte);
            if self.pts_left == 0 {
                // A time that goes back neither gives an interval nor becomes the
                // start of the next one.
                if self.pts > self.latest_pts {
                    if self.latest_pts > 0 {
                        self.pts_interval = self.pts - self.latest_pts;
                    }
                    self.latest_pts = self.pts;
                }
                return self.finish_times(self.pts);
            }
        } else if self.dts_left > 0 {
            self.dts_left -= 1;
            self.count_header_byte();
            match self.dts_left {
                5.. => add_time_byte(&mut self.pts, 9 - self.dts_left, byte),
                _ => add_time_byte(&mut self.dts, 4 - self.dts_left, byte),
            }
            match self.dts_left {
                5 => self.latest_pts = self.latest_pts.max(self.pts),
                0 => return self.finish_times(self.dts),
                _ => {}
            }
        } else if self.header_left > 0 {
            self.count_header_byte();
            self.in_unit = self.header_left == 0;
        }
        None
    }

    fn count_header_byte(&mut self) {
        self.unit_left = self.unit_left.wrapping_sub(1);
        self.header_left = self.header_left.wrapping_sub(1);
    }

    /// Takes `time` as the unit's and enters its content if the header ends here.
    fn finish_times(&mut self, time: i64) -> Option<PesEvent> {
        let event = PesEvent::VideoTime {
            time,
            interval: time - self.previous_time,
            decode_time: self.dts,
        };
        let is_event = self.has_time && self.kind == StreamKind::Video;
        self.previous_time = time;
        self.has_time = true;
        self.in_unit = self.header_left == 0;
        is_event.then_some(event)
    }
}

/// Whether `recent` is the start code prefix with a stream id that streams of
/// `kind` have.
const fn is_start_code(kind: StreamKind, recent: u32) -> bool {
    if recent >> 8 != 0x00_0001 {
        return false;
    }
    let stream_id = recent & 0xFF;
    match kind {
        StreamKind::Video => matches!(stream_id, 0xE0..=0xEF | 0xFD),
        StreamKind::Audio => matches!(stream_id, 0xBD | 0xC0..=0xDF | 0xFA | 0xFD),
        _ => matches!(stream_id, 0xBD | 0xE0..=0xEF | 0xFA | 0xFD),
    }
}

/// Adds the byte at `index` of an encoded timestamp to `time`, starting over at
/// index 0. The 33 bits are spread over 5 bytes with marker bits between them.
fn add_time_byte(time: &mut i64, index: u8, byte: u8) {
    let bits = i64::from(byte);
    match index {
        0 => *time = (bits & 0x0E) << 29,
        1 => *time += bits << 22,
        2 => *time += (bits & 0xFE) << 14,
        3 => *time += bits << 7,
        _ => *time += (bits & 0xFE) >> 1,
    }
}

impl Demuxer<'_> {
    /// Hands the assembled unit of `pid` to the codec scanner. Returns whether the
    /// quick pass is done; the full pass never is.
    pub(super) fn finish_unit(&mut self, pid: u16) -> bool {
        let (Some(state), Some(stream)) =
            (self.states.get_mut(&pid), self.file.streams.get_mut(&pid))
        else {
            return false;
        };
        let bit_rate = if state.kind == StreamKind::Audio && state.pts_interval > 0 {
            round_long(
                bytes_to_f64(state.buffer.transfer_length() as u64) * 8.0
                    / seconds(state.pts_interval),
            )
        } else {
            0
        };
        #[cfg(test)]
        self.units.push(super::testing::Unit {
            pid,
            stored: state.buffer.length(),
            transferred: state.buffer.transfer_length(),
            bit_rate,
        });
        state.tag = None;
        state.buffer.begin_read();
        codec::scan_access_unit(
            stream,
            &mut state.buffer,
            bit_rate,
            self.pass == ScanPass::Full,
            &mut state.tag,
        );
        state.is_initialized = stream.base().is_initialized;
        state.buffer.reset();
        match self.pass {
            ScanPass::Quick => self.is_file_described(),
            ScanPass::Full => false,
        }
    }

    /// Whether the codec scanners know all streams. A dependent 3D view without
    /// its base view does not count, because the base view must still appear.
    fn is_file_described(&self) -> bool {
        let has = |stream_type| {
            let mut streams = self.file.streams.values();
            streams.any(|stream: &TsStream| stream.stream_type() == stream_type)
        };
        self.file
            .streams
            .values()
            .all(|stream| stream.base().is_initialized)
            && (has(TsStreamType::AvcVideo) || !has(TsStreamType::MvcVideo))
    }
}

#[cfg(test)]
mod tests;
