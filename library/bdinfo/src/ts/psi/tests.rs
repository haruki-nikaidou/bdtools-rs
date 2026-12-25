use super::super::ScanPass;
use super::super::packets::{
    PMT_PID, PmtSection, packet, pat_payload, pat_section, pmt_payload, unit,
};
use super::super::testing::{
    AVC, PGS, Probe, VIDEO_PID, empty_playlist, probe_full, probe_in_chunks,
};
use crate::stream::TsStreamType;

const PGS_PID: u16 = 0x1200;

fn has_video(probe: &Probe) -> bool {
    probe.stream_type(VIDEO_PID) == Some(TsStreamType::AvcVideo)
}

/// Scans the payloads of the association table, then a map table with one video
/// stream.
fn probe_pat(payloads: &[Vec<u8>]) -> Probe {
    let mut content = Vec::new();
    for payload in payloads {
        content.extend(unit(0, payload));
    }
    content.extend(unit(PMT_PID, &pmt_payload(&[(AVC, VIDEO_PID)])));
    probe_full(&content)
}

/// Scans an association table, then the payloads of the map table.
fn probe_pmt(payloads: &[Vec<u8>]) -> Probe {
    let mut content = unit(0, &pat_payload(PMT_PID));
    for payload in payloads {
        content.extend(unit(PMT_PID, payload));
    }
    probe_full(&content)
}

#[test]
fn a_section_starts_behind_its_pointer_field() {
    for pointer in [1, 3] {
        let mut pat = pat_payload(PMT_PID);
        pat.splice(0..1, [vec![pointer], vec![0xFF; pointer.into()]].concat());
        assert!(has_video(&probe_pat(&[pat])), "pointer {pointer}");
    }
    for pointer in [1, 2] {
        let section = PmtSection {
            pointer,
            ..PmtSection::default()
        };
        let probe = probe_pmt(&[section.build(&[(AVC, VIDEO_PID)])]);
        assert!(has_video(&probe), "pointer {pointer}");
    }
}

#[test]
fn a_section_of_another_table_is_ignored() {
    let mut pat = pat_payload(PMT_PID);
    pat[1] = 0x05;
    assert!(probe_pat(&[pat.clone()]).file.streams.is_empty());
    // The next section is read again.
    assert!(has_video(&probe_pat(&[pat, pat_payload(PMT_PID)])));

    let section = PmtSection {
        table_id: 0x05,
        ..PmtSection::default()
    };
    let probe = probe_pmt(&[section.build(&[(AVC, VIDEO_PID)])]);
    assert!(probe.file.streams.is_empty());
}

#[test]
fn only_program_1_is_followed() {
    let pat = pat_section([0, 0], &[(2, 0x0200), (1, PMT_PID)]);
    let mut content = unit(0, &pat);
    content.extend(unit(0x0200, &pmt_payload(&[(AVC, 0x1999)])));
    content.extend(unit(PMT_PID, &pmt_payload(&[(AVC, VIDEO_PID)])));
    let probe = probe_full(&content);
    assert_eq!(probe.file.stream_order, [VIDEO_PID]);
}

#[test]
fn pids_have_13_bits() {
    let mut content = unit(0, &pat_payload(0x1F55));
    content.extend(unit(0x1F55, &pmt_payload(&[(AVC, 0x1FAA)])));
    let probe = probe_full(&content);
    assert_eq!(probe.stream_type(0x1FAA), Some(TsStreamType::AvcVideo));
    assert_eq!(probe.file.streams.len(), 1);
}

#[test]
fn the_checksum_is_not_an_entry() {
    let mut pat = pat_payload(PMT_PID);
    let checksum = pat.len() - 4;
    pat[checksum..].copy_from_slice(&[0x00, 0x01, 0xE5, 0x55]);
    assert!(has_video(&probe_pat(&[pat])));

    let mut pmt = pmt_payload(&[(AVC, VIDEO_PID)]);
    let checksum = pmt.len() - 4;
    pmt[checksum..].copy_from_slice(&[AVC, 0xE5, 0x55, 0xF0]);
    assert_eq!(probe_pmt(&[pmt]).file.stream_order, [VIDEO_PID]);
}

#[test]
fn a_section_has_at_most_1021_bytes() {
    // 4 bytes per program and 9 of header and checksum: 1021 and 1025.
    for (others, is_accepted) in [(64, true), (252, true), (253, false)] {
        let mut programs = vec![(2, 0x0300); others];
        programs.push((1, PMT_PID));
        let probe = probe_pat(&[pat_section([0, 0], &programs)]);
        assert_eq!(has_video(&probe), is_accepted, "{others} other programs");
    }
    // 5 bytes per stream and 13 of header and checksum: 1021 and 1026.
    let mut streams = vec![(PGS, PGS_PID); 200];
    streams.push((AVC, VIDEO_PID));
    for (program_info, is_accepted) in [([0xAA; 3].as_slice(), true), (&[0xAA; 8], false)] {
        let section = PmtSection {
            program_info,
            ..PmtSection::default()
        };
        assert_eq!(
            has_video(&probe_pmt(&[section.build(&streams)])),
            is_accepted
        );
    }

    let section = PmtSection {
        length: Some(1022),
        ..PmtSection::default()
    };
    assert!(!has_video(&probe_pmt(
        &[section.build(&[(AVC, VIDEO_PID)])]
    )));
    let mut pat = pat_payload(PMT_PID);
    pat[2] = 0xBF;
    assert!(!has_video(&probe_pat(&[pat])));
}

#[test]
fn program_info_is_skipped() {
    // The longer one needs the upper bits of its length.
    for program_info in [[0xFF; 4].as_slice(), &[0xFF; 260]] {
        let section = PmtSection {
            program_info,
            ..PmtSection::default()
        };
        let probe = probe_pmt(&[section.build(&[(AVC, VIDEO_PID)])]);
        assert_eq!(probe.file.stream_order, [VIDEO_PID]);
    }
}

#[test]
fn an_unknown_coding_type_does_not_hide_the_entries_behind_it() {
    // Without the length of its descriptors the next entry would start among them
    // and name PID 0x0107.
    let section = PmtSection::default()
        .build_with_descriptors(&[(0x99, 0x1C00, &[0x52, 0x01, 0x07]), (AVC, VIDEO_PID, &[])]);
    let probe = probe_pmt(&[section]);
    assert_eq!(probe.file.stream_order, [VIDEO_PID]);
    assert_eq!(probe.stream_type(0x1C00), None);
    assert!(probe.file.stream_diagnostics.contains_key(&0x1C00));
}

#[test]
fn a_table_is_read_when_its_last_section_is_complete() {
    let pat = |numbers, programs: &[(u16, u16)]| pat_section(numbers, programs);
    assert!(!has_video(&probe_pat(&[pat([0, 1], &[(1, PMT_PID)])])));
    assert!(has_video(&probe_pat(&[pat([1, 1], &[(1, PMT_PID)])])));
    assert!(has_video(&probe_pat(&[
        pat([0, 1], &[(1, PMT_PID)]),
        pat([1, 1], &[(2, 0x0300)]),
    ])));

    let pmt = |numbers, streams: &[(u8, u16)]| {
        let section = PmtSection {
            numbers,
            ..PmtSection::default()
        };
        section.build(streams)
    };
    let video = [(AVC, VIDEO_PID)];
    assert!(!has_video(&probe_pmt(&[pmt([0, 1], &video)])));
    assert!(has_video(&probe_pmt(&[pmt([1, 1], &video)])));
    assert!(has_video(&probe_pmt(&[
        pmt([0, 1], &video),
        pmt([1, 1], &[(PGS, PGS_PID)]),
    ])));
}

#[test]
fn map_tables_on_different_pids_are_kept_apart() {
    // The association table moves the map table to another PID between the two
    // sections, so the first one is not seen with the second.
    const OTHER_PID: u16 = 0x0200;
    let section = |numbers, streams: &[(u8, u16)]| {
        let section = PmtSection {
            numbers,
            ..PmtSection::default()
        };
        section.build(streams)
    };
    let content = [
        unit(0, &pat_payload(PMT_PID)),
        unit(PMT_PID, &section([0, 1], &[(AVC, VIDEO_PID)])),
        unit(0, &pat_payload(OTHER_PID)),
        unit(OTHER_PID, &section([1, 1], &[(PGS, PGS_PID)])),
    ]
    .concat();
    assert!(probe_full(&content).file.streams.is_empty());
}

#[test]
fn a_section_may_span_packets_and_chunks() {
    let mut programs = vec![(1, PMT_PID)];
    programs.extend((0..49).map(|index| (index + 2, 0x0200 + index)));
    let streams: Vec<(u8, u16)> = (0..40).map(|index| (AVC, VIDEO_PID + index)).collect();
    let mut content = unit(0, &pat_section([0, 0], &programs));
    content.extend(unit(PMT_PID, &pmt_payload(&streams)));
    let pids: Vec<u16> = streams.iter().map(|stream| stream.1).collect();
    for chunk_size in [content.len(), 100] {
        let playlist = &mut empty_playlist();
        let probe = probe_in_chunks(&content, playlist, ScanPass::Full, chunk_size);
        assert_eq!(probe.file.stream_order, pids, "chunks of {chunk_size}");
    }
}

#[test]
fn padding_behind_a_section_is_ignored() {
    // Enough of it for a 16-bit counter to wrap.
    let mut content = unit(0, &pat_payload(PMT_PID));
    content.extend(unit(PMT_PID, &pmt_payload(&[(AVC, VIDEO_PID)])));
    for _ in 0..357 {
        content.extend(packet(PMT_PID, false, &[0xFF; 184]));
    }
    content.extend(unit(PMT_PID, &pmt_payload(&[(PGS, PGS_PID)])));
    assert_eq!(probe_full(&content).file.stream_order, [VIDEO_PID, PGS_PID]);
}
