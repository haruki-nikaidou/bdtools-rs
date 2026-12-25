#![allow(
    clippy::unusual_byte_groupings,
    reason = "the groups are the fields of a header"
)]

use super::*;

const LEN: usize = 128;

/// An AC-3 frame of 32 kbit/s at 48 kHz with valid checksums, from the bits after `bsmod`.
fn ac3_frame(header: u32) -> Vec<u8> {
    let mut frame: Vec<u8> = (0..LEN).map(|i| (i * 7) as u8).collect();
    frame[..8].copy_from_slice(&[0x0B, 0x77, 0, 0, 0, 8 << 3, 0, 0]);
    set_bits(&mut frame, 48, 32, header.into());
    update_ac3_crc(&mut frame);
    let crc = crc16(AC3_POLY, &frame[80..LEN - 2]);
    frame[LEN - 2..].copy_from_slice(&crc.to_be_bytes());
    frame
}

fn read(data: &[u8], pos: usize, bits: u32) -> u64 {
    let mut reader = BitReader::new(data);
    reader.skip(pos).unwrap();
    reader.bits(bits).unwrap()
}

/// How often two buffers of the same length differ in their bits outside of `except`.
fn other_changes(a: &[u8], b: &[u8], except: &[std::ops::Range<usize>]) -> usize {
    let differs = |pos: usize| (a[pos / 8] ^ b[pos / 8]) & 0x80 >> (pos % 8) != 0;
    (0..a.len() * 8)
        .filter(|pos| !except.iter().any(|range| range.contains(pos)))
        .filter(|&pos| differs(pos))
        .count()
}

#[test]
fn ac3_frames_play_at_full_level_and_stay_valid() {
    // The modes with their positions of dialnorm: stereo, 3/2 with LFE, mono.
    for (header, pos) in [
        (0b010_00_0_10100_u32 << 21, 54),
        (0b111_01_01_1_10100 << 19, 56),
        (0b001_0_10100 << 23, 52),
    ] {
        let mut frame = ac3_frame(header);
        // A frame with valid checksums has the checksum 0.
        assert_eq!(crc16(AC3_POLY, &frame[2..80]), 0);
        assert_eq!(crc16(AC3_POLY, &frame[2..]), 0);
        let original = frame.clone();
        assert_eq!(read(&frame, pos, 5), 20);
        remove_ac3(&mut frame);
        assert_eq!(read(&frame, pos, 5), 31);
        assert_eq!(crc16(AC3_POLY, &frame[2..80]), 0);
        assert_eq!(crc16(AC3_POLY, &frame[2..]), 0);
        assert_eq!(other_changes(&original, &frame, &[16..32, pos..pos + 5]), 0);
    }
}

#[test]
fn both_channels_of_dual_mono_are_changed() {
    // LFE off, dialnorm 1, compression gain, no language, production information, dialnorm 2.
    let mut frame = ac3_frame(0b000_0_00001_1_11001100_0_1_1010101_u32 << 5);
    set_bits(&mut frame, 75, 5, 2);
    update_ac3_crc(&mut frame);
    let original = frame.clone();
    remove_ac3(&mut frame);
    assert_eq!((read(&frame, 52, 5), read(&frame, 75, 5)), (31, 31));
    assert_eq!(
        other_changes(&original, &frame, &[16..32, 52..57, 75..80]),
        0
    );
    assert_eq!(crc16(AC3_POLY, &frame[2..80]), 0);
}

#[test]
fn all_frames_of_a_packet_are_changed() {
    let core = ac3_frame(0b010_00_0_10100 << 21);
    // An E-AC-3 frame: dependent, 100 bytes, 48 kHz, 6 blocks, 3/2, no LFE, bsid 16, dialnorm 9.
    let mut extension = vec![0x5A; 100];
    extension[..2].copy_from_slice(&[0x0B, 0x77]);
    set_bits(
        &mut extension,
        16,
        34,
        0b01_000_00000110001_00_11_111_0_10000_01001,
    );
    let packet = [core.as_slice(), &extension, &[1, 2, 3]].concat();
    let mut changed = packet.clone();
    remove_ac3(&mut changed);
    assert_eq!(read(&changed, 54, 5), 31);
    let extension = &changed[LEN..LEN + 100];
    assert_eq!(read(extension, 45, 5), 31);
    assert_eq!(crc16(AC3_POLY, &extension[2..]), 0);
    assert_eq!(changed[LEN + 100..], [1, 2, 3]);
}

#[test]
fn the_checksum_of_eac3_is_never_the_sync_word() {
    let mut frame = vec![0; 64];
    frame[..2].copy_from_slice(&[0x0B, 0x77]);
    // Two bytes can give the rest any checksum.
    let found = (0..=u16::MAX).any(|filler| {
        frame[60..62].copy_from_slice(&filler.to_be_bytes());
        crc16(AC3_POLY, &frame[2..62]) == 0x0B77
    });
    assert!(found);
    update_eac3_crc(&mut frame);
    assert_ne!(frame[62..], [0x0B, 0x77]);
    assert_eq!(crc16(AC3_POLY, &frame[2..]), 0);
}

#[test]
fn frame_sizes_are_known() {
    let len = |code: u8| ac3_frame_len(&[0x0B, 0x77, 0, 0, code, 8 << 3, 0, 0]);
    assert_eq!(len(0), Some(128));
    assert_eq!(len(28), Some(1536));
    assert_eq!(len(0x40 | 28), Some(1670));
    assert_eq!(len(0x40 | 29), Some(1672));
    assert_eq!(len(0x80 | 37), Some(3840));
    assert_eq!(len(38), None);
    assert_eq!(len(0xC0), None);
}

#[test]
fn a_cut_frame_is_not_changed() {
    let frame = ac3_frame(0b010_00_0_10100 << 21);
    let mut cut = frame[..LEN - 1].to_vec();
    remove_ac3(&mut cut);
    assert_eq!(cut, frame[..LEN - 1]);
}

#[test]
fn the_dts_core_gets_no_gain() {
    // From FFmpeg's encoder: no checksums, version 7.
    let frame = [
        0x7F, 0xFE, 0x80, 0x01, 0xFC, 0x3C, 0x75, 0xB2, 0x76, 0xC0, 0x05, 0x38, 0x00, 0x09, 0xEF,
        0x7B,
    ];
    let mut quiet = frame;
    set_bits(&mut quiet, 100, 4, 9);
    remove_dts(&mut quiet);
    assert_eq!(quiet, frame);

    // -20 dB in version 6.
    set_bits(&mut quiet, 89, 4, 6);
    set_bits(&mut quiet, 100, 4, 4);
    remove_dts(&mut quiet);
    assert_eq!(quiet, frame);

    // In other versions the field means nothing.
    set_bits(&mut quiet, 89, 4, 5);
    set_bits(&mut quiet, 100, 4, 4);
    let other = quiet;
    remove_dts(&mut quiet);
    assert_eq!(quiet, other);

    // With checksums everything after the first one is 16 bits further.
    let mut checked = frame;
    set_bits(&mut checked, 38, 1, 1);
    set_bits(&mut checked, 105, 4, 7);
    set_bits(&mut checked, 116, 4, 9);
    let original = checked;
    remove_dts(&mut checked);
    assert_eq!(read(&checked, 116, 4), 0);
    assert_eq!(
        other_changes(&original, &checked, std::slice::from_ref(&(116..120))),
        0
    );
}

/// The start of an access unit from FFmpeg's encoder, whose fields for the dialogue are 0.
const TRUEHD: [u8; 36] = [
    0xC0, 0x80, 0xFF, 0xD8, 0xF8, 0x72, 0x6F, 0xBA, 0x00, 0x07, 0x80, 0x0F, 0xB7, 0x52, 0x00, 0x00,
    0x00, 0x00, 0x8C, 0x7F, 0x20, 0x3C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE4, 0xD1,
    0x20, 0x17, 0x20, 0x6E,
];

#[test]
fn the_major_sync_of_truehd_gets_full_level() {
    assert_eq!(
        truehd_checksum(&TRUEHD[4..30]).to_be_bytes(),
        TRUEHD[30..32]
    );
    let mut unit = TRUEHD;
    remove_truehd(&mut unit);
    for (pos, bits) in [(161, 6), (173, 5), (189, 5)] {
        assert_eq!(read(&unit[4..], pos, bits), 31);
    }
    let fields = [32 + 161..32 + 167, 32 + 173..32 + 178, 32 + 189..32 + 194];
    let checksum = 30 * 8..32 * 8;
    let except = [&fields[..], &[checksum]].concat();
    assert_eq!(other_changes(&TRUEHD, &unit, &except), 0);
    assert_eq!(truehd_checksum(&unit[4..30]).to_be_bytes(), unit[30..32]);

    // Units without a major sync are not changed.
    let mut other = TRUEHD;
    other[4] = 0;
    let original = other;
    remove_truehd(&mut other);
    assert_eq!(other, original);
}

#[test]
fn the_extension_of_truehd_is_covered() {
    let mut unit = [&TRUEHD[..30], &[0; 8]].concat();
    unit[4 + 25] |= 1;
    unit[4 + 17] |= 0x80;
    // One word more than the first one.
    unit[4 + 26] = 0x10;
    remove_truehd(&mut unit);
    assert_eq!(read(&unit[4..], 212, 5), 31);
    let end = 4 + 28 + 4;
    let checksum = truehd_checksum(&unit[4..end - 2]);
    assert_eq!(unit[end - 2..end], checksum.to_be_bytes());
    assert_eq!(unit[end..], [0, 0]);
}
