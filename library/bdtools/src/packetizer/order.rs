//! Presentation times for pictures that come without them, as in raw streams and AVI. They follow
//! from the picture order counts, which the submodules read from the slice headers.

mod h264;
mod hevc;
mod vvc;

use std::collections::VecDeque;

use super::{AvPacket, nal};

pub(super) use h264::H264Order;
pub(super) use hevc::HevcOrder;
pub(super) use vvc::VvcOrder;

/// The largest number of pictures that can come before one that is shown earlier: 16 frames of
/// two fields.
const MAX_REORDERED: usize = 32;

/// The place of a picture in the order of presentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Picture {
    /// Whether all previous pictures are shown before this one and those that follow.
    pub starts_sequence: bool,
    /// The picture order count, which is relative to the start of the sequence.
    pub count: i64,
}

/// Completes a count of which only the `bits` lowest bits are known, so that it is as close as
/// possible to the previous one.
fn complete_count(previous: i64, low: i64, bits: u32) -> i64 {
    let range = 1 << bits;
    let count = previous - previous.rem_euclid(range) + low;
    let distance = count - previous;
    if distance <= -range / 2 {
        count + range
    } else if distance > range / 2 {
        count - range
    } else {
        count
    }
}

/// The start of a unit, which is long enough for the wanted fields of a slice header.
fn slice_header(unit: &[u8]) -> Vec<u8> {
    nal::unescape(&unit[..unit.len().min(64)])
}

/// Holds pictures in decoding order until it is known when they are shown.
pub(super) struct Reorder {
    held: VecDeque<Held>,
    /// The decoding times of the pictures without a presentation time. The picture shown next
    /// gets the first one.
    slots: VecDeque<Option<i64>>,
    /// The end of the picture shown last.
    clock: i64,
    sequence: u64,
    default_duration: u64,
}

struct Held {
    packet: AvPacket,
    /// The number of the sequence and the picture order count.
    place: (u64, i64),
    pts: Option<i64>,
}

impl Reorder {
    pub(super) fn new(default_duration: u64) -> Self {
        Self {
            held: VecDeque::new(),
            slots: VecDeque::new(),
            clock: 0,
            sequence: 0,
            default_duration,
        }
    }

    /// Without `picture`, the packet is shown between those before and after it.
    pub(super) fn push(&mut self, packet: AvPacket, picture: Option<Picture>) {
        let picture = picture.unwrap_or(Picture {
            starts_sequence: true,
            count: 0,
        });
        self.sequence += u64::from(picture.starts_sequence);
        self.slots.push_back(packet.dts);
        self.held.push_back(Held {
            packet,
            place: (self.sequence, picture.count),
            pts: None,
        });
        if self.slots.len() > MAX_REORDERED {
            self.show_next();
        }
    }

    pub(super) fn flush(&mut self) {
        while !self.slots.is_empty() {
            self.show_next();
        }
    }

    fn show_next(&mut self) {
        let waiting = self.held.iter_mut().filter(|held| held.pts.is_none());
        let next = waiting.min_by_key(|held| held.place);
        if let (Some(next), Some(slot)) = (next, self.slots.pop_front()) {
            let pts = slot.unwrap_or(self.clock);
            let duration = next.packet.duration.unwrap_or(self.default_duration);
            let duration = i64::try_from(duration).unwrap_or(0);
            self.clock = pts.saturating_add(duration);
            next.pts = Some(pts);
        }
    }

    /// The next packet with both times.
    pub(super) fn pop(&mut self) -> Option<AvPacket> {
        self.held.front()?.pts?;
        // No picture from here on is shown earlier.
        let earliest = self.held.iter().filter_map(|held| held.pts).min();
        let Held { packet, pts, .. } = self.held.pop_front()?;
        Some(AvPacket {
            pts,
            dts: earliest,
            ..packet
        })
    }
}

#[cfg(test)]
mod tests;
