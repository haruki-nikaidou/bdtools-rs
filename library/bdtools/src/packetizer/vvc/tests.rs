use super::*;
use crate::matroska::track;
use crate::packetizer::testing::{annexb, packet, video_info};
use ffmpeg_next::codec::Id;

/// From vvenc: 320x240, 10 bits. Only the start; the record needs no more.
const SPS_UNIT: [u8; 20] = [
    0x00, 0x79, 0x00, 0xAB, 0x02, 0x20, 0x80, 0x00, 0x00, 0x80, 0x28, 0x20, 0x3C, 0x46, 0xA0, 0x07,
    0x37, 0xFF, 0xAC, 0x21,
];
const PPS_UNIT: [u8; 11] = [
    0x00, 0x81, 0x00, 0x00, 0x14, 0x10, 0x1E, 0x22, 0x24, 0x1F, 0x41,
];
const DELIMITER: [u8; 3] = [0x00, 0xA1, 0x88];

/// What FFmpeg writes for these parameter sets.
fn record() -> Vec<u8> {
    [
        &[
            0xFF, 0x00, 0x65, 0x5F, 0x01, 0x02, 0x20, 0x80, 0x00, 0x00, 0x01, 0x40, 0x00, 0xF0,
            0x00, 0x00, 0x02, 0x0F, 0x00, 0x01, 0x00, 0x14,
        ][..],
        &SPS_UNIT,
        &[0x10, 0, 1, 0, 11],
        &PPS_UNIT,
    ]
    .concat()
}

fn create_with(extradata: Vec<u8>) -> Box<dyn Packetizer> {
    let mut info = video_info(Id::VVC);
    info.extradata = extradata;
    create(&info, &PacketizerOptions::default()).unwrap()
}

#[test]
fn the_record_is_built_from_the_parameter_sets() {
    let entry = create_with(annexb(&[&SPS_UNIT, &PPS_UNIT]))
        .entry()
        .unwrap();
    assert_eq!(track::codec_private(&entry), Some(record().as_slice()));
    let entry = create_with(record()).entry().unwrap();
    assert_eq!(track::codec_private(&entry), Some(record().as_slice()));
}

#[test]
fn all_units_are_stored() {
    let mut packetizer = create_with(Vec::new());
    assert_eq!(packetizer.entry(), None);
    let units = [&DELIMITER[..], &SPS_UNIT, &PPS_UNIT];
    packetizer.push(packet(annexb(&units), 0)).unwrap();
    assert!(packetizer.entry().is_some());
    let mut data = Vec::new();
    for unit in units {
        nal::write_unit(&mut data, unit);
    }
    assert_eq!(packetizer.pop().unwrap().1.data, data);
}

#[test]
fn a_profile_with_constraints_and_sublayers_is_packed() {
    #[rustfmt::skip]
    let data = [
        // Profile 1, high tier, level 0x50, frames only, constraint bits present.
        0b0000_0011, 0x50, 0b1010_1010,
        // The rest of 71 constraint bits, 0 reserved bits, alignment.
        0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0b1000_0000, 0,
        // Two sublayers, the first with a level.
        0b1000_0000, 0x40,
        // One sub-profile.
        1, 1, 2, 3, 4,
    ];
    let mut reader = BitReader::new(&data);
    let profile = Profile::read(&mut reader, true, 2).unwrap();
    assert_eq!(profile.sublayer_levels, [Some(0x40), None]);
    let mut record = Vec::new();
    profile.write(&mut record).unwrap();
    let expected = [
        9, 0b11, 0x50, 0x95, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x6A, 2, 0x40, 1, 1, 2, 3, 4,
    ];
    assert_eq!(record, expected);
}

#[test]
fn profiles_are_merged() {
    let level = |level, high_tier| Profile {
        level,
        high_tier,
        frame_only: true,
        ..Profile::default()
    };
    let mut record = Record::default();
    let mut merged = |new| {
        record.merge(new);
        let profile = record.profile.as_ref().unwrap();
        (profile.level, profile.high_tier, profile.frame_only)
    };
    assert_eq!(merged(level(80, false)), (80, false, true));
    assert_eq!(merged(level(64, false)), (80, false, true));
    assert_eq!(merged(level(64, true)), (64, true, true));
    let interlaced = Profile {
        frame_only: false,
        ..level(96, false)
    };
    assert_eq!(merged(interlaced), (64, true, false));
}
