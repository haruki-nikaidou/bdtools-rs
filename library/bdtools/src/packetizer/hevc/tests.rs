use super::*;
use crate::matroska::schema::ids;
use crate::matroska::track;
use crate::packetizer::testing::{annexb, packet, video_info};
use ffmpeg_next::codec::Id;

// From x265: 320x240, Main 10.
const VPS_UNIT: [u8; 24] = [
    0x40, 0x01, 0x0C, 0x01, 0xFF, 0xFF, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x03, 0x00, 0x3C, 0x95, 0x98, 0x09,
];
const SPS_UNIT: [u8; 43] = [
    0x42, 0x01, 0x01, 0x02, 0x20, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03,
    0x00, 0x3C, 0xA0, 0x0A, 0x08, 0x0F, 0x13, 0x65, 0x95, 0x9A, 0x49, 0x32, 0xBC, 0x05, 0xA8, 0x48,
    0x80, 0x48, 0x20, 0x00, 0x00, 0x7D, 0x20, 0x00, 0x0B, 0xB8, 0x01,
];
const PPS_UNIT: [u8; 7] = [0x44, 0x01, 0xC1, 0x72, 0xB4, 0x62, 0x40];
/// MaxCLL 1000, MaxFALL 400.
const LIGHT_SEI: [u8; 9] = [0x4E, 0x01, 0x90, 0x04, 0x03, 0xE8, 0x01, 0x90, 0x80];
/// Display P3 primaries, D65, 1000 and 0.0001 cd/m².
const MASTERING_SEI: [u8; 30] = [
    0x4E, 0x01, 0x89, 0x18, 0x33, 0xC2, 0x86, 0xC4, 0x1D, 0x4C, 0x0B, 0xB8, 0x84, 0xD0, 0x3E, 0x80,
    0x3D, 0x13, 0x40, 0x42, 0x00, 0x98, 0x96, 0x80, 0x00, 0x00, 0x03, 0x00, 0x01, 0x80,
];
const SLICE: [u8; 4] = [0x28, 0x01, 0xAF, 0x1D];

/// What FFmpeg writes for these parameter sets.
fn record() -> Vec<u8> {
    [
        &[
            0x01, 0x02, 0x20, 0x00, 0x00, 0x00, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0xF0,
            0x00, 0xFC, 0xFD, 0xFA, 0xFA, 0x00, 0x00, 0x0F, 0x03, 0x20, 0x00, 0x01, 0x00, 0x18,
        ][..],
        &VPS_UNIT,
        &[0x21, 0, 1, 0, 0x2B],
        &SPS_UNIT,
        &[0x22, 0, 1, 0, 7],
        &PPS_UNIT,
    ]
    .concat()
}

fn create_with(extradata: Vec<u8>) -> Box<dyn Packetizer> {
    let mut info = video_info(Id::HEVC);
    info.extradata = extradata;
    create(&info, &PacketizerOptions::default()).unwrap()
}

fn expected_hdr() -> Hdr {
    Hdr {
        mastering: Some(Mastering {
            chromaticities: Some([(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), (0.3127, 0.329)]),
            luminance: Some((1000.0, 0.0001)),
        }),
        light: Some((1000, 400)),
    }
}

#[test]
fn the_record_is_built_from_the_parameter_sets() {
    let sets = [&PPS_UNIT[..], &SPS_UNIT, &VPS_UNIT, &PPS_UNIT];
    let mut packetizer = create_with(annexb(&sets));
    // The first keyframe may have more for the entry.
    assert_eq!(packetizer.entry(), None);
    packetizer.push(packet(annexb(&[&SLICE]), 0)).unwrap();
    let entry = packetizer.entry().unwrap();
    assert_eq!(track::codec_private(&entry), Some(record().as_slice()));
    assert_eq!(track::codec_id(&entry), "V_MPEGH/ISO/HEVC");
    assert_eq!(entry.find(ids::VIDEO).unwrap().find(ids::COLOUR), None);
}

#[test]
fn the_record_covers_all_parameter_sets() {
    // The same SPS with a higher level and another ID of the VPS.
    let mut other = SPS_UNIT;
    other[17] = 0x5D;
    let record = configuration_record([&SPS_UNIT[..], &other, &PPS_UNIT].into_iter()).unwrap();
    assert_eq!(record[12], 0x5D);
    assert_eq!(record[23..28], [0x21, 0, 2, 0, 0x2B]);
    assert!(configuration_record([&PPS_UNIT[..]].into_iter()).is_none());
    assert!(configuration_record([&SPS_UNIT[..20]].into_iter()).is_none());
}

#[test]
fn headers_and_hdr_metadata_may_come_with_the_first_keyframe() {
    let mut packetizer = create_with(Vec::new());
    let mut leading = packet(annexb(&[&[0x02, 1, 0xD0]]), 0);
    leading.key = false;
    packetizer.push(leading).unwrap();
    assert_eq!(packetizer.entry(), None);

    let units = [
        &[0x46, 1, 0x50][..],
        &VPS_UNIT,
        &SPS_UNIT,
        &PPS_UNIT,
        &LIGHT_SEI,
        &MASTERING_SEI,
        &SLICE,
        &[0x4C, 1, 0xFF, 0x80],
    ];
    packetizer.push(packet(annexb(&units), 40)).unwrap();
    let entry = packetizer.entry().unwrap();
    // SEI messages of the packets stay there and are not repeated in the record.
    assert_eq!(track::codec_private(&entry), Some(record().as_slice()));
    let mut expected = entry::video(
        &video_info(Id::HEVC),
        &PacketizerOptions::default(),
        "V_MPEGH/ISO/HEVC",
    );
    entry::add_hdr(&mut expected, &expected_hdr());
    assert_eq!(entry.find(ids::VIDEO), expected.find(ids::VIDEO));

    // The delimiter and the filler data are gone.
    packetizer.pop().unwrap();
    let mut data = Vec::new();
    for unit in &units[1..7] {
        nal::write_unit(&mut data, unit);
    }
    assert_eq!(packetizer.pop().unwrap().1.data, data);
}

#[test]
fn a_stream_with_a_record_is_not_changed() {
    let mut packetizer = create_with(record());
    assert_eq!(packetizer.entry(), None);
    let mut data = Vec::new();
    for unit in [&[0x46, 1, 0x50][..], &MASTERING_SEI, &LIGHT_SEI, &SLICE] {
        nal::write_unit(&mut data, unit);
    }
    packetizer.push(packet(data.clone(), 0)).unwrap();
    assert_eq!(packetizer.pop().unwrap().1.data, data);
    let entry = packetizer.entry().unwrap();
    assert_eq!(track::codec_private(&entry), Some(record().as_slice()));
    let video = entry.find(ids::VIDEO).unwrap();
    let colour = video.find(ids::COLOUR).unwrap();
    assert_eq!(colour.uint_of(ids::MAX_CLL), Some(1000));
    assert!(colour.find(ids::MASTERING_METADATA).is_some());
}

#[test]
fn a_stream_without_keyframes_gets_an_entry_in_the_end() {
    let mut packetizer = create_with(record());
    packetizer.flush().unwrap();
    assert!(packetizer.entry().is_some());
}

#[test]
fn the_enhancement_layer_is_refused() {
    let mut packetizer = create_with(record());
    let result = packetizer.push_enhancement(AvPacket::default());
    assert!(matches!(result, Err(Error::Unsupported(_))));
}

#[test]
fn broken_messages_are_ignored() {
    let mut hdr = Hdr::default();
    let units = [
        &[0x4E][..],
        &[0x4E, 1, 0xFF],
        &[0x4E, 1, 0x89, 0x18, 1, 0x80],
        &[0x4E, 1, 0x89, 2, 1, 1, 0x90, 1, 1, 0x80],
    ];
    read_hdr(units.into_iter(), &mut hdr);
    assert_eq!(hdr, Hdr::default());
}

#[test]
fn units_end_at_a_wrong_length() {
    let units = |data| length_prefixed_units(data, 2).collect::<Vec<_>>();
    assert_eq!(units(&[0, 1, 7, 0, 0, 0, 2, 8, 9]), [&[7][..], &[8, 9]]);
    assert_eq!(units(&[0, 1, 7, 0, 3, 8]), [[7]]);
}
