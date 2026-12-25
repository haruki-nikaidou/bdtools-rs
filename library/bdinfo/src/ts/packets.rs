//! Builders of synthetic stream files for tests.

/// PID of the map table in [`tables`].
pub(crate) const PMT_PID: u16 = 0x0100;

/// A source packet of `pid`. `adaptation_control` is 1 for payload only, 2 for an
/// adaptation field only, 3 for both. `payload` starts behind the header and is
/// padded with 0xFF.
pub(crate) fn packet_raw(
    pid: u16,
    starts_unit: bool,
    adaptation_control: u8,
    payload: &[u8],
) -> Vec<u8> {
    let [high, low] = pid.to_be_bytes();
    let unit_start = if starts_unit { 0x40 } else { 0 };
    let mut packet = vec![0, 0, 0, 0, 0x47];
    packet.extend_from_slice(&[unit_start | high & 0x1F, low, adaptation_control << 4]);
    packet.extend_from_slice(payload);
    assert!(packet.len() <= 192);
    packet.resize(192, 0xFF);
    packet
}

/// A source packet with payload only.
pub(crate) fn packet(pid: u16, starts_unit: bool, payload: &[u8]) -> Vec<u8> {
    packet_raw(pid, starts_unit, 1, payload)
}

/// `payload` in as many packets of `pid` as it takes.
pub(crate) fn unit(pid: u16, payload: &[u8]) -> Vec<u8> {
    let mut packets = Vec::new();
    for (index, part) in payload.chunks(184).enumerate() {
        packets.extend(packet(pid, index == 0, part));
    }
    packets
}

/// Encodes a 33-bit time, with `prefix` in the upper half of the first byte.
fn encode_time(prefix: u8, time: u64) -> [u8; 5] {
    [
        prefix << 4 | 1 | (time >> 29) as u8 & 0x0E,
        (time >> 22) as u8,
        1 | (time >> 14) as u8 & 0xFE,
        (time >> 7) as u8,
        1 | (time << 1) as u8 & 0xFE,
    ]
}

/// A payload unit whose header has the time fields `times` and `stuffing` more
/// bytes. `length` replaces the unit's length.
fn pes(stream_id: u8, times: &[u8], stuffing: usize, data: &[u8], length: Option<u16>) -> Vec<u8> {
    let flags = match times.len() {
        0 => 0x00,
        5 => 0x80,
        _ => 0xC0,
    };
    let header_length = times.len() + stuffing;
    let length = length
        .unwrap_or_else(|| u16::try_from(3 + header_length + data.len()).unwrap())
        .to_be_bytes();
    let mut unit = vec![0, 0, 1, stream_id, length[0], length[1], 0x80, flags];
    unit.push(u8::try_from(header_length).unwrap());
    unit.extend_from_slice(times);
    unit.resize(unit.len() + stuffing, 0xFF);
    unit.extend_from_slice(data);
    unit
}

/// A unit without times.
pub(crate) fn pes_none(stream_id: u8, stuffing: usize, data: &[u8]) -> Vec<u8> {
    pes(stream_id, &[], stuffing, data, None)
}

/// A unit with a presentation time.
pub(crate) fn pes_pts(stream_id: u8, pts: u64, data: &[u8]) -> Vec<u8> {
    pes_pts_padded(stream_id, pts, 0, data)
}

/// A unit with a presentation time and stuffing in its header.
pub(crate) fn pes_pts_padded(stream_id: u8, pts: u64, stuffing: usize, data: &[u8]) -> Vec<u8> {
    pes(stream_id, &encode_time(2, pts), stuffing, data, None)
}

/// A unit with a presentation time that announces `length` bytes; 0 stands for an
/// open end.
pub(crate) fn pes_with_length(stream_id: u8, pts: u64, data: &[u8], length: u16) -> Vec<u8> {
    pes(stream_id, &encode_time(2, pts), 0, data, Some(length))
}

/// A unit with a presentation and a decoding time.
pub(crate) fn pes_dts(stream_id: u8, pts: u64, dts: u64, data: &[u8]) -> Vec<u8> {
    pes_dts_padded(stream_id, pts, dts, 0, data)
}

/// A unit with both times and stuffing in its header.
pub(crate) fn pes_dts_padded(
    stream_id: u8,
    pts: u64,
    dts: u64,
    stuffing: usize,
    data: &[u8],
) -> Vec<u8> {
    let times = [encode_time(3, pts), encode_time(2, dts)].concat();
    pes(stream_id, &times, stuffing, data, None)
}

/// A section behind `pointer` bytes to skip. `header` follows the length field.
fn section(pointer: usize, table_id: u8, length: usize, header: &[u8], entries: &[u8]) -> Vec<u8> {
    let length = u16::try_from(length).unwrap().to_be_bytes();
    let mut section = vec![0xFF; pointer + 1];
    section[0] = u8::try_from(pointer).unwrap();
    section.extend_from_slice(&[table_id, 0xB0 | length[0], length[1]]);
    section.extend_from_slice(header);
    section.extend_from_slice(entries);
    section.extend_from_slice(&[0; 4]); // checksum
    section
}

/// A section of an association table with `programs` of (program number, map table
/// PID). The section numbers are those of this section and of the last one.
pub(crate) fn pat_section(numbers: [u8; 2], programs: &[(u16, u16)]) -> Vec<u8> {
    let mut entries = Vec::new();
    for &(number, pid) in programs {
        entries.extend_from_slice(&number.to_be_bytes());
        entries.extend_from_slice(&(0xE000 | pid).to_be_bytes());
    }
    let header = [0x00, 0x01, 0xC1, numbers[0], numbers[1]];
    section(0, 0x00, 9 + entries.len(), &header, &entries)
}

/// An association table with program 1 on `pmt_pid`.
pub(crate) fn pat_payload(pmt_pid: u16) -> Vec<u8> {
    pat_section([0, 0], &[(1, pmt_pid)])
}

/// A map table section.
pub(crate) struct PmtSection<'a> {
    pub(crate) pointer: usize,
    pub(crate) table_id: u8,
    /// Number of this section and of the last one.
    pub(crate) numbers: [u8; 2],
    pub(crate) program_info: &'a [u8],
    /// Replaces the length of the section.
    pub(crate) length: Option<usize>,
}

impl Default for PmtSection<'_> {
    fn default() -> Self {
        Self {
            pointer: 0,
            table_id: 0x02,
            numbers: [0, 0],
            program_info: &[],
            length: None,
        }
    }
}

impl PmtSection<'_> {
    /// Lists `streams` of (coding type, PID, descriptors).
    pub(crate) fn build_with_descriptors(&self, streams: &[(u8, u16, &[u8])]) -> Vec<u8> {
        let mut entries = self.program_info.to_vec();
        for &(coding_type, pid, descriptors) in streams {
            entries.push(coding_type);
            entries.extend_from_slice(&(0xE000 | pid).to_be_bytes());
            let length = u16::try_from(descriptors.len()).unwrap();
            entries.extend_from_slice(&(0xF000 | length).to_be_bytes());
            entries.extend_from_slice(descriptors);
        }
        let mut header = vec![
            0x00,
            0x01,
            0xC1,
            self.numbers[0],
            self.numbers[1],
            0xE0,
            0x00,
        ];
        let info_length = u16::try_from(self.program_info.len()).unwrap();
        header.extend_from_slice(&(0xF000 | info_length).to_be_bytes());
        let length = self.length.unwrap_or(13 + entries.len());
        section(self.pointer, self.table_id, length, &header, &entries)
    }

    /// Lists `streams` of (coding type, PID).
    pub(crate) fn build(&self, streams: &[(u8, u16)]) -> Vec<u8> {
        let streams: Vec<(u8, u16, &[u8])> = streams
            .iter()
            .map(|&(coding_type, pid)| (coding_type, pid, [].as_slice()))
            .collect();
        self.build_with_descriptors(&streams)
    }
}

/// A map table with `streams` of (coding type, PID).
pub(crate) fn pmt_payload(streams: &[(u8, u16)]) -> Vec<u8> {
    PmtSection::default().build(streams)
}

/// The start of a file: both tables, listing `streams` of (coding type, PID).
pub(crate) fn tables(streams: &[(u8, u16)]) -> Vec<u8> {
    let mut packets = unit(0, &pat_payload(PMT_PID));
    packets.extend(unit(PMT_PID, &pmt_payload(streams)));
    packets
}
