//! File identifier descriptors, the entries of a directory (4/14.4).

use super::cs0::decode_dchars;
use super::tag::{Extent, LbAddr, TAG_FILE_IDENTIFIER, tag_identifier};
use crate::bytes::{read_u8, read_u16_le};

const DELETED: u8 = 0x04;
const PARENT: u8 = 0x08;

/// The length of the fields in front of the name.
const HEADER_LEN: usize = 38;

/// One name in a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Fid {
    /// Bit flags: hidden, directory, deleted, parent.
    characteristics: u8,
    /// Where the file entry is.
    pub(super) entry: LbAddr,
    /// Empty for the parent directory.
    pub(super) name: String,
}

impl Fid {
    /// Parses the descriptor at `offset` and returns the offset of the next one.
    fn parse(buf: &[u8], offset: usize) -> Option<(Self, usize)> {
        if tag_identifier(buf, offset)? != TAG_FILE_IDENTIFIER {
            return None;
        }
        let descriptor = buf.get(offset..)?;
        let characteristics = read_u8(descriptor, 18)?;
        let name_len = usize::from(read_u8(descriptor, 19)?);
        let icb = Extent::parse_long(descriptor, 20)?;
        let implementation_use = usize::from(read_u16_le(descriptor, 36)?);
        let name_start = HEADER_LEN + implementation_use;
        let name_end = name_start + name_len;
        let fid = Self {
            characteristics,
            entry: LbAddr {
                partition: icb.partition?,
                block: icb.block,
            },
            name: decode_dchars(descriptor.get(name_start..name_end)?),
        };
        Some((fid, offset + name_end.next_multiple_of(4)))
    }

    /// Whether this is the link to the parent directory.
    pub(super) fn is_parent(&self) -> bool {
        self.characteristics & PARENT != 0
    }

    pub(super) fn is_deleted(&self) -> bool {
        self.characteristics & DELETED != 0
    }
}

/// Parses the descriptors of a directory up to the first that is none, which is
/// the padding or the end of the data.
pub(super) fn parse_directory(data: &[u8]) -> Vec<Fid> {
    let mut fids = Vec::new();
    let mut offset = 0;
    while let Some((fid, next)) = Fid::parse(data, offset) {
        fids.push(fid);
        offset = next;
    }
    fids
}

#[cfg(test)]
mod tests {
    use super::super::testing::{fid, fid_bytes, fix_tag, put};
    use super::*;

    #[test]
    fn parses_directory_child_with_latin1_name() {
        let buf = fid(0x02, "BDMV", 0x12, 0);
        let (parsed, next) = Fid::parse(&buf, 0).unwrap();
        assert_eq!(parsed.name, "BDMV");
        assert_eq!(parsed.characteristics, 0x02);
        assert!(!parsed.is_parent());
        assert!(!parsed.is_deleted());
        assert_eq!(
            parsed.entry,
            LbAddr {
                partition: 0,
                block: 0x12
            }
        );
        assert_eq!((next, buf.len()), (44, 44));
    }

    #[test]
    fn parses_utf16_name_after_implementation_use() {
        let buf = fid_bytes(0x00, &[16, 0x00, b'A', 0x00, 0xE9], 4, 0x20, 1);
        let (parsed, _) = Fid::parse(&buf, 0).unwrap();
        assert_eq!(parsed.name, "Aé");
        assert_eq!(
            parsed.entry,
            LbAddr {
                partition: 1,
                block: 0x20
            }
        );
    }

    #[test]
    fn flags_decode() {
        let (all, _) = Fid::parse(&fid(0x0F, "", 0, 0), 0).unwrap();
        assert!(all.is_deleted());
        assert!(all.is_parent());
        assert_eq!(all.name, "");
        let (none, _) = Fid::parse(&fid(0x00, "X", 0, 0), 0).unwrap();
        assert!(!none.is_deleted());
        assert!(!none.is_parent());
    }

    #[test]
    fn rejects_wrong_tag() {
        let mut buf = fid(0x02, "X", 0, 0);
        put(&mut buf, 0, &261_u16.to_le_bytes());
        fix_tag(&mut buf, 0);
        assert_eq!(Fid::parse(&buf, 0), None);
    }

    #[test]
    fn rejects_every_truncation() {
        let full = fid(0x02, "BDMV", 0x10, 0);
        for len in 0..43 {
            assert_eq!(Fid::parse(&full[..len], 0), None, "{len}");
        }
        assert!(Fid::parse(&full, 0).is_some());
        assert_eq!(Fid::parse(&full, usize::MAX), None);
    }

    #[test]
    fn directory_lists_parent_then_children_up_to_the_padding() {
        let mut dir = fid(0x0A, "", 0x05, 0);
        dir.extend(fid(0x02, "BDMV", 0x12, 0));
        dir.extend(fid(0x00, "MOVIE", 0x40, 0));
        dir.extend([0; 8]);
        let fids = parse_directory(&dir);
        assert!(fids[0].is_parent());
        let children: Vec<_> = fids
            .iter()
            .map(|fid| (fid.name.as_str(), fid.entry.block))
            .collect();
        assert_eq!(children, [("", 0x05), ("BDMV", 0x12), ("MOVIE", 0x40)]);
    }

    #[test]
    fn directory_ends_with_its_data() {
        assert!(parse_directory(&[]).is_empty());
        let fids = parse_directory(&fid(0x02, "A", 1, 0));
        assert_eq!(fids.len(), 1);
        assert_eq!(fids[0].name, "A");
    }
}
