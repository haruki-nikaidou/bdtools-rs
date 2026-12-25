//! Walk over the source packets of a stream file.
//!
//! A source packet is a 4-byte arrival timestamp and a 188-byte transport packet:
//! sync byte, 3 bytes of header, an optional adaptation field and the payload.
//! Nothing is stored; the walk hands out the parts of a chunk as it passes them.

/// Size of the arrival timestamp.
const TIMESTAMP_LENGTH: u8 = 4;

const SYNC_BYTE: u8 = 0x47;

/// Bytes of a transport packet behind the sync byte.
const PACKET_LENGTH: u8 = 187;

/// What the walk came across. The packet it belongs to is
/// [`PacketWalk::pid`]'s.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PacketEvent<'c> {
    /// A packet whose PID is known.
    Packet,
    /// The packet starts a payload unit; its payload has not been reached.
    UnitStart,
    /// The payload, or the part of it that is in this chunk. Never empty.
    Payload(&'c [u8]),
}

enum Stage {
    /// Before the sync byte, with this much of the arrival timestamp to pass.
    Sync {
        timestamp_left: u8,
    },
    /// In the header, with this many bytes to read.
    Header {
        left: u8,
    },
    AdaptationLength,
    Adaptation {
        left: u8,
    },
    Payload,
}

const NEXT_PACKET: Stage = Stage::Sync {
    timestamp_left: TIMESTAMP_LENGTH,
};

/// Position in the packets of a file. It carries over from chunk to chunk.
pub(super) struct PacketWalk {
    stage: Stage,
    /// Bytes to the end of the transport packet.
    left: u8,
    unit_start: bool,
    pub(super) pid: u16,
    pub(super) is_scrambled: bool,
    /// Set when a packet of any PID has an adaptation field. The assembly of a
    /// payload unit without a length takes it as the mark of the unit's end and
    /// clears it.
    pub(super) adaptation_seen: bool,
}

impl PacketWalk {
    pub(super) const fn new() -> Self {
        Self {
            stage: NEXT_PACKET,
            left: 0,
            unit_start: false,
            pid: 0,
            is_scrambled: false,
            adaptation_seen: false,
        }
    }

    /// Moves to the next event, taking the bytes up to it from the front of
    /// `chunk`; `None` when the chunk is used up.
    pub(super) fn next<'c>(&mut self, chunk: &mut &'c [u8]) -> Option<PacketEvent<'c>> {
        while let Some((&byte, rest)) = chunk.split_first() {
            match self.stage {
                Stage::Sync { timestamp_left: 0 } => {
                    *chunk = rest;
                    if byte == SYNC_BYTE {
                        self.left = PACKET_LENGTH;
                        self.stage = Stage::Header { left: 3 };
                    }
                }
                Stage::Sync { timestamp_left } => {
                    *chunk = rest;
                    self.stage = Stage::Sync {
                        timestamp_left: timestamp_left - 1,
                    };
                }
                Stage::Header { left } => {
                    *chunk = rest;
                    self.left -= 1;
                    self.stage = Stage::Header { left: left - 1 };
                    match left {
                        3 => {
                            self.unit_start = byte & 0x40 != 0;
                            self.pid = u16::from(byte & 0x1F) << 8;
                        }
                        2 => {
                            self.pid |= u16::from(byte);
                            return Some(PacketEvent::Packet);
                        }
                        _ => {
                            self.is_scrambled = byte & 0xC0 != 0;
                            self.stage = if byte & 0x20 != 0 {
                                Stage::AdaptationLength
                            } else {
                                Stage::Payload
                            };
                            if self.unit_start {
                                return Some(PacketEvent::UnitStart);
                            }
                        }
                    }
                }
                Stage::AdaptationLength => {
                    *chunk = rest;
                    self.left -= 1;
                    self.adaptation_seen = true;
                    // A length that is too long must not reach into the next packet.
                    self.stage = Stage::Adaptation {
                        left: byte.min(self.left),
                    };
                }
                Stage::Adaptation { left: 0 } => self.stage = Stage::Payload,
                Stage::Adaptation { left } => {
                    let passed = self.take(chunk, left).len();
                    self.stage = Stage::Adaptation {
                        left: left - passed as u8,
                    };
                }
                Stage::Payload if self.left == 0 => self.stage = NEXT_PACKET,
                Stage::Payload => return Some(PacketEvent::Payload(self.take(chunk, self.left))),
            }
        }
        None
    }

    /// Takes `length` bytes of the packet, or what the chunk has of them.
    fn take<'c>(&mut self, chunk: &mut &'c [u8], length: u8) -> &'c [u8] {
        let (taken, rest) = chunk.split_at(chunk.len().min(usize::from(length)));
        *chunk = rest;
        self.left -= taken.len() as u8;
        taken
    }

    /// To be called for a payload that nobody reads.
    ///
    /// When the chunk ends inside such a packet, the walk continues up to two bytes
    /// before the packet's end. This is a defect of the original BDInfo that shows
    /// in the report: the search for the next sync byte then covers the last two
    /// bytes of the arrival timestamp, and where one is `0x47` the packets that
    /// follow are misread.
    pub(super) const fn payload_skipped(&mut self) {
        self.left = self.left.saturating_sub(2);
    }
}

#[cfg(test)]
mod tests;
