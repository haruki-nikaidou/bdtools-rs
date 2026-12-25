use super::*;

const MS: u64 = 1_000_000;

fn untimed(number: u8) -> AvPacket {
    AvPacket {
        data: vec![number],
        duration: Some(40 * MS),
        ..AvPacket::default()
    }
}

fn picture(starts_sequence: bool, count: i64) -> Option<Picture> {
    Some(Picture {
        starts_sequence,
        count,
    })
}

/// The number, pts and dts in ms of all packets that are ready.
fn drain(reorder: &mut Reorder) -> Vec<(u8, i64, i64)> {
    std::iter::from_fn(|| reorder.pop())
        .map(|packet| {
            let ms = |time: Option<i64>| time.unwrap() / MS as i64;
            (packet.data[0], ms(packet.pts), ms(packet.dts))
        })
        .collect()
}

#[test]
fn pictures_are_shown_in_the_order_of_their_counts() {
    let mut reorder = Reorder::new(0);
    // Two sequences that both start with the count 0.
    for (number, picture) in [
        (0, picture(true, 0)),
        (1, picture(false, 6)),
        (2, picture(false, 2)),
        (3, picture(false, 4)),
        (4, picture(true, 0)),
        (5, picture(false, 4)),
        (6, picture(false, 2)),
    ] {
        reorder.push(untimed(number), picture);
    }
    assert_eq!(drain(&mut reorder), []);
    reorder.flush();
    let expected = [
        (0, 0, 0),
        (1, 120, 40),
        (2, 40, 40),
        (3, 80, 80),
        (4, 160, 160),
        (5, 240, 200),
        (6, 200, 200),
    ];
    assert_eq!(drain(&mut reorder), expected);
}

#[test]
fn decoding_times_are_handed_out_in_order() {
    let mut reorder = Reorder::new(0);
    for (number, dts, count) in [(0, 1000, 0), (1, 1040, 4), (2, 1090, 2)] {
        let packet = AvPacket {
            dts: Some(dts * MS as i64),
            ..untimed(number)
        };
        reorder.push(packet, picture(number == 0, count));
    }
    reorder.flush();
    let expected = [(0, 1000, 1000), (1, 1090, 1040), (2, 1040, 1040)];
    assert_eq!(drain(&mut reorder), expected);
}

#[test]
fn long_sequences_are_not_held_back() {
    let mut reorder = Reorder::new(40 * MS);
    let mut shown = Vec::new();
    for i in 0..200_u8 {
        let packet = AvPacket {
            duration: None,
            ..untimed(i)
        };
        reorder.push(packet, picture(i == 0, i.into()));
        shown.extend(drain(&mut reorder));
        assert!(usize::from(i) + 1 - shown.len() <= MAX_REORDERED);
    }
    reorder.flush();
    shown.extend(drain(&mut reorder));
    let expected: Vec<_> = (0..200)
        .map(|i| (i, i64::from(i) * 40, i64::from(i) * 40))
        .collect();
    assert_eq!(shown, expected);
}

#[test]
fn unknown_pictures_stay_where_they_are() {
    let mut reorder = Reorder::new(0);
    for (number, picture) in [(0, picture(true, 8)), (1, None), (2, picture(false, 0))] {
        reorder.push(untimed(number), picture);
    }
    reorder.flush();
    let numbers: Vec<_> = drain(&mut reorder)
        .into_iter()
        .map(|(number, pts, _)| (number, pts))
        .collect();
    // The third one belongs to the sequence that the second one is taken to start.
    assert_eq!(numbers, [(0, 0), (1, 40), (2, 80)]);
}

#[test]
fn counts_wrap() {
    // As in 8.2.1.1 of H.264 and 8.3.1 of H.265, with 4 bits.
    for (previous, low, expected) in [
        (0, 7, 7),
        (0, 8, 8),
        (0, 9, -7),
        (8, 0, 16),
        (8, 1, 1),
        (14, 2, 18),
        (17, 15, 15),
        (-2, 1, 1),
        (30, 14, 30),
    ] {
        assert_eq!(
            complete_count(previous, low, 4),
            expected,
            "{previous} {low}"
        );
    }
}

/// A field of a header: a number of bits or an Exp-Golomb number.
#[derive(Clone, Copy)]
enum Field {
    Bits(usize, u32),
    Ue(u32),
    Se(i32),
}
use Field::{Bits, Se, Ue};

/// A unit of a byte stream.
fn unit(header: &[u8], fields: &[Field]) -> Vec<u8> {
    let mut bits = String::new();
    for field in fields {
        let number = match *field {
            Bits(count, value) => {
                bits += &format!("{value:0count$b}");
                continue;
            }
            Ue(value) => value,
            Se(value) if value > 0 => 2 * value.unsigned_abs() - 1,
            Se(value) => 2 * value.unsigned_abs(),
        };
        let digits = format!("{:b}", number + 1);
        bits += &format!("{digits:0>width$}", width = 2 * digits.len() - 1);
    }
    bits.push('1'); // the stop bit
    let len = bits.len().next_multiple_of(8);
    let bits = format!("{bits:0<len$}");
    let bytes = (0..len).step_by(8);
    let bytes = bytes.map(|pos| u8::from_str_radix(&bits[pos..pos + 8], 2).unwrap());
    [0, 0, 1]
        .into_iter()
        .chain(header.iter().copied())
        .chain(bytes)
        .collect()
}

/// The order of a baseline stream whose frame numbers have 4 bits.
fn h264_order(count_type: &[Field], frames_only: bool) -> H264Order {
    let start = [Bits(24, 0x42_00_1E), Ue(0), Ue(0)];
    let end = [
        Ue(1),
        Bits(1, 0),
        Ue(19),
        Ue(14),
        Bits(1, frames_only.into()),
    ];
    let sps = [&start[..], count_type, &end].concat();
    let sets = [
        unit(&[0x67], &sps),
        unit(&[0x68], &[Ue(0), Ue(0), Bits(2, 0), Bits(8, 0xFF)]),
    ];
    let mut order = H264Order::default();
    assert_eq!(order.read(&sets.concat()), None);
    order
}

/// The start of an H.264 slice; `rest` comes after the frame number.
fn h264_slice(is_reference: bool, frame_num: u32, rest: &[Field]) -> Vec<u8> {
    let header = u8::from(is_reference) << 5 | if frame_num == 0 { 5 } else { 1 };
    let start = [Ue(0), Ue(7), Ue(0), Bits(4, frame_num % 16)];
    unit(
        &[header],
        &[&start[..], rest, &[Bits(24, 0xFF_FFFF)]].concat(),
    )
}

#[test]
fn h264_counts_can_follow_a_cycle() {
    // One cycle of one reference frame, which is 4 further; the other frames are 2 earlier.
    let count_type = [Ue(1), Bits(1, 1), Se(-2), Se(1), Ue(1), Se(4)];
    let mut order = h264_order(&count_type, true);
    let frames = [
        (true, 0),
        (true, 1),
        (false, 2),
        (true, 2),
        (false, 3),
        (true, 17),
    ];
    let counts = frames.map(|(is_reference, frame_num)| {
        let slice = h264_slice(is_reference, frame_num, &[Ue(0)]);
        order.read(&slice).unwrap().count
    });
    // The frame number 17 is stored as 1.
    assert_eq!(counts, [0, 4, 2, 8, 6, 68]);
}

#[test]
fn h264_streams_can_be_in_order() {
    let mut order = h264_order(&[Ue(2)], true);
    let frames = [
        (true, 0),
        (true, 1),
        (false, 2),
        (true, 2),
        (true, 15),
        (true, 17),
    ];
    let counts = frames.map(|(is_reference, frame_num)| {
        let slice = h264_slice(is_reference, frame_num, &[Ue(0)]);
        order.read(&slice).unwrap().count
    });
    assert_eq!(counts, [0, 2, 3, 4, 30, 34]);
}

#[test]
fn h264_fields_have_their_own_counts() {
    // 4 bits of the count.
    let mut order = h264_order(&[Ue(0), Ue(0)], false);
    let field = |is_bottom: u32, count: u32| [Bits(2, 2 | is_bottom), Bits(4, count)];
    let slices = [
        h264_slice(true, 0, &[Bits(2, 2), Ue(0), Bits(4, 0)]),
        h264_slice(true, 1, &field(1, 1)),
        h264_slice(true, 1, &field(0, 8)),
        h264_slice(true, 1, &field(1, 9)),
        h264_slice(true, 2, &field(0, 1)),
    ];
    let pictures = slices.map(|slice| {
        let picture = order.read(&slice).unwrap();
        (picture.starts_sequence, picture.count)
    });
    let expected = [(true, 0), (false, 1), (false, 8), (false, 9), (false, 17)];
    assert_eq!(pictures, expected);
}

#[test]
fn headers_without_their_parameter_sets_say_nothing() {
    let slice = h264_slice(true, 0, &[Ue(0)]);
    assert_eq!(H264Order::default().read(&slice), None);
    assert_eq!(HevcOrder::default().read(&[0, 0, 1, 0x26, 1, 0xAF]), None);
    assert_eq!(VvcOrder::default().read(&[0, 0, 1, 0, 0x39, 0x80]), None);
}
