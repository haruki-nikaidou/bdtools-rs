//! The descriptor tag and the address types that all other structures use.

use crate::bytes::{read_u16_le, read_u32_le};

pub(super) const TAG_PRIMARY_VOLUME: u16 = 1;
pub(super) const TAG_ANCHOR_VOLUME_POINTER: u16 = 2;
pub(super) const TAG_VOLUME_DESCRIPTOR_POINTER: u16 = 3;
pub(super) const TAG_PARTITION: u16 = 5;
pub(super) const TAG_LOGICAL_VOLUME: u16 = 6;
pub(super) const TAG_TERMINATING: u16 = 8;
pub(super) const TAG_FILE_SET: u16 = 256;
pub(super) const TAG_FILE_IDENTIFIER: u16 = 257;
pub(super) const TAG_ALLOCATION_EXTENT: u16 = 258;
pub(super) const TAG_FILE_ENTRY: u16 = 261;
pub(super) const TAG_EXTENDED_FILE_ENTRY: u16 = 266;

const TAG_LEN: usize = 16;
const CHECKSUM_OFFSET: usize = 4;

/// Reads the identifier of the descriptor tag at `offset` (3/7.2). `None` unless
/// the tag's checksum, the sum of its other bytes, is right.
///
/// The CRC over the descriptor's body is not checked.
pub(super) fn tag_identifier(buf: &[u8], offset: usize) -> Option<u16> {
    let tag: &[u8; TAG_LEN] = buf.get(offset..)?.first_chunk()?;
    let checksum = tag[CHECKSUM_OFFSET];
    let sum = tag.iter().fold(0_u8, |sum, &byte| sum.wrapping_add(byte));
    (sum.wrapping_sub(checksum) == checksum).then_some(u16::from_le_bytes([tag[0], tag[1]]))
}

/// `Some` when `buf` starts with a tag of this identifier.
pub(super) fn expect_tag(buf: &[u8], identifier: u16) -> Option<()> {
    (tag_identifier(buf, 0)? == identifier).then_some(())
}

/// Takes a 32-bit length or position as an index. One that does not fit fails
/// the bounds check of the read it is used for.
pub(super) fn as_offset(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// `extent_ad` (3/7.1): a range of absolute sectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ExtentAd {
    /// Length in bytes.
    pub(super) length: u32,
    /// First sector.
    pub(super) location: u32,
}

impl ExtentAd {
    pub(super) fn parse(buf: &[u8], offset: usize) -> Option<Self> {
        Some(Self {
            length: read_u32_le(buf, offset)?,
            location: read_u32_le(buf, offset.saturating_add(4))?,
        })
    }
}

/// `lb_addr` (4/7.1): a logical block of a partition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LbAddr {
    /// Partition reference number, the index of the partition's map.
    pub(super) partition: u16,
    pub(super) block: u32,
}

impl LbAddr {
    pub(super) fn parse(buf: &[u8], offset: usize) -> Option<Self> {
        Some(Self {
            block: read_u32_le(buf, offset)?,
            partition: read_u16_le(buf, offset.saturating_add(4))?,
        })
    }
}

/// What an extent holds, the top two bits of its length field (4/14.14.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtentKind {
    /// Data.
    Recorded,
    /// Allocated space without data, which reads as zeros.
    Allocated,
    /// A hole, which reads as zeros.
    Unallocated,
    /// More allocation descriptors of the same file.
    Continuation,
}

/// A run of logical blocks (4/14.14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    /// `None` means the partition of the file entry that lists the extent.
    pub(super) partition: Option<u16>,
    /// First block.
    pub(super) block: u32,
    /// Length in bytes, below 2^30.
    pub(super) length: u32,
    pub(super) kind: ExtentKind,
}

impl Extent {
    pub(super) const SHORT_LEN: usize = 8;
    pub(super) const LONG_LEN: usize = 16;
    pub(super) const EXTENDED_LEN: usize = 20;

    /// Parses a `short_ad` (4/14.14.1).
    pub(super) fn parse_short(buf: &[u8], offset: usize) -> Option<Self> {
        let raw_length = read_u32_le(buf, offset)?;
        let block = read_u32_le(buf, offset.saturating_add(4))?;
        Some(Self::new(raw_length, block, None))
    }

    /// Parses a `long_ad` (4/14.14.2). Its last six bytes are not needed.
    pub(super) fn parse_long(buf: &[u8], offset: usize) -> Option<Self> {
        Self::parse_located(buf, offset, 4)
    }

    /// Parses an `ext_ad` (4/14.14.3).
    pub(super) fn parse_extended(buf: &[u8], offset: usize) -> Option<Self> {
        Self::parse_located(buf, offset, 12)
    }

    fn parse_located(buf: &[u8], offset: usize, location: usize) -> Option<Self> {
        let raw_length = read_u32_le(buf, offset)?;
        let start = LbAddr::parse(buf, offset.saturating_add(location))?;
        Some(Self::new(raw_length, start.block, Some(start.partition)))
    }

    fn new(raw_length: u32, block: u32, partition: Option<u16>) -> Self {
        Self {
            partition,
            block,
            length: raw_length & 0x3FFF_FFFF,
            kind: match raw_length >> 30 {
                0 => ExtentKind::Recorded,
                1 => ExtentKind::Allocated,
                2 => ExtentKind::Unallocated,
                _ => ExtentKind::Continuation,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::fix_tag;
    use super::*;

    /// A tag with the given bytes and the checksum they need.
    fn tag(mut bytes: [u8; 16]) -> [u8; 16] {
        fix_tag(&mut bytes, 0);
        bytes
    }

    #[test]
    fn tag_parses_with_valid_checksum_at_any_offset() {
        let first = tag([2, 0, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(tag_identifier(&first, 0), Some(TAG_ANCHOR_VOLUME_POINTER));
        let mut buf = vec![0xAA; 5];
        buf.extend(tag([6, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 9, 0, 0, 0]));
        assert_eq!(tag_identifier(&buf, 5), Some(TAG_LOGICAL_VOLUME));
    }

    #[test]
    fn tag_rejects_bad_checksum_and_short_buffers() {
        let mut bad = tag([6, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        bad[0] += 1;
        assert_eq!(tag_identifier(&bad, 0), None);
        let good = tag([2, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(tag_identifier(&good[..15], 0), None);
        assert_eq!(tag_identifier(&good, usize::MAX), None);
    }

    #[test]
    fn expect_tag_requires_the_named_identifier() {
        let anchor = tag([2, 0, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(expect_tag(&anchor, TAG_ANCHOR_VOLUME_POINTER), Some(()));
        assert_eq!(expect_tag(&anchor, TAG_LOGICAL_VOLUME), None);
        assert_eq!(expect_tag(&[], TAG_ANCHOR_VOLUME_POINTER), None);
    }

    #[test]
    fn extent_ad_parses_length_and_location() {
        let buf = [0x00, 0x08, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00];
        let expected = ExtentAd {
            length: 0x0800,
            location: 0x20,
        };
        assert_eq!(ExtentAd::parse(&buf, 0), Some(expected));
        assert_eq!(ExtentAd::parse(&buf, 1), None);
    }

    #[test]
    fn lb_addr_parses_block_and_partition() {
        let buf = [0x10, 0x00, 0x00, 0x00, 0x02, 0x00];
        let expected = LbAddr {
            partition: 2,
            block: 0x10,
        };
        assert_eq!(LbAddr::parse(&buf, 0), Some(expected));
        assert_eq!(LbAddr::parse(&buf, 1), None);
    }

    #[test]
    fn long_ad_splits_length_and_type() {
        let buf = [0x00, 0x08, 0x00, 0x40, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00];
        let expected = Extent {
            partition: Some(0),
            block: 0x30,
            length: 0x0800,
            kind: ExtentKind::Allocated,
        };
        assert_eq!(Extent::parse_long(&buf, 0), Some(expected));
        assert_eq!(Extent::parse_long(&buf, 5), None);
    }

    #[test]
    fn short_ad_splits_length_and_type() {
        let buf = [0x00, 0x10, 0x00, 0xC0, 0x40, 0x00, 0x00, 0x00];
        let expected = Extent {
            partition: None,
            block: 0x40,
            length: 0x1000,
            kind: ExtentKind::Continuation,
        };
        assert_eq!(Extent::parse_short(&buf, 0), Some(expected));
        assert_eq!(Extent::parse_short(&buf, 1), None);
    }

    #[test]
    fn addresses_parse_only_when_fully_present() {
        let buf = [0x11; 18];
        for len in 0..buf.len() {
            let cut = &buf[..len];
            assert_eq!(ExtentAd::parse(cut, 0).is_some(), len >= 8, "{len}");
            assert_eq!(LbAddr::parse(cut, 0).is_some(), len >= 6, "{len}");
            assert_eq!(Extent::parse_short(cut, 0).is_some(), len >= 8, "{len}");
            assert_eq!(Extent::parse_long(cut, 0).is_some(), len >= 10, "{len}");
            assert_eq!(Extent::parse_extended(cut, 0).is_some(), len >= 18, "{len}");
        }
        assert_eq!(ExtentAd::parse(&buf, usize::MAX), None);
        assert_eq!(LbAddr::parse(&buf, usize::MAX), None);
        assert_eq!(Extent::parse_short(&buf, usize::MAX), None);
        assert_eq!(Extent::parse_long(&buf, usize::MAX), None);
    }

    #[test]
    fn extent_kind_covers_all_four_types() {
        let kind = |raw| Extent::new(raw, 0, None).kind;
        assert_eq!(kind(0x0000_0000), ExtentKind::Recorded);
        assert_eq!(kind(0x4000_0000), ExtentKind::Allocated);
        assert_eq!(kind(0x8000_0000), ExtentKind::Unallocated);
        assert_eq!(kind(0xC000_0000), ExtentKind::Continuation);
        assert_eq!(kind(0x3FFF_FFFF), ExtentKind::Recorded);
    }
}
