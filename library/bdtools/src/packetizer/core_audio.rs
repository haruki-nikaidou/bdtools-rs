//! The format of the core that is left when the extensions of an audio stream are removed.

use super::nal::BitReader;

/// What the container says about the whole stream can be more than this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CoreFormat {
    pub sample_rate: u32,
    pub channels: u8,
}

/// Reads the header of a frame; `None` when there is none.
pub(super) type ReadFormat = fn(&[u8]) -> Option<CoreFormat>;

/// Reads the header of an E-AC-3 frame, or of an AC-3 frame that is the core of one.
pub(super) fn eac3(frame: &[u8]) -> Option<CoreFormat> {
    const FULL_BANDWIDTH: [u8; 8] = [2, 1, 2, 3, 3, 4, 4, 5];
    const RATES: [u32; 3] = [48_000, 44_100, 32_000];
    if !frame.starts_with(&[0x0B, 0x77]) {
        return None;
    }
    let is_ac3 = frame.get(5)? >> 3 <= 10;
    let mut reader = BitReader::new(frame);
    reader.skip(32)?;
    let rate = usize::from(reader.byte(2)?);
    let sample_rate = if is_ac3 {
        reader.skip(14)?; // frmsizecod, bsid, bsmod
        *RATES.get(rate)?
    } else {
        // The code 3 stands for half of the rate in the next two bits.
        let half_rate = usize::from(reader.byte(2)?);
        match RATES.get(rate) {
            Some(&rate) => rate,
            None => *RATES.get(half_rate)? / 2,
        }
    };
    let mode = reader.byte(3)?;
    if is_ac3 {
        // Mix levels, which only some modes have.
        let has_center = mode & 1 == 1 && mode != 1;
        let has_surround = mode & 4 == 4;
        let levels = [has_center, has_surround, mode == 2];
        reader.skip(levels.iter().filter(|&&has| has).count() * 2)?;
    }
    let lfe = u8::from(reader.flag()?);
    Some(CoreFormat {
        sample_rate,
        channels: FULL_BANDWIDTH[usize::from(mode)] + lfe,
    })
}

/// Reads the header of a DTS core frame.
pub(super) fn dts(frame: &[u8]) -> Option<CoreFormat> {
    const FULL_BANDWIDTH: [u8; 16] = [1, 2, 2, 2, 2, 3, 3, 4, 4, 5, 6, 6, 6, 7, 8, 8];
    const RATES: [u32; 14] = [
        0, 8_000, 16_000, 32_000, 0, 0, 11_025, 22_050, 44_100, 0, 0, 12_000, 24_000, 48_000,
    ];
    if !frame.starts_with(&[0x7F, 0xFE, 0x80, 0x01]) {
        return None;
    }
    let mut reader = BitReader::new(frame);
    reader.skip(60)?;
    let mode = reader.byte(6)?;
    let rate = reader.byte(4)?;
    reader.skip(15)?;
    let lfe = u8::from(matches!(reader.byte(2)?, 1 | 2));
    Some(CoreFormat {
        sample_rate: *RATES
            .get(usize::from(rate))
            .filter(|&&sample_rate| sample_rate > 0)?,
        channels: FULL_BANDWIDTH.get(usize::from(mode))? + lfe,
    })
}

#[cfg(test)]
#[allow(
    clippy::unusual_byte_groupings,
    reason = "the groups are the fields of a header"
)]
mod tests {
    use super::super::nal::set_bits;
    use super::*;

    fn format(sample_rate: u32, channels: u8) -> Option<CoreFormat> {
        Some(CoreFormat {
            sample_rate,
            channels,
        })
    }

    #[test]
    fn dolby_headers_tell_the_format() {
        // From FFmpeg's encoder: AC-3, 48 kHz, stereo.
        let stereo = [0x0B, 0x77, 0x7E, 0x8E, 0x14, 0x40, 0x43, 0xE1, 0x06];
        assert_eq!(eac3(&stereo), format(48_000, 2));
        // 3/2 with two mix levels and LFE.
        let mut surround = stereo;
        set_bits(&mut surround, 48, 8, 0b111_00_00_1);
        assert_eq!(eac3(&surround), format(48_000, 6));

        // E-AC-3: 44.1 kHz, 6 blocks, 3/2 with LFE.
        let mut frame = [0x0B, 0x77, 0, 0xFF, 0b01_11_111_1, 0x80, 0];
        assert_eq!(eac3(&frame), format(44_100, 6));
        frame[4] = 0b11_00_010_0;
        assert_eq!(eac3(&frame), format(24_000, 2));
        assert_eq!(eac3(&frame[..5]), None);
        assert_eq!(eac3(&[0; 8]), None);
    }

    #[test]
    fn dts_headers_tell_the_format() {
        // From FFmpeg's encoder: 48 kHz, 3/2 with LFE.
        let surround = [
            0x7F, 0xFE, 0x80, 0x01, 0xFC, 0x3C, 0x75, 0xB2, 0x76, 0xC0, 0x05, 0x38, 0x00,
        ];
        assert_eq!(dts(&surround), format(48_000, 6));
        let mut stereo = surround;
        set_bits(&mut stereo, 60, 6, 2);
        set_bits(&mut stereo, 85, 2, 0);
        assert_eq!(dts(&stereo), format(48_000, 2));
        assert_eq!(dts(&stereo[4..]), None);
    }
}
