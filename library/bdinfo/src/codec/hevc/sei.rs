//! Supplemental enhancement information: the static HDR metadata and the presence
//! of HDR10+.

use super::sps::colour_primaries;
use super::{probe_start_code, to_offset};
use crate::bits::{BitBuffer, SeekOrigin};

/// The HDR messages seen so far; a later one replaces an earlier one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct HdrMetadata {
    pub(super) mastering_display: Option<MasteringDisplay>,
    light_level: LightLevel,
    pub(super) is_hdr10_plus: bool,
}

/// SMPTE ST 2086 colour volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MasteringDisplay {
    /// x and y of green, blue, red and the white point, in units of 1/50000.
    primaries: [u16; 8],
    /// In units of 1/10000 cd/m2.
    max_luminance: u32,
    min_luminance: u32,
}

/// Content light level in cd/m2; 0 when unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LightLevel {
    max_content: u16,
    max_frame_average: u16,
}

/// Coordinates of well-known colour volumes, as in [`MasteringDisplay`], with their
/// `colour_primaries` code.
const COLOUR_VOLUMES: [(u8, [u16; 8]); 4] = [
    (1, [15000, 30000, 7500, 3000, 32000, 16500, 15635, 16450]),
    (9, [8500, 39850, 6550, 2300, 35400, 14600, 15635, 16450]),
    (11, [13250, 34500, 7500, 3000, 34000, 16000, 15700, 17550]),
    (12, [13250, 34500, 7500, 3000, 34000, 16000, 15635, 16450]),
];

impl HdrMetadata {
    /// The entries for mastering display and light level.
    pub(super) fn format_info(&self) -> Vec<String> {
        let mut info = Vec::new();
        if let Some(display) = &self.mastering_display {
            info.push(format!(
                "Mastering display color primaries: {}",
                display.primaries_name()
            ));
            info.push(format!(
                "Mastering display luminance: {}",
                display.luminance()
            ));
        }
        let LightLevel {
            max_content,
            max_frame_average,
        } = self.light_level;
        if max_content > 0 {
            info.push(format!("Maximum Content Light Level: {max_content} cd/m2"));
            info.push(format!(
                "Maximum Frame-Average Light Level: {max_frame_average} cd/m2"
            ));
        }
        info
    }

    #[cfg(test)]
    pub(super) fn with_luminance(min_luminance: u32, max_luminance: u32) -> Self {
        Self {
            mastering_display: Some(MasteringDisplay {
                primaries: [0; 8],
                max_luminance,
                min_luminance,
            }),
            ..Self::default()
        }
    }
}

impl MasteringDisplay {
    /// Name of the colour volume, or the coordinates when it is not a known one.
    fn primaries_name(&self) -> String {
        for (code, reference) in &COLOUR_VOLUMES {
            if is_same_volume(&self.primaries, reference) {
                return colour_primaries(*code).to_owned();
            }
        }
        let [gx, gy, bx, by, rx, ry, wx, wy] = self.primaries.map(|c| f64::from(c) / 50000.0);
        format!(
            "R: x={rx:.6} y={ry:.6}, G: x={gx:.6} y={gy:.6}, B: x={bx:.6} y={by:.6}, White point: x={wx:.6} y={wy:.6}"
        )
    }

    /// The luminance range, with a whole number for the upper bound. Values that
    /// need all 32 bits keep their decimals.
    fn luminance(&self) -> String {
        if self.max_luminance > i32::MAX as u32 {
            return self.exact_luminance();
        }
        let (min, max) = self.luminance_bounds();
        format!("min: {min:.4} cd/m2, max: {max:.0} cd/m2")
    }

    /// The luminance range with four decimals.
    pub(super) fn exact_luminance(&self) -> String {
        let (min, max) = self.luminance_bounds();
        format!("min: {min:.4} cd/m2, max: {max:.4} cd/m2")
    }

    fn luminance_bounds(&self) -> (f64, f64) {
        (
            f64::from(self.min_luminance) / 10000.0,
            f64::from(self.max_luminance) / 10000.0,
        )
    }
}

fn is_same_volume(primaries: &[u16; 8], reference: &[u16; 8]) -> bool {
    let mut pairs = primaries.iter().zip(reference).enumerate();
    pairs.all(|(index, (&actual, &expected))| is_close(index, actual, expected))
}

/// Whether coordinate `index` is the expected one within the tolerance, which is
/// 0.0005 for the primaries and 0.00004 for the white point.
fn is_close(index: usize, actual: u16, expected: u16) -> bool {
    let difference = i32::from(actual) - i32::from(expected);
    if index < 6 {
        (-25..25).contains(&difference)
    } else {
        (-2..3).contains(&difference)
    }
}

/// Reads all messages of an SEI NAL unit, from behind its header on.
pub(super) fn read_sei(buffer: &mut BitBuffer, hdr: &mut HdrMetadata) {
    let end = find_end(buffer);
    loop {
        let payload_type = read_extended(buffer);
        let payload_size = read_extended(buffer);
        let payload_end = buffer.position().saturating_add(payload_size);
        if payload_end > buffer.length() {
            return;
        }
        match payload_type {
            4 => read_registered_user_data(buffer, hdr, payload_size),
            137 => hdr.mastering_display = Some(read_mastering_display(buffer)),
            144 => {
                hdr.light_level = LightLevel {
                    max_content: buffer.read_bits2(16, true),
                    max_frame_average: buffer.read_bits2(16, true),
                };
            }
            _ => {}
        }
        // Sizes count the bytes before emulation prevention, so a message may end
        // behind `payload_end`. The cursor stays there.
        let unread = payload_end.saturating_sub(buffer.position());
        skip_bytes(buffer, unread);
        if buffer.position() >= end {
            return;
        }
    }
}

/// Position of the last byte of the NAL unit, its trailing bits. The unit ends at
/// the next start code or with the content; the cursor is left where it is.
fn find_end(buffer: &mut BitBuffer) -> usize {
    let start = buffer.position();
    let start_code = loop {
        if let Some(length) = probe_start_code(buffer) {
            break length;
        }
        if buffer.position() >= buffer.length() {
            break 0;
        }
    };
    let size = buffer.position() - start;
    buffer.seek(to_offset(start), SeekOrigin::Begin);
    // One before `start` for a unit without content.
    start.wrapping_add(size.wrapping_sub(start_code + 1))
}

/// Reads a payload type or size: the sum of all bytes up to the first that is not
/// `0xFF`.
fn read_extended(buffer: &mut BitBuffer) -> usize {
    let mut value = 0_usize;
    loop {
        let byte = buffer.read_byte(true);
        value = value.saturating_add(usize::from(byte));
        if byte != 0xFF {
            return value;
        }
    }
}

fn read_mastering_display(buffer: &mut BitBuffer) -> MasteringDisplay {
    buffer.reset_bit_offset();
    MasteringDisplay {
        primaries: std::array::from_fn(|_| buffer.read_bits2(16, true)),
        max_luminance: buffer.read_bits4(32, true),
        min_luminance: buffer.read_bits4(32, true),
    }
}

/// Reads an ITU-T T.35 message. It is HDR10+ when country, provider, oriented code
/// and application say SMPTE ST 2094-40 and the window count is legal.
fn read_registered_user_data(buffer: &mut BitBuffer, hdr: &mut HdrMetadata, size: usize) {
    let country = buffer.read_bits2(8, true);
    let provider = buffer.read_bits2(16, true);
    let provider_oriented = buffer.read_bits2(16, true);
    let application = buffer.read_bits4(8, true);
    buffer.skip_bits(8, true); // application_version
    let window_count = buffer.read_bits4(2, true);
    buffer.skip_bits(6, true);
    if (country, provider, provider_oriented, application) == (0xB5, 0x003C, 0x0001, 4)
        && window_count > 0
    {
        hdr.is_hdr10_plus = true;
    }
    match size.checked_sub(8) {
        Some(rest) => skip_bytes(buffer, rest),
        // The fields above were not in the payload; go back to its end.
        None => buffer.seek(to_offset(size) - 8, SeekOrigin::Current),
    }
}

fn skip_bytes(buffer: &mut BitBuffer, count: usize) {
    buffer.skip_bytes(i32::try_from(count).unwrap_or(i32::MAX), true);
}

#[cfg(test)]
mod tests;
