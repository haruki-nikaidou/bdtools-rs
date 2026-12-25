use super::packets::{PMT_PID, pmt_payload, tables, unit};
use super::testing::{
    AC3, AUDIO_PID, AVC, MVC, PGS, TEXT, VIDEO_PID, empty_playlist, probe, probe_full,
};
use super::*;

#[test]
fn rates_round_half_to_even() {
    assert_eq!(round_long(2.5), 2);
    assert_eq!(round_long(3.5), 4);
    assert_eq!(round_long(2.4), 2);
    assert_eq!(round_long(-2.5), -2);
    assert_eq!(round_long(0.0), 0);
}

#[test]
fn a_file_shows_the_name_it_is_read_from() {
    let mut file = TsStreamFile::new("00017.m2ts");
    assert_eq!(file.name, "00017.M2TS");
    assert_eq!(file.display_name(), "00017.M2TS");
    file.interleaved_name = Some("00017.SSIF".to_owned());
    assert_eq!(file.display_name(), "00017.SSIF");
}

#[test]
fn every_known_coding_type_gives_a_stream() {
    let probe = probe_full(&tables(&[
        (AVC, 0x1011),
        (0x24, 0x1012),
        (AC3, 0x1100),
        (PGS, 0x1200),
        (TEXT, 0x1A00),
        (MVC, 0x1B00),
        (0x99, 0x1C00),
    ]));
    let types: Vec<(u16, TsStreamType)> = probe
        .file
        .streams
        .iter()
        .map(|(&pid, stream)| (pid, stream.stream_type()))
        .collect();
    assert_eq!(
        types,
        [
            (0x1011, TsStreamType::AvcVideo),
            (0x1012, TsStreamType::HevcVideo),
            (0x1100, TsStreamType::Ac3Audio),
            (0x1200, TsStreamType::PresentationGraphics),
            (0x1A00, TsStreamType::Subtitle),
            (0x1B00, TsStreamType::MvcVideo),
        ]
    );
    let base = probe.file.streams[&0x1011].base();
    assert_eq!(base.pid.get(), 0x1011);
    assert_eq!(base.descriptors, Some(Vec::new()));
    assert!(probe.file.stream_diagnostics[&0x1C00].is_empty());
}

#[test]
fn graphics_count_as_initialized_in_the_quick_pass_only() {
    for (pass, is_initialized) in [(ScanPass::Quick, true), (ScanPass::Full, false)] {
        let probe = probe(&tables(&[(PGS, 0x1200)]), &mut empty_playlist(), pass);
        let base = probe.file.streams[&0x1200].base();
        assert_eq!(base.is_initialized, is_initialized);
    }
}

#[test]
fn a_repeated_map_table_changes_nothing() {
    let streams = [(AC3, AUDIO_PID), (AVC, VIDEO_PID)];
    let mut content = tables(&streams);
    content.extend(unit(PMT_PID, &pmt_payload(&streams)));
    // Neither does one that gives a PID another type.
    content.extend(unit(PMT_PID, &pmt_payload(&[(AC3, VIDEO_PID)])));
    let probe = probe_full(&content);
    assert_eq!(probe.file.stream_order, [AUDIO_PID, VIDEO_PID]);
    assert_eq!(probe.stream_type(VIDEO_PID), Some(TsStreamType::AvcVideo));
}
