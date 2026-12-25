use super::super::packets::{packet, packet_raw};
use super::*;

/// Walks `chunks` and returns the PID of every packet with its payload. Payloads
/// of `skipped` are given up.
fn walk(chunks: &[&[u8]], skipped: Option<u16>) -> Vec<(u16, Vec<u8>)> {
    let mut walk = PacketWalk::new();
    let mut packets: Vec<(u16, Vec<u8>)> = Vec::new();
    for mut chunk in chunks.iter().copied() {
        while let Some(event) = walk.next(&mut chunk) {
            match event {
                PacketEvent::Packet => packets.push((walk.pid, Vec::new())),
                PacketEvent::UnitStart => {}
                PacketEvent::Payload(_) if skipped == Some(walk.pid) => walk.payload_skipped(),
                PacketEvent::Payload(payload) => {
                    packets.last_mut().unwrap().1.extend_from_slice(payload);
                }
            }
        }
    }
    packets
}

#[test]
fn a_chunk_may_end_anywhere_in_a_packet() {
    let mut payload = vec![9; 184];
    payload[..5].copy_from_slice(&[3, 0, 0, 0, 7]);
    let content = [
        packet(0x10, true, &[1; 184]),
        packet_raw(0x11, false, 3, &payload),
    ]
    .concat();
    let whole = walk(&[&content], None);
    assert_eq!(
        whole,
        [
            (0x10, vec![1; 184]),
            (0x11, [vec![7], vec![9; 179]].concat())
        ]
    );
    for cut in 1..content.len() {
        let (first, second) = content.split_at(cut);
        assert_eq!(walk(&[first, second], None), whole, "cut at {cut}");
    }
}

#[test]
fn the_arrival_timestamp_is_not_searched_for_the_sync_byte() {
    let mut content = packet(0x10, true, &[1; 184]);
    content[..4].fill(0x47);
    assert_eq!(walk(&[&content], None), [(0x10, vec![1; 184])]);
}

#[test]
fn garbage_between_packets_is_passed() {
    let mut content = packet(0x10, true, &[1; 184]);
    content.extend([0; 7]);
    content.extend(packet(0x11, true, &[2; 184]));
    assert_eq!(
        walk(&[&content], None),
        [(0x10, vec![1; 184]), (0x11, vec![2; 184])]
    );
}

#[test]
fn a_chunk_that_ends_in_a_skipped_payload_costs_two_bytes_of_synchronization() {
    let mut content = [packet(0x10, true, &[1; 184]), packet(0x11, true, &[2; 184])].concat();
    let intact = [(0x10, Vec::new()), (0x11, vec![2; 184])];
    // With a sync byte in the last two bytes of the timestamp the packet behind it
    // is misread, but only if the chunk ended in the skipped one.
    content[192 + 2] = 0x47;
    assert_eq!(walk(&[&content], Some(0x10)), intact);
    let (first, second) = content.split_at(100);
    assert_ne!(walk(&[first, second], Some(0x10)), intact);
    assert_eq!(walk(&[first, second], None)[1], intact[1]);
}
