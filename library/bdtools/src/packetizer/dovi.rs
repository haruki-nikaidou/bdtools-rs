//! The Dolby Vision configuration of a stream.

use super::nal::set_bits;
use crate::ebml::Element;
use crate::matroska::schema::ids;

/// The bytes of a `dvcC` or `dvvC` record.
const RECORD_LEN: usize = 24;

/// A `DOVIDecoderConfigurationRecord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Config {
    /// Major and minor.
    pub version: (u8, u8),
    pub profile: u8,
    pub level: u8,
    pub rpu_present: bool,
    pub enhancement_present: bool,
    pub base_present: bool,
    pub compatibility_id: u8,
    pub compression: u8,
}

impl Config {
    /// Reads an `AVDOVIDecoderConfigurationRecord`, which has a byte for each field. Its last
    /// field is missing in old versions.
    pub(crate) fn from_side_data(data: &[u8]) -> Option<Self> {
        let &[major, minor, profile, level, rpu, el, bl, compatibility_id] = data.first_chunk()?;
        Some(Self {
            version: (major, minor),
            profile,
            level,
            rpu_present: rpu != 0,
            enhancement_present: el != 0,
            base_present: bl != 0,
            compatibility_id,
            compression: data.get(8).copied().unwrap_or(0),
        })
    }

    pub(crate) fn record(&self) -> [u8; RECORD_LEN] {
        let mut record = [0; RECORD_LEN];
        [record[0], record[1]] = [self.version.0, self.version.1];
        let mut pos = 16;
        for (value, bits) in [
            (self.profile, 7),
            (self.level, 6),
            (self.rpu_present.into(), 1),
            (self.enhancement_present.into(), 1),
            (self.base_present.into(), 1),
            (self.compatibility_id, 4),
            (self.compression, 2),
        ] {
            set_bits(&mut record, pos, bits, value.into());
            pos += bits;
        }
        record
    }

    /// The BlockAdditionMapping that tells players about the metadata in the video frames.
    pub(crate) fn mapping(&self) -> Element {
        let four_cc = if self.profile > 7 { b"dvvC" } else { b"dvcC" };
        block_addition_mapping("Dolby Vision configuration", four_cc, &self.record())
    }
}

/// A BlockAdditionMapping for a configuration record of another format, whose name is the type.
pub(crate) fn block_addition_mapping(name: &str, four_cc: &[u8; 4], record: &[u8]) -> Element {
    Element::master(
        ids::BLOCK_ADDITION_MAPPING,
        vec![
            Element::text(ids::BLOCK_ADD_ID_NAME, name),
            Element::uint(ids::BLOCK_ADD_ID_TYPE, u32::from_be_bytes(*four_cc).into()),
            Element::binary(ids::BLOCK_ADD_ID_EXTRA_DATA, record),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_packs_the_fields() {
        // Profile 8.1, level 6, as in dvvC boxes of UHD files.
        let config = Config::from_side_data(&[1, 0, 8, 6, 1, 0, 1, 1, 0]).unwrap();
        let mut expected = [0; RECORD_LEN];
        expected[..5].copy_from_slice(&[1, 0, 0x10, 0x35, 0x10]);
        assert_eq!(config.record(), expected);
        let mapping = config.mapping();
        assert_eq!(mapping.uint_of(ids::BLOCK_ADD_ID_TYPE), Some(0x6476_7643));

        // Profile 7, level 6, both layers.
        let config = Config::from_side_data(&[1, 0, 7, 6, 1, 1, 1, 6]).unwrap();
        assert_eq!(config.record()[..5], [1, 0, 0x0E, 0x37, 0x60]);
        let mapping = config.mapping();
        assert_eq!(mapping.uint_of(ids::BLOCK_ADD_ID_TYPE), Some(0x6476_6343));
        assert_eq!(
            mapping.text_of(ids::BLOCK_ADD_ID_NAME),
            Some("Dolby Vision configuration")
        );
    }
}
