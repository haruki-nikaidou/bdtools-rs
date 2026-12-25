//! The descriptors that lead from the anchor to the root directory.
//!
//! The anchor points to a sequence of descriptors that name the volume and its
//! partitions. The logical volume descriptor among them points to the file set
//! descriptor, and that one to the root directory.

use super::cs0::decode_dstring;
use super::tag::{
    Extent, ExtentAd, LbAddr, TAG_ANCHOR_VOLUME_POINTER, TAG_FILE_SET, TAG_LOGICAL_VOLUME,
    TAG_PARTITION, TAG_PRIMARY_VOLUME, TAG_VOLUME_DESCRIPTOR_POINTER, as_offset, expect_tag,
};
use crate::bytes::{read_u8, read_u16_le, read_u32_le};

/// Identifies the map of a metadata partition (UDF 2.2.10).
const METADATA_PARTITION_ID: &[u8; 23] = b"*UDF Metadata Partition";

/// Anchor volume descriptor pointer (3/10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Avdp {
    /// The volume descriptor sequence.
    pub(super) main: ExtentAd,
    /// A copy of it.
    pub(super) reserve: ExtentAd,
}

impl Avdp {
    pub(super) fn parse(buf: &[u8]) -> Option<Self> {
        expect_tag(buf, TAG_ANCHOR_VOLUME_POINTER)?;
        Some(Self {
            main: ExtentAd::parse(buf, 16)?,
            reserve: ExtentAd::parse(buf, 24)?,
        })
    }
}

/// Returns the volume identifier of a primary volume descriptor (3/10.1).
pub(super) fn parse_primary_volume(buf: &[u8]) -> Option<String> {
    expect_tag(buf, TAG_PRIMARY_VOLUME)?;
    Some(decode_dstring(buf.get(24..56)?))
}

/// Returns where a volume descriptor pointer (3/10.3) continues the sequence.
pub(super) fn parse_sequence_pointer(buf: &[u8]) -> Option<ExtentAd> {
    expect_tag(buf, TAG_VOLUME_DESCRIPTOR_POINTER)?;
    ExtentAd::parse(buf, 20)
}

/// Returns the root directory named by a file set descriptor (4/14.1).
pub(super) fn parse_file_set(buf: &[u8]) -> Option<LbAddr> {
    expect_tag(buf, TAG_FILE_SET)?;
    LbAddr::parse(buf, 404)
}

/// Partition descriptor (3/10.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PartitionDescriptor {
    pub(super) number: u16,
    /// First sector.
    pub(super) start: u32,
}

impl PartitionDescriptor {
    pub(super) fn parse(buf: &[u8]) -> Option<Self> {
        expect_tag(buf, TAG_PARTITION)?;
        Some(Self {
            number: read_u16_le(buf, 22)?,
            start: read_u32_le(buf, 188)?,
        })
    }
}

/// An entry of the logical volume's partition table (3/10.7). Its index is the
/// partition reference number that block addresses carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartitionMap {
    /// The partition with this number.
    Physical(u16),
    Metadata(MetadataMap),
    /// A kind Blu-ray discs do not use.
    Other,
}

/// The map of a metadata partition (UDF 2.2.10), whose blocks are those of a file
/// in a physical partition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MetadataMap {
    /// Number of the physical partition.
    pub(super) partition_number: u16,
    /// Block of the file entry of the metadata file.
    pub(super) main_file: u32,
    /// Block of the file entry of the copy.
    pub(super) mirror_file: u32,
}

impl PartitionMap {
    fn parse(map: &[u8]) -> Self {
        let physical = || Some(Self::Physical(read_u16_le(map, 4)?));
        let metadata = || {
            Some(Self::Metadata(MetadataMap {
                partition_number: read_u16_le(map, 38)?,
                main_file: read_u32_le(map, 40)?,
                mirror_file: read_u32_le(map, 44)?,
            }))
        };
        let parsed = match map.first() {
            Some(1) => physical(),
            Some(2) if map.get(5..28) == Some(METADATA_PARTITION_ID) => metadata(),
            _ => None,
        };
        parsed.unwrap_or(Self::Other)
    }
}

/// Parses at most `count` maps. Each starts with its type and its length.
fn parse_partition_maps(table: &[u8], count: u32) -> Vec<PartitionMap> {
    let mut maps = Vec::new();
    let mut rest = table;
    for _ in 0..count {
        let len = usize::from(read_u8(rest, 1).unwrap_or(0));
        let Some((map, next)) = rest.split_at_checked(len) else {
            break;
        };
        if map.is_empty() {
            break;
        }
        maps.push(PartitionMap::parse(map));
        rest = next;
    }
    maps
}

/// Logical volume descriptor (3/10.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Lvd {
    /// The volume label.
    pub(super) identifier: String,
    /// Size of a logical block in bytes.
    pub(super) block_size: u32,
    /// Where the file set descriptor is.
    pub(super) file_set: Extent,
    pub(super) partition_maps: Vec<PartitionMap>,
}

impl Lvd {
    pub(super) fn parse(buf: &[u8]) -> Option<Self> {
        expect_tag(buf, TAG_LOGICAL_VOLUME)?;
        let table_len = as_offset(read_u32_le(buf, 264)?);
        let map_count = read_u32_le(buf, 268)?;
        let table = buf.get(440..)?;
        Some(Self {
            identifier: decode_dstring(buf.get(84..212)?),
            block_size: read_u32_le(buf, 212)?,
            file_set: Extent::parse_long(buf, 248)?,
            partition_maps: parse_partition_maps(&table[..table_len.min(table.len())], map_count),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tag::ExtentKind;
    use super::super::testing::{descriptor, put};
    use super::*;

    /// Asserts that `parse` needs the tag `identifier` and exactly `needed` bytes.
    fn assert_needs<T>(identifier: u16, needed: usize, parse: impl Fn(&[u8]) -> Option<T>) {
        let full = descriptor(identifier);
        assert!(parse(&full[..needed]).is_some());
        for len in 0..needed {
            assert!(parse(&full[..len]).is_none(), "{len} of {needed} bytes");
        }
        assert!(parse(&descriptor(identifier + 100)).is_none());
    }

    #[test]
    fn anchor_parses_both_sequences() {
        let mut buf = descriptor(TAG_ANCHOR_VOLUME_POINTER);
        put(&mut buf, 16, &32_u32.to_le_bytes());
        put(&mut buf, 20, &0x20_u32.to_le_bytes());
        put(&mut buf, 24, &16_u32.to_le_bytes());
        put(&mut buf, 28, &0x40_u32.to_le_bytes());
        let extent = |length, location| ExtentAd { length, location };
        let expected = Avdp {
            main: extent(32, 0x20),
            reserve: extent(16, 0x40),
        };
        assert_eq!(Avdp::parse(&buf), Some(expected));
        assert_needs(TAG_ANCHOR_VOLUME_POINTER, 32, Avdp::parse);
    }

    #[test]
    fn primary_volume_parses_the_identifier() {
        let mut buf = descriptor(TAG_PRIMARY_VOLUME);
        put(&mut buf, 24, &[8, b'D', b'I', b'S', b'C']);
        put(&mut buf, 55, &[5]);
        assert_eq!(parse_primary_volume(&buf).as_deref(), Some("DISC"));
        assert_needs(TAG_PRIMARY_VOLUME, 56, parse_primary_volume);
    }

    #[test]
    fn sequence_pointer_parses_the_next_extent() {
        let mut buf = descriptor(TAG_VOLUME_DESCRIPTOR_POINTER);
        put(&mut buf, 20, &2048_u32.to_le_bytes());
        put(&mut buf, 24, &0x90_u32.to_le_bytes());
        let expected = ExtentAd {
            length: 2048,
            location: 0x90,
        };
        assert_eq!(parse_sequence_pointer(&buf), Some(expected));
        assert_needs(TAG_VOLUME_DESCRIPTOR_POINTER, 28, parse_sequence_pointer);
    }

    #[test]
    fn file_set_parses_the_root_directory() {
        let mut buf = descriptor(TAG_FILE_SET);
        put(&mut buf, 400, &0x800_u32.to_le_bytes());
        put(&mut buf, 404, &0x10_u32.to_le_bytes());
        put(&mut buf, 408, &1_u16.to_le_bytes());
        let expected = LbAddr {
            partition: 1,
            block: 0x10,
        };
        assert_eq!(parse_file_set(&buf), Some(expected));
        assert_needs(TAG_FILE_SET, 410, parse_file_set);
    }

    #[test]
    fn partition_parses_number_and_start() {
        let mut buf = descriptor(TAG_PARTITION);
        put(&mut buf, 22, &7_u16.to_le_bytes());
        put(&mut buf, 188, &0x120_u32.to_le_bytes());
        let expected = PartitionDescriptor {
            number: 7,
            start: 0x120,
        };
        assert_eq!(PartitionDescriptor::parse(&buf), Some(expected));
        assert_needs(TAG_PARTITION, 192, PartitionDescriptor::parse);
    }

    #[test]
    fn logical_volume_parses_label_block_size_file_set_and_maps() {
        let mut buf = descriptor(TAG_LOGICAL_VOLUME);
        put(&mut buf, 84, &[8, b'M', b'y', b'D', b'i', b's', b'c']);
        put(&mut buf, 211, &[7]);
        put(&mut buf, 212, &2048_u32.to_le_bytes());
        put(&mut buf, 248, &0x800_u32.to_le_bytes());
        put(&mut buf, 252, &0x100_u32.to_le_bytes());
        put(&mut buf, 256, &0_u16.to_le_bytes());
        put(&mut buf, 264, &70_u32.to_le_bytes());
        put(&mut buf, 268, &2_u32.to_le_bytes());
        put(&mut buf, 440, &[1, 6, 0, 0, 0, 0]);
        put(&mut buf, 446, &[2, 64]);
        put(&mut buf, 446 + 5, METADATA_PARTITION_ID);
        put(&mut buf, 446 + 38, &0_u16.to_le_bytes());
        put(&mut buf, 446 + 40, &0x50_u32.to_le_bytes());
        put(&mut buf, 446 + 44, &0x51_u32.to_le_bytes());
        let expected = Lvd {
            identifier: "MyDisc".to_owned(),
            block_size: 2048,
            file_set: Extent {
                partition: Some(0),
                block: 0x100,
                length: 0x800,
                kind: ExtentKind::Recorded,
            },
            partition_maps: vec![
                PartitionMap::Physical(0),
                PartitionMap::Metadata(MetadataMap {
                    partition_number: 0,
                    main_file: 0x50,
                    mirror_file: 0x51,
                }),
            ],
        };
        assert_eq!(Lvd::parse(&buf), Some(expected));
        assert_needs(TAG_LOGICAL_VOLUME, 440, Lvd::parse);
    }

    #[test]
    fn partition_maps_skip_unknown_kinds_and_stop_at_a_truncated_one() {
        let mut table = [0; 64 + 6 + 1];
        put(&mut table, 0, &[2, 64]);
        put(&mut table, 64, &[9, 6]);
        put(&mut table, 70, &[1]);
        assert_eq!(
            parse_partition_maps(&table, 3),
            [PartitionMap::Other, PartitionMap::Other]
        );
        assert_eq!(parse_partition_maps(&[1, 0, 0, 0], 5), []);
        assert_eq!(parse_partition_maps(&[], 4), []);
        assert_eq!(parse_partition_maps(&[1, 6, 0, 0], 1), []);
    }

    #[test]
    fn partition_maps_too_short_for_their_kind_are_unknown() {
        let mut metadata = [0; 40];
        put(&mut metadata, 0, &[2, 40]);
        put(&mut metadata, 5, METADATA_PARTITION_ID);
        assert_eq!(parse_partition_maps(&metadata, 1), [PartitionMap::Other]);
        assert_eq!(parse_partition_maps(&[1, 3, 0], 1), [PartitionMap::Other]);
    }
}
