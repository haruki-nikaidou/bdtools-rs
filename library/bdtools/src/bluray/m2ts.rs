//! Reading of stream files with a repair that keeps FFmpeg from taking sound files for damaged.

use std::io::{self, Read, Seek, SeekFrom};

use bdinfo::vfs::ReadSeek;

/// A time stamp of 4 bytes and a transport packet.
const PACKET_LEN: usize = 192;
/// Where the header of the transport packet lies.
const HEADER: usize = 4;
const HEADER_LEN: usize = 4;
const SYNC_BYTE: u8 = 0x47;
/// The number of PIDs.
const PIDS: usize = 1 << 13;

/// Repairs the continuity counters of packets without a payload.
///
/// The counter of a PID goes up with every payload, and a packet without one repeats it. Some
/// authoring programs write the counter of the next payload there. FFmpeg then marks the picture
/// as corrupt, as if a packet were lost, although nothing is missing.
pub(super) struct StreamFile {
    file: Box<dyn ReadSeek + Send>,
    /// Whether the file has packets of [`PACKET_LEN`] bytes.
    has_packets: bool,
    /// Where the next byte lies in its packet.
    phase: usize,
    header: [u8; HEADER_LEN],
    /// How many bytes at the start of `header` belong to the current packet.
    header_len: usize,
    /// The counter of the last payload by PID.
    counters: Vec<Option<u8>>,
}

impl StreamFile {
    pub(super) fn new(mut file: Box<dyn ReadSeek + Send>) -> io::Result<Self> {
        let mut start = Vec::with_capacity(2 * PACKET_LEN);
        file.by_ref()
            .take(2 * PACKET_LEN as u64)
            .read_to_end(&mut start)?;
        file.rewind()?;
        let mut sync_bytes = start.iter().skip(HEADER).step_by(PACKET_LEN);
        Ok(Self {
            file,
            has_packets: !start.is_empty() && sync_bytes.all(|&byte| byte == SYNC_BYTE),
            phase: 0,
            header: [0; HEADER_LEN],
            header_len: 0,
            counters: vec![None; PIDS],
        })
    }

    /// Repairs the bytes that were read last.
    fn repair(&mut self, data: &mut [u8]) {
        let mut packet = data;
        while !packet.is_empty() {
            let len = packet.len().min(PACKET_LEN - self.phase);
            let (part, rest) = packet.split_at_mut(len);
            for (place, byte) in (self.phase..).zip(part).take(HEADER + HEADER_LEN) {
                self.repair_byte(place, byte);
            }
            self.phase = (self.phase + len) % PACKET_LEN;
            packet = rest;
        }
    }

    /// Takes a byte that lies at `place` in its packet.
    fn repair_byte(&mut self, place: usize, byte: &mut u8) {
        let Some(place) = place
            .checked_sub(HEADER)
            .filter(|&place| place < HEADER_LEN)
        else {
            return;
        };
        // Reading can begin in the middle of a header.
        if place == 0 {
            self.header_len = 0;
        } else if place != self.header_len {
            return;
        }
        self.header[place] = *byte;
        self.header_len = place + 1;
        let [SYNC_BYTE, high, low, control] = self.header else {
            return;
        };
        if self.header_len < HEADER_LEN {
            return;
        }
        let pid = usize::from(u16::from_be_bytes([high & 0x1F, low]));
        let has_payload = control & 0x10 != 0;
        if has_payload {
            self.counters[pid] = Some(control & 0x0F);
        } else if let Some(counter) = self.counters[pid] {
            *byte = control & 0xF0 | counter;
        }
    }
}

impl Read for StreamFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.file.read(buf)?;
        if self.has_packets {
            self.repair(&mut buf[..len]);
        }
        Ok(len)
    }
}

impl Seek for StreamFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = self.file.seek(to)?;
        self.phase = (pos % PACKET_LEN as u64) as usize;
        self.header_len = 0;
        self.counters.fill(None);
        Ok(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// The adaptation field control: with a payload, with both, and without a payload.
    const PAYLOAD: u8 = 1;
    const BOTH: u8 = 3;
    const NO_PAYLOAD: u8 = 2;

    fn packet(pid: u16, control: u8, counter: u8) -> Vec<u8> {
        let [high, low] = pid.to_be_bytes();
        let mut packet = vec![0, 0, 0, 0, SYNC_BYTE, high, low, control << 4 | counter];
        // Looks like headers.
        packet.resize(PACKET_LEN, SYNC_BYTE);
        packet
    }

    fn file(data: Vec<u8>) -> StreamFile {
        StreamFile::new(Box::new(Cursor::new(data))).unwrap()
    }

    /// Reads with buffers of `size` bytes and returns the counters.
    fn counters(file: &mut StreamFile, size: usize) -> Vec<u8> {
        let mut data = Vec::new();
        let mut buffer = vec![0; size];
        loop {
            match file.read(&mut buffer).unwrap() {
                0 => break,
                len => data.extend_from_slice(&buffer[..len]),
            }
        }
        let headers = data.iter().skip(HEADER + 3).step_by(PACKET_LEN);
        headers.map(|byte| byte & 0x0F).collect()
    }

    #[test]
    fn packets_without_a_payload_repeat_the_counter() {
        let data = [
            packet(0x1100, NO_PAYLOAD, 5),
            packet(0x1011, PAYLOAD, 14),
            packet(0x1011, NO_PAYLOAD, 15),
            packet(0x1100, BOTH, 3),
            packet(0x1011, BOTH, 15),
            packet(0x1011, NO_PAYLOAD, 0),
            packet(0x1100, NO_PAYLOAD, 3),
            // A real gap stays.
            packet(0x1011, PAYLOAD, 2),
        ]
        .concat();
        let expected = [5, 14, 14, 3, 15, 15, 3, 2];
        for size in [1, 5, 7, 191, 192, 193, 4096] {
            let mut file = file(data.clone());
            assert_eq!(counters(&mut file, size), expected, "{size}");
            // Nothing is known after seeking.
            file.seek(SeekFrom::Start(2 * PACKET_LEN as u64)).unwrap();
            assert_eq!(counters(&mut file, size), [15, 3, 15, 15, 3, 2], "{size}");
        }
    }

    #[test]
    fn other_data_is_not_changed() {
        let mut data = packet(0x1011, PAYLOAD, 14);
        data.extend(packet(0x1011, NO_PAYLOAD, 15));
        data[PACKET_LEN + HEADER] = 0;
        assert_eq!(counters(&mut file(data), 4096), [14, 15]);
        assert!(!file(Vec::new()).has_packets);
    }
}
