//! Program association and program map tables.
//!
//! The association table (PAT, on PID 0) names the PID of the map table (PMT),
//! which lists the elementary streams. Only program 1 is followed. Checksums are
//! not verified.

use std::collections::BTreeMap;

const PAT_PID: u16 = 0;

/// Bytes of a table that are kept. What a damaged table has beyond is dropped
/// and reads as zero.
const SECTION_CAPACITY: usize = 1024;

/// Longest section that is accepted.
const MAX_SECTION_LENGTH: u16 = 1021;

/// The checksum at the end of a section.
const CHECKSUM_LENGTH: usize = 4;

/// Assembles the sections of one table from payload bytes.
///
/// The counters run down one after the other, in the order in which they are
/// declared. A damaged section may leave several of them set.
struct SectionAssembler {
    table_id: u8,
    /// Size of the header behind the length field. It starts with table id
    /// extension (2 bytes), version, section number and last section number. The
    /// map table's goes on with PCR PID and program info length.
    header_length: u8,
    /// The body is being copied.
    is_copying: bool,
    /// The next byte is the pointer field.
    at_pointer: bool,
    pointer_left: u8,
    /// Bytes to read of table id and section length.
    prefix_left: u8,
    header_left: u8,
    /// Bytes to skip of the program info behind the header.
    program_info_left: u16,
    /// Bytes to the end of the section. Wraps in a section shorter than its
    /// header.
    section_left: u16,
    section_number: u8,
    last_section_number: u8,
    /// Bytes copied since section 0 started.
    copied: usize,
}

impl SectionAssembler {
    const fn new(table_id: u8, header_length: u8) -> Self {
        Self {
            table_id,
            header_length,
            is_copying: false,
            at_pointer: false,
            pointer_left: 0,
            prefix_left: 0,
            header_left: 0,
            program_info_left: 0,
            section_left: 0,
            section_number: 0,
            last_section_number: 0,
            copied: 0,
        }
    }

    /// Takes bytes from `payload`, copying section bodies into `table`, until the
    /// last section is complete or the payload is used up. Returns whether the
    /// table is complete.
    fn advance(&mut self, payload: &mut &[u8], table: &mut [u8]) -> bool {
        while let Some((&byte, rest)) = payload.split_first() {
            if self.is_copying {
                if self.copy_body(payload, table) {
                    return true;
                }
            } else {
                *payload = rest;
                self.read_header(byte);
            }
        }
        false
    }

    /// Copies up to the end of the section, which may already be reached.
    fn copy_body(&mut self, payload: &mut &[u8], table: &mut [u8]) -> bool {
        let length = payload.len().min(usize::from(self.section_left));
        let (body, rest) = payload.split_at(length);
        *payload = rest;
        if let Some(free) = table.get_mut(self.copied..) {
            let kept = body.len().min(free.len());
            free[..kept].copy_from_slice(&body[..kept]);
        }
        self.copied = self.copied.saturating_add(length);
        self.section_left -= length as u16;
        self.is_copying = self.section_left > 0;
        !self.is_copying && self.section_number == self.last_section_number
    }

    fn read_header(&mut self, byte: u8) {
        if self.at_pointer {
            self.at_pointer = false;
            self.pointer_left = byte;
            if byte == 0 {
                self.prefix_left = 3;
            }
        } else if self.pointer_left > 0 {
            self.pointer_left -= 1;
            if self.pointer_left == 0 {
                self.prefix_left = 3;
            }
        } else if self.prefix_left > 0 {
            self.prefix_left -= 1;
            match self.prefix_left {
                2 => {
                    if byte != self.table_id {
                        self.prefix_left = 0;
                    }
                }
                1 => self.section_left = u16::from(byte & 0x0F) << 8,
                _ => {
                    self.section_left |= u16::from(byte);
                    if self.section_left > MAX_SECTION_LENGTH {
                        self.section_left = 0;
                    } else {
                        self.header_left = self.header_length;
                    }
                }
            }
        } else if self.header_left > 0 {
            let position = self.header_length - self.header_left;
            self.header_left -= 1;
            self.section_left = self.section_left.wrapping_sub(1);
            match position {
                3 => {
                    self.section_number = byte;
                    if byte == 0 {
                        self.copied = 0;
                    }
                }
                4 => self.last_section_number = byte,
                7 => self.program_info_left = u16::from(byte & 0x0F) << 8,
                8 => self.program_info_left |= u16::from(byte),
                _ => {}
            }
            self.is_copying = self.header_left == 0 && self.program_info_left == 0;
        } else if self.program_info_left > 0 {
            self.program_info_left -= 1;
            self.section_left = self.section_left.wrapping_sub(1);
            self.is_copying = self.program_info_left == 0;
        }
    }

    /// Length of the assembled entries, without the checksum behind them.
    const fn entries_length(&self) -> usize {
        self.copied.saturating_sub(CHECKSUM_LENGTH)
    }
}

/// The tables of a file as far as they are read.
pub(super) struct ProgramTables {
    pat: SectionAssembler,
    pat_entries: Vec<u8>,
    pmt: SectionAssembler,
    /// Kept by PID, because a damaged file can name several.
    pmt_entries: BTreeMap<u16, Vec<u8>>,
    pmt_pid: Option<u16>,
}

impl ProgramTables {
    pub(super) fn new() -> Self {
        Self {
            pat: SectionAssembler::new(0x00, 5),
            pat_entries: vec![0; SECTION_CAPACITY],
            pmt: SectionAssembler::new(0x02, 9),
            pmt_entries: BTreeMap::new(),
            pmt_pid: None,
        }
    }

    /// Whether packets of `pid` carry one of the tables.
    pub(super) fn has(&self, pid: u16) -> bool {
        pid == PAT_PID || Some(pid) == self.pmt_pid
    }

    /// Notes that a payload unit of a table's `pid` starts.
    pub(super) const fn start_unit(&mut self, pid: u16) {
        if pid == PAT_PID {
            self.pat.at_pointer = true;
        } else {
            self.pmt.at_pointer = true;
        }
    }

    /// Reads a payload of a table's `pid`. `register` gets the coding type and PID
    /// of every stream when the map table is complete.
    pub(super) fn read(&mut self, pid: u16, mut payload: &[u8], mut register: impl FnMut(u8, u16)) {
        if pid == PAT_PID {
            while self.pat.advance(&mut payload, &mut self.pat_entries) {
                let length = self.pat.entries_length();
                self.pmt_pid = map_table_pid(&self.pat_entries, length).or(self.pmt_pid);
            }
        } else {
            let entries = self
                .pmt_entries
                .entry(pid)
                .or_insert_with(|| vec![0; SECTION_CAPACITY]);
            while self.pmt.advance(&mut payload, entries) {
                walk_map_table(entries, self.pmt.entries_length(), &mut register);
            }
        }
    }
}

fn byte_at(table: &[u8], index: usize) -> u8 {
    table.get(index).copied().unwrap_or(0)
}

/// A PID behind three reserved bits.
fn pid_at(table: &[u8], index: usize) -> u16 {
    u16::from_be_bytes([byte_at(table, index) & 0x1F, byte_at(table, index + 1)])
}

/// The PID of program 1's map table; the last one when there are several.
fn map_table_pid(table: &[u8], length: usize) -> Option<u16> {
    let mut pid = None;
    for entry in (0..length).step_by(4) {
        if byte_at(table, entry) == 0 && byte_at(table, entry + 1) == 1 {
            pid = Some(pid_at(table, entry + 2));
        }
    }
    pid
}

/// Reports the entries of a map table: coding type, PID, and the length of the
/// descriptors that follow.
fn walk_map_table(table: &[u8], length: usize, register: &mut impl FnMut(u8, u16)) {
    let mut entry = 0;
    while entry < length {
        register(byte_at(table, entry), pid_at(table, entry + 1));
        let descriptors_length =
            u16::from_be_bytes([byte_at(table, entry + 3) & 0x0F, byte_at(table, entry + 4)]);
        entry += 5 + usize::from(descriptors_length);
    }
}

#[cfg(test)]
mod tests;
