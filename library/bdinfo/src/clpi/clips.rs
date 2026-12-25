//! Builders of synthetic clip information files for tests.

/// The 8-byte header of a program sequence. The fields around the stream count
/// are not zero, so that a wrong offset reads visibly wrong values.
pub(crate) fn program_header(stream_count: usize) -> Vec<u8> {
    let mut header = 0x0102_0304_u32.to_be_bytes().to_vec(); // spn_program_sequence_start
    header.extend_from_slice(&0x0100_u16.to_be_bytes()); // program_map_pid
    header.push(u8::try_from(stream_count).unwrap());
    header.push(1); // num_groups
    header
}

/// One stream entry; `payload` is the coding info behind the coding type.
pub(crate) fn entry_bytes(pid: u16, coding_type: u8, payload: [u8; 4]) -> Vec<u8> {
    let mut entry = pid.to_be_bytes().to_vec();
    entry.push(5); // coding info length
    entry.push(coding_type);
    entry.extend_from_slice(&payload);
    entry
}

/// Wraps a program info block in a version 0300 file, at offset 16.
pub(crate) fn wrap_clip_data(clip_data: &[u8]) -> Vec<u8> {
    let mut file = b"HDMV0300".to_vec();
    file.extend_from_slice(&[0; 4]); // sequence info address
    file.extend_from_slice(&16_u32.to_be_bytes()); // program info address
    file.extend_from_slice(&u32::try_from(clip_data.len()).unwrap().to_be_bytes());
    file.extend_from_slice(clip_data);
    file
}

/// A file with one program sequence that has `entries` of (PID, coding type,
/// payload).
pub(crate) fn build_clpi(magic: [u8; 8], entries: &[(u16, u8, [u8; 4])]) -> Vec<u8> {
    let mut clip_data = vec![0, 1]; // reserved, program sequence count
    clip_data.extend(program_header(entries.len()));
    for &(pid, coding_type, payload) in entries {
        clip_data.extend(entry_bytes(pid, coding_type, payload));
    }
    let mut file = wrap_clip_data(&clip_data);
    file.splice(0..8, magic);
    file
}
