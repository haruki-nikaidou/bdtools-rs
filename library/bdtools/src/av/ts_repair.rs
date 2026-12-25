//! A repair of MPEG transport streams that keeps FFmpeg from taking sound files for damaged.

use std::io::{self, Read, Seek, SeekFrom};

use bdinfo::vfs::ReadSeek;

const SYNC_BYTE: u8 = 0x47;
const HEADER_LEN: usize = 4;
/// The number of PIDs.
const PIDS: usize = 1 << 13;
/// How many packets must be there, and how many are looked at, to recognize a transport stream.
const MIN_PACKETS: usize = 4;
const MAX_PACKETS: usize = 8;

/// How the packets of a transport stream lie in a file that starts with one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// 188 bytes, as in `.ts` files.
    Plain,
    /// With a time stamp of 4 bytes in front of each packet, as in `.m2ts` files.
    Timestamped,
}

impl Layout {
    /// Recognizes a file by its content, whatever its name is, and goes back to its start.
    /// `None` when it is not a transport stream.
    pub fn of(file: &mut (impl Read + Seek)) -> io::Result<Option<Self>> {
        file.rewind()?;
        let mut start = Vec::new();
        file.by_ref()
            .take((MAX_PACKETS * Self::Timestamped.packet_len()) as u64)
            .read_to_end(&mut start)?;
        file.rewind()?;
        let layouts = [Self::Plain, Self::Timestamped];
        Ok(layouts.into_iter().find(|layout| layout.fits(&start)))
    }

    fn fits(self, start: &[u8]) -> bool {
        let sync_bytes = start.iter().skip(self.header()).step_by(self.packet_len());
        sync_bytes.clone().count() >= MIN_PACKETS && sync_bytes.clone().all(|&b| b == SYNC_BYTE)
    }

    const fn packet_len(self) -> usize {
        self.header() + 188
    }

    /// Where the header lies in a packet.
    const fn header(self) -> usize {
        match self {
            Self::Plain => 0,
            Self::Timestamped => 4,
        }
    }
}

/// A transport stream with repaired continuity counters in the packets without a payload.
///
/// The counter of a PID goes up with every payload, and a packet without one repeats it. Some
/// authoring programs write the counter of the next payload there. FFmpeg then marks the picture
/// as corrupt, as if a packet were lost, although nothing is missing. Only this case is changed,
/// so that real gaps are still found.
pub struct RepairedStream {
    file: Box<dyn ReadSeek + Send>,
    layout: Layout,
    /// Where the next byte lies in its packet.
    phase: usize,
    header: [u8; HEADER_LEN],
    /// How many bytes at the start of `header` belong to the current packet.
    header_len: usize,
    /// The counter of the last payload by PID.
    counters: Vec<Option<u8>>,
}

impl RepairedStream {
    /// `file` must be at its start.
    pub fn new(file: Box<dyn ReadSeek + Send>, layout: Layout) -> Self {
        Self {
            file,
            layout,
            phase: 0,
            header: [0; HEADER_LEN],
            header_len: 0,
            counters: vec![None; PIDS],
        }
    }

    /// Repairs the bytes that were read last.
    fn repair(&mut self, data: &mut [u8]) {
        let packet_len = self.layout.packet_len();
        let mut packet = data;
        while !packet.is_empty() {
            let len = packet.len().min(packet_len - self.phase);
            let (part, rest) = packet.split_at_mut(len);
            let header_end = self.layout.header() + HEADER_LEN;
            for (place, byte) in (self.phase..header_end).zip(part) {
                self.repair_byte(place, byte);
            }
            self.phase = (self.phase + len) % packet_len;
            packet = rest;
        }
    }

    /// Takes a byte that lies at `place` in its packet, not behind the header.
    fn repair_byte(&mut self, place: usize, byte: &mut u8) {
        let Some(place) = place.checked_sub(self.layout.header()) else {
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
        let counter = control & 0x0F;
        let last = &mut self.counters[pid];
        match control >> 4 & 3 {
            // A payload, alone or behind an adaptation field.
            1 | 3 => *last = Some(counter),
            // Only an adaptation field.
            2 => {
                if let Some(last) = *last
                    && counter == (last + 1) & 0x0F
                {
                    *byte = control & 0xF0 | last;
                }
            }
            _ => {}
        }
    }
}

impl Read for RepairedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.file.read(buf)?;
        self.repair(&mut buf[..len]);
        Ok(len)
    }
}

impl Seek for RepairedStream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = self.file.seek(to)?;
        self.phase = (pos % self.layout.packet_len() as u64) as usize;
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
    const LAYOUTS: [Layout; 2] = [Layout::Plain, Layout::Timestamped];

    /// The packets (PID, adaptation field control, counter).
    fn stream(layout: Layout, packets: &[(u16, u8, u8)]) -> Vec<u8> {
        let mut data = Vec::new();
        for (i, (pid, control, counter)) in packets.iter().enumerate() {
            let [high, low] = pid.to_be_bytes();
            data.resize(data.len() + layout.header(), 0);
            data.extend([SYNC_BYTE, high, low, control << 4 | counter]);
            // Looks like headers.
            data.resize((i + 1) * layout.packet_len(), SYNC_BYTE);
        }
        data
    }

    fn repaired(layout: Layout, data: &[u8]) -> RepairedStream {
        RepairedStream::new(Box::new(Cursor::new(data.to_vec())), layout)
    }

    /// Reads to the end with buffers of `size` bytes.
    fn read(file: &mut RepairedStream, size: usize) -> Vec<u8> {
        let mut data = Vec::new();
        let mut buffer = vec![0; size];
        loop {
            match file.read(&mut buffer).unwrap() {
                0 => return data,
                len => data.extend_from_slice(&buffer[..len]),
            }
        }
    }

    #[test]
    fn packets_without_a_payload_repeat_the_counter() {
        for layout in LAYOUTS {
            let mut packets = [
                (0x1100, NO_PAYLOAD, 5),
                (0x1011, PAYLOAD, 14),
                (0x1011, NO_PAYLOAD, 15),
                (0x1100, BOTH, 3),
                (0x1011, BOTH, 15),
                (0x1011, NO_PAYLOAD, 0),
                (0x1011, NO_PAYLOAD, 0),
                (0x1100, NO_PAYLOAD, 3),
                (0x1011, PAYLOAD, 0),
            ];
            let data = stream(layout, &packets);
            // Nothing is known after seeking to the third packet.
            let start = 2 * layout.packet_len();
            packets[5].2 = 15;
            packets[6].2 = 15;
            let after_seeking = stream(layout, &packets);
            packets[2].2 = 14;
            let expected = stream(layout, &packets);
            for size in [1, 5, 7, 187, 188, 191, 192, 193, 4096] {
                let mut file = repaired(layout, &data);
                assert!(read(&mut file, size) == expected, "{layout:?}, {size}");
                file.seek(SeekFrom::Start(start as u64)).unwrap();
                assert!(read(&mut file, size) == after_seeking[start..], "{size}");
            }
        }
    }

    #[test]
    fn gaps_and_repeated_packets_are_not_changed() {
        let packets = [
            (0x1011, PAYLOAD, 1),
            // Repeated.
            (0x1011, PAYLOAD, 1),
            // 2 is missing.
            (0x1011, PAYLOAD, 3),
            // 4 and 5 are missing.
            (0x1011, NO_PAYLOAD, 5),
            (0x1011, PAYLOAD, 6),
            // Out of order.
            (0x1011, NO_PAYLOAD, 5),
            // Reserved.
            (0x1011, 0, 7),
        ];
        for layout in LAYOUTS {
            let data = stream(layout, &packets);
            assert!(read(&mut repaired(layout, &data), 4096) == data);
        }
    }

    #[test]
    fn other_data_is_not_changed() {
        let packets = [(0x1011, PAYLOAD, 14), (0x1011, NO_PAYLOAD, 15)];
        for layout in LAYOUTS {
            let mut data = stream(layout, &packets);
            data[layout.packet_len() + layout.header()] = 0;
            assert!(read(&mut repaired(layout, &data), 4096) == data);
        }
    }

    #[test]
    fn transport_streams_are_recognized_by_their_content() {
        let layout_of = |data: &[u8]| {
            let mut file = Cursor::new(data);
            file.set_position(3);
            let layout = Layout::of(&mut file).unwrap();
            assert_eq!(file.position(), 0);
            layout
        };
        for layout in LAYOUTS {
            let len = layout.packet_len();
            let mut data = stream(layout, &[(0x1011, PAYLOAD, 1); 10]);
            // Only the headers have sync bytes.
            for packet in data.chunks_mut(len) {
                packet[layout.header() + HEADER_LEN..].fill(0xFF);
            }
            assert_eq!(layout_of(&data), Some(layout));
            assert_eq!(layout_of(&data[..4 * len]), Some(layout));
            assert_eq!(layout_of(&data[..3 * len]), None);
            // Another byte where one of the first packets starts.
            let mut other = data.clone();
            other[5 * len + layout.header()] = 0;
            assert_eq!(layout_of(&other), None);
        }

        let start_of = |start: &[u8]| {
            let mut data = start.to_vec();
            data.resize(4096, 0);
            data
        };
        assert_eq!(layout_of(b""), None);
        assert_eq!(layout_of(&start_of(b"\0\0\0\x20ftypisom")), None);
        assert_eq!(layout_of(&start_of(b"\x1A\x45\xDF\xA3")), None);
        // Text that begins like a transport stream.
        let line = b"G\n00:00:01,000 --> 00:00:02,000\nGood morning, Gregory\n\n";
        assert_eq!(layout_of(&line.repeat(40)), None);
    }
}
