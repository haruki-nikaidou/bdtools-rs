//! File entries: the size of a file and where its data is.

use super::tag::{
    Extent, TAG_ALLOCATION_EXTENT, TAG_EXTENDED_FILE_ENTRY, TAG_FILE_ENTRY, as_offset, expect_tag,
    tag_identifier,
};
use crate::bytes::{read_u8, read_u16_le, read_u32_le, read_u64_le};

const FILE_TYPE_DIRECTORY: u8 = 4;

/// The only ICB strategy (4/14.6.2) a file entry stands for itself in. UDF also
/// allows 4096, a chain of entries, which no Blu-ray uses.
const STRATEGY_DIRECT: u16 = 4;

/// How allocation descriptors are stored, the low three bits of the ICB flags
/// (4/14.6.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AllocationForm {
    /// `short_ad`, in the partition of the file entry.
    Short,
    /// `long_ad`, each with its own partition.
    Long,
    /// `ext_ad`.
    Extended,
}

/// The data of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FileData {
    /// Stored inside the file entry.
    Embedded(Vec<u8>),
    /// Stored in extents, which may continue elsewhere in the same form.
    Extents(AllocationForm, Vec<Extent>),
    /// Addressed in a way the standard does not define.
    Unknown,
}

/// A file entry (4/14.9) or extended file entry (4/14.17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileEntry {
    pub(super) file_type: u8,
    /// Size of the file in bytes.
    pub(super) length: u64,
    pub(super) data: FileData,
}

impl FileEntry {
    pub(super) fn parse(buf: &[u8]) -> Option<Self> {
        // The two forms differ in where the lengths of the extended attributes
        // and of the allocation descriptors are, and both areas follow them.
        let lengths = match tag_identifier(buf, 0)? {
            TAG_FILE_ENTRY => 168,
            TAG_EXTENDED_FILE_ENTRY => 208,
            _ => return None,
        };
        if read_u16_le(buf, 20)? != STRATEGY_DIRECT {
            return None;
        }
        let file_type = read_u8(buf, 27)?;
        let flags = read_u16_le(buf, 34)?;
        let length = read_u64_le(buf, 56)?;
        let attributes_len = as_offset(read_u32_le(buf, lengths)?);
        let descriptors_len = as_offset(read_u32_le(buf, lengths + 4)?);
        let start = (lengths + 8).saturating_add(attributes_len);
        let area = buf.get(start..start.saturating_add(descriptors_len))?;
        let extents = |form| FileData::Extents(form, parse_extents(area, form));
        Some(Self {
            file_type,
            length,
            data: match flags & 0x7 {
                0 => extents(AllocationForm::Short),
                1 => extents(AllocationForm::Long),
                2 => extents(AllocationForm::Extended),
                3 => FileData::Embedded(area.to_vec()),
                _ => FileData::Unknown,
            },
        })
    }

    pub(super) fn is_directory(&self) -> bool {
        self.file_type == FILE_TYPE_DIRECTORY
    }
}

/// Parses the extents in a block that continues the list of a file entry. The
/// block must be an allocation extent descriptor (4/14.5).
pub(super) fn parse_continuation(block: &[u8], form: AllocationForm) -> Option<Vec<Extent>> {
    expect_tag(block, TAG_ALLOCATION_EXTENT)?;
    let length = as_offset(read_u32_le(block, 20)?);
    let area = block.get(24..)?;
    Some(parse_extents(&area[..length.min(area.len())], form))
}

/// Parses allocation descriptors up to one of length zero, which ends the list
/// (4/12.1), or to the end of the area.
fn parse_extents(area: &[u8], form: AllocationForm) -> Vec<Extent> {
    let mut extents = Vec::new();
    let mut offset = 0;
    loop {
        let (extent, len) = match form {
            AllocationForm::Short => (Extent::parse_short(area, offset), Extent::SHORT_LEN),
            AllocationForm::Long => (Extent::parse_long(area, offset), Extent::LONG_LEN),
            AllocationForm::Extended => {
                (Extent::parse_extended(area, offset), Extent::EXTENDED_LEN)
            }
        };
        match extent {
            Some(extent) if extent.length > 0 => extents.push(extent),
            _ => return extents,
        }
        offset += len;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tag::{ExtentKind, TAG_FILE_IDENTIFIER};
    use super::super::testing::{aed, fe, fix_tag, lad, put, sad};
    use super::*;

    fn recorded(partition: Option<u16>, block: u32, length: u32) -> Extent {
        Extent {
            partition,
            block,
            length,
            kind: ExtentKind::Recorded,
        }
    }

    fn extents_of(entry: &[u8]) -> Vec<Extent> {
        match FileEntry::parse(entry).unwrap().data {
            FileData::Extents(_, extents) => extents,
            data => panic!("{data:?} is not a list of extents"),
        }
    }

    #[test]
    fn flags_select_the_form_of_the_data() {
        let extents = |form| FileData::Extents(form, Vec::new());
        for (flags, expected) in [
            (0, extents(AllocationForm::Short)),
            (1, extents(AllocationForm::Long)),
            (2, extents(AllocationForm::Extended)),
            (3, FileData::Embedded(Vec::new())),
            (4, FileData::Unknown),
            (0x0108, extents(AllocationForm::Short)),
        ] {
            let entry = FileEntry::parse(&fe(261, 5, flags, 0, &[])).unwrap();
            assert_eq!(entry.data, expected, "{flags}");
            assert_eq!(entry.file_type, 5);
        }
    }

    #[test]
    fn rejects_a_non_direct_strategy() {
        for strategy in [0_u16, 1, 4096, u16::MAX] {
            let mut buf = fe(261, 5, 0, 0, &[]);
            put(&mut buf, 20, &strategy.to_le_bytes());
            assert_eq!(FileEntry::parse(&buf), None, "strategy {strategy}");
        }
    }

    #[test]
    fn short_extents_end_at_a_terminator() {
        let ads = [sad(0, 0x800, 0x10), sad(0, 0x800, 0x11), sad(0, 0, 0)].concat();
        let buf = fe(261, 4, 0, 4096, &ads);
        let entry = FileEntry::parse(&buf).unwrap();
        assert!(entry.is_directory());
        assert_eq!(entry.length, 4096);
        assert_eq!(
            extents_of(&buf),
            [recorded(None, 0x10, 0x800), recorded(None, 0x11, 0x800)]
        );
    }

    #[test]
    fn short_extents_end_with_the_area() {
        let buf = fe(261, 5, 0, 0, &sad(0, 0x1000, 0x20));
        assert!(!FileEntry::parse(&buf).unwrap().is_directory());
        assert_eq!(extents_of(&buf), [recorded(None, 0x20, 0x1000)]);
    }

    #[test]
    fn long_extents_carry_their_partition() {
        let buf = fe(261, 5, 1, 0, &lad(0, 0x800, 0x30, 2));
        assert_eq!(extents_of(&buf), [recorded(Some(2), 0x30, 0x800)]);
    }

    /// An `ext_ad` of 0x800 bytes at block 0x44 of partition 1.
    fn extended_ad() -> [u8; 20] {
        let mut ad = [0; 20];
        put(&mut ad, 0, &0x800_u32.to_le_bytes());
        put(&mut ad, 12, &0x44_u32.to_le_bytes());
        put(&mut ad, 16, &1_u16.to_le_bytes());
        ad
    }

    #[test]
    fn extended_extents_have_the_location_after_two_more_lengths() {
        let buf = fe(261, 5, 2, 0, &extended_ad());
        assert_eq!(extents_of(&buf), [recorded(Some(1), 0x44, 0x800)]);
        // Cut in the middle of the location.
        assert_eq!(extents_of(&fe(261, 5, 2, 0, &extended_ad()[..14])), []);
    }

    #[test]
    fn embedded_data_is_the_descriptor_area() {
        let data = [0xDE, 0xAD, 0xBE, 0xEF, 0x42];
        let entry = FileEntry::parse(&fe(261, 4, 3, 5, &data)).unwrap();
        assert_eq!(entry.data, FileData::Embedded(data.to_vec()));
    }

    #[test]
    fn extended_file_entry_uses_its_own_offsets() {
        // Four bytes of extended attributes lie in front of the descriptor.
        let mut buf = fe(266, 5, 0, 9000, &[]);
        put(&mut buf, 208, &4_u32.to_le_bytes());
        put(&mut buf, 212, &8_u32.to_le_bytes());
        put(&mut buf, 220, &sad(0, 0x900, 0x55));
        assert_eq!(FileEntry::parse(&buf).unwrap().length, 9000);
        assert_eq!(extents_of(&buf), [recorded(None, 0x55, 0x900)]);
    }

    #[test]
    fn a_continuation_is_listed_as_an_extent() {
        let expected = Extent {
            partition: None,
            block: 0x70,
            length: 0x800,
            kind: ExtentKind::Continuation,
        };
        assert_eq!(
            extents_of(&fe(261, 4, 0, 0, &sad(3, 0x800, 0x70))),
            [expected]
        );
    }

    #[test]
    fn rejects_truncations_wrong_tags_and_overlong_areas() {
        let full = fe(261, 4, 0, 0, &[]);
        for len in 0..176 {
            assert_eq!(FileEntry::parse(&full[..len]), None, "{len}");
        }
        assert!(FileEntry::parse(&full[..176]).is_some());
        assert_eq!(
            FileEntry::parse(&fe(TAG_FILE_IDENTIFIER, 5, 0, 0, &[])),
            None
        );
        let mut buf = fe(261, 5, 0, 0, &[]);
        put(&mut buf, 172, &1000_u32.to_le_bytes());
        assert_eq!(FileEntry::parse(&buf[..180]), None);
    }

    #[test]
    fn continuations_parse_in_each_form() {
        let short = aed(&[sad(0, 0x800, 0x90), sad(0, 0, 0)].concat());
        assert_eq!(
            parse_continuation(&short, AllocationForm::Short),
            Some(vec![recorded(None, 0x90, 0x800)])
        );
        assert_eq!(
            parse_continuation(&aed(&lad(0, 0x800, 0x10, 3)), AllocationForm::Long),
            Some(vec![recorded(Some(3), 0x10, 0x800)])
        );
        assert_eq!(
            parse_continuation(&aed(&extended_ad()), AllocationForm::Extended),
            Some(vec![recorded(Some(1), 0x44, 0x800)])
        );
    }

    #[test]
    fn continuation_length_is_clamped_to_the_block() {
        let mut overlong = aed(&sad(0, 4096, 77));
        put(&mut overlong, 20, &u32::MAX.to_le_bytes());
        fix_tag(&mut overlong, 0);
        assert_eq!(
            parse_continuation(&overlong, AllocationForm::Short),
            Some(vec![recorded(None, 77, 4096)])
        );
        // Bytes past the declared length are no descriptors.
        let mut slack = aed(&sad(0, 4096, 77));
        slack.extend(sad(0, 2048, 99));
        assert_eq!(
            parse_continuation(&slack, AllocationForm::Short),
            Some(vec![recorded(None, 77, 4096)])
        );
        let header = aed(&[]);
        assert_eq!(
            parse_continuation(&header[..18], AllocationForm::Short),
            None
        );
        assert_eq!(
            parse_continuation(&header[..8], AllocationForm::Short),
            None
        );
    }
}
