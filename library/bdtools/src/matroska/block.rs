//! The payload of SimpleBlock and Block elements (RFC 9559, section 10).

use std::ops::Range;

use crate::ebml::{read_size, size_len, write_size};
use crate::error::Error;

const FLAG_KEYFRAME: u8 = 0x80;
const FLAG_INVISIBLE: u8 = 0x08;
const FLAG_DISCARDABLE: u8 = 0x01;
const LACING_MASK: u8 = 0x06;
const LACING_XIPH: u8 = 0x02;
const LACING_FIXED: u8 = 0x04;
const LACING_EBML: u8 = 0x06;

/// How the sizes of several frames in one block are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacing {
    None,
    Xiph,
    Fixed,
    Ebml,
}

/// The fields in front of the frames of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockHeader {
    /// The TrackNumber.
    pub track: u64,
    /// Segment ticks relative to the Timestamp of the Cluster.
    pub rel_timestamp: i16,
    /// Stored in a SimpleBlock only.
    pub keyframe: bool,
    pub invisible: bool,
    /// Stored in a SimpleBlock only.
    pub discardable: bool,
    pub lacing: Lacing,
}

/// Parses the payload of a SimpleBlock (`simple`) or a Block and returns the place of every frame
/// in `data`. In a Block the keyframe and discardable flags do not exist and are `false`.
///
/// Error positions count from the start of `data`.
pub fn parse_block(data: &[u8], simple: bool) -> Result<(BlockHeader, Vec<Range<usize>>), Error> {
    let mut parser = Parser { data, pos: 0 };
    let track = parser.vint()?.0;
    let rel_timestamp = i16::from_be_bytes([parser.byte()?, parser.byte()?]);
    let flags = parser.byte()?;
    let lacing = match flags & LACING_MASK {
        LACING_XIPH => Lacing::Xiph,
        LACING_FIXED => Lacing::Fixed,
        LACING_EBML => Lacing::Ebml,
        _ => Lacing::None,
    };
    let header = BlockHeader {
        track,
        rel_timestamp,
        keyframe: simple && flags & FLAG_KEYFRAME != 0,
        invisible: flags & FLAG_INVISIBLE != 0,
        discardable: simple && flags & FLAG_DISCARDABLE != 0,
        lacing,
    };
    Ok((header, parser.frames(lacing)?))
}

/// Appends the payload of a SimpleBlock (`simple`) or a Block.
///
/// # Panics
///
/// Panics when the number of frames does not fit the lacing (exactly 1 without lacing, else 1 to
/// 256), or when the frames differ in size under [`Lacing::Fixed`].
pub fn build_block(header: &BlockHeader, simple: bool, frames: &[&[u8]], out: &mut Vec<u8>) {
    write_size(out, header.track, None);
    out.extend_from_slice(&header.rel_timestamp.to_be_bytes());
    let mut flags = match header.lacing {
        Lacing::None => 0,
        Lacing::Xiph => LACING_XIPH,
        Lacing::Fixed => LACING_FIXED,
        Lacing::Ebml => LACING_EBML,
    };
    if simple && header.keyframe {
        flags |= FLAG_KEYFRAME;
    }
    if header.invisible {
        flags |= FLAG_INVISIBLE;
    }
    if simple && header.discardable {
        flags |= FLAG_DISCARDABLE;
    }
    out.push(flags);
    if header.lacing == Lacing::None {
        assert!(frames.len() == 1, "only a laced block has several frames");
    } else {
        let others = frames.len().checked_sub(1).map(u8::try_from);
        let Some(Ok(others)) = others else {
            panic!("a laced block cannot have {} frames", frames.len());
        };
        out.push(others);
    }
    match header.lacing {
        Lacing::None => {}
        Lacing::Xiph => write_xiph_sizes(frames, out),
        Lacing::Fixed => assert!(
            frames.iter().all(|frame| frame.len() == frames[0].len()),
            "fixed lacing needs frames of equal size"
        ),
        Lacing::Ebml => write_ebml_sizes(frames, out),
    }
    for frame in frames {
        out.extend_from_slice(frame);
    }
}

/// Writes the sizes of all frames but the last one as sums of bytes.
fn write_xiph_sizes(frames: &[&[u8]], out: &mut Vec<u8>) {
    for frame in &frames[..frames.len() - 1] {
        out.resize(out.len() + frame.len() / 255, 255);
        out.push((frame.len() % 255) as u8);
    }
}

/// Writes the sizes of all frames but the last one: the first as it is, the others as signed
/// differences to the one before.
fn write_ebml_sizes(frames: &[&[u8]], out: &mut Vec<u8>) {
    let mut previous = None;
    for frame in &frames[..frames.len() - 1] {
        let size = frame.len() as u64;
        match previous {
            None => write_size(out, size, None),
            Some(previous) => write_size_difference(size.cast_signed() - previous, out),
        }
        previous = Some(size.cast_signed());
    }
}

/// Writes a signed vint: the value plus a bias that depends on the width.
fn write_size_difference(difference: i64, out: &mut Vec<u8>) {
    // A width holds the values from -bias to bias. `size_len` knows how many bytes 2 * |x| needs,
    // and 2 * |x| fits exactly when |x| <= bias.
    let width = size_len(2 * difference.unsigned_abs());
    let raw = difference + difference_bias(width);
    write_size(out, raw.cast_unsigned(), Some(width));
}

fn difference_bias(width: u8) -> i64 {
    (1 << (7 * width - 1)) - 1
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn error(&self, msg: &str) -> Error {
        Error::Ebml {
            pos: self.pos as u64,
            msg: msg.to_owned(),
        }
    }

    fn byte(&mut self) -> Result<u8, Error> {
        let byte = *self
            .data
            .get(self.pos)
            .ok_or_else(|| self.error("the block is too short"))?;
        self.pos += 1;
        Ok(byte)
    }

    /// Reads an unsigned vint and returns it with its width.
    fn vint(&mut self) -> Result<(u64, u8), Error> {
        let (value, width) =
            read_size(&mut &self.data[self.pos..]).map_err(|err| err.offset_by(self.pos as u64))?;
        let value = value.ok_or_else(|| self.error("a reserved number in a block header"))?;
        self.pos += usize::from(width);
        Ok((value, width))
    }

    fn frames(&mut self, lacing: Lacing) -> Result<Vec<Range<usize>>, Error> {
        let others = match lacing {
            Lacing::None => 0,
            _ => usize::from(self.byte()?),
        };
        let sizes = match lacing {
            Lacing::None => Vec::new(),
            Lacing::Xiph => self.xiph_sizes(others)?,
            Lacing::Ebml => self.ebml_sizes(others)?,
            Lacing::Fixed => {
                let space = self.data.len() - self.pos;
                if !space.is_multiple_of(others + 1) {
                    return Err(self.error("the laced frames do not have equal sizes"));
                }
                vec![space / (others + 1); others]
            }
        };
        let mut frames = Vec::with_capacity(others + 1);
        for size in sizes {
            let end = self
                .pos
                .checked_add(size)
                .filter(|&end| end <= self.data.len())
                .ok_or_else(|| self.error("the laced frames are larger than the block"))?;
            frames.push(self.pos..end);
            self.pos = end;
        }
        frames.push(self.pos..self.data.len());
        Ok(frames)
    }

    fn xiph_sizes(&mut self, count: usize) -> Result<Vec<usize>, Error> {
        let mut sizes = Vec::with_capacity(count);
        for _ in 0..count {
            let mut size = 0;
            loop {
                let byte = self.byte()?;
                size += usize::from(byte);
                if byte != 255 {
                    break;
                }
            }
            sizes.push(size);
        }
        Ok(sizes)
    }

    fn ebml_sizes(&mut self, count: usize) -> Result<Vec<usize>, Error> {
        let mut sizes = Vec::with_capacity(count);
        let mut size = 0;
        for i in 0..count {
            let (raw, width) = self.vint()?;
            size = if i == 0 {
                raw.cast_signed()
            } else {
                size + raw.cast_signed() - difference_bias(width)
            };
            let size = usize::try_from(size)
                .map_err(|_| self.error("a laced frame has a negative size"))?;
            sizes.push(size);
        }
        Ok(sizes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(lacing: Lacing) -> BlockHeader {
        BlockHeader {
            track: 200,
            rel_timestamp: -5,
            keyframe: true,
            invisible: false,
            discardable: true,
            lacing,
        }
    }

    fn assert_round_trip(lacing: Lacing, sizes: &[usize]) {
        let frames: Vec<Vec<u8>> = sizes
            .iter()
            .enumerate()
            .map(|(i, &size)| vec![i as u8; size])
            .collect();
        let slices: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
        let mut data = Vec::new();
        build_block(&header(lacing), true, &slices, &mut data);
        let (parsed, ranges) = parse_block(&data, true).unwrap();
        assert_eq!(parsed, header(lacing));
        let parsed: Vec<&[u8]> = ranges.into_iter().map(|range| &data[range]).collect();
        assert_eq!(parsed, slices, "{lacing:?} {sizes:?}");
    }

    #[test]
    fn every_lacing_round_trips() {
        assert_round_trip(Lacing::None, &[10]);
        assert_round_trip(Lacing::None, &[0]);
        assert_round_trip(Lacing::Fixed, &[7, 7, 7]);
        for lacing in [Lacing::Xiph, Lacing::Ebml] {
            assert_round_trip(lacing, &[5]);
            assert_round_trip(lacing, &[0, 254, 255, 256, 510, 3]);
            // Differences around the limits of one and two bytes.
            assert_round_trip(lacing, &[100, 163, 100, 164, 100, 1]);
            assert_round_trip(lacing, &[10_000, 18_191, 10_000, 18_192, 10_000, 0]);
            assert_round_trip(lacing, &[1; 256]);
        }
    }

    #[test]
    fn the_ebml_lacing_example_of_the_specification() {
        // RFC 9559, section 10.3.3: frames of 800, 500 and 1000 bytes.
        let frames = [&[1u8; 800][..], &[2; 500], &[3; 1000]];
        let mut data = Vec::new();
        build_block(&header(Lacing::Ebml), false, &frames, &mut data);
        assert_eq!(data[4], LACING_EBML);
        assert_eq!(data[5..10], [0x02, 0x43, 0x20, 0x5E, 0xD3]);
    }

    #[test]
    fn a_block_has_no_keyframe_and_discardable_flags() {
        let mut data = Vec::new();
        build_block(&header(Lacing::None), false, &[&[1]], &mut data);
        assert_eq!(data, [0x40, 200, 0xFF, 0xFB, 0, 1]);
        let (parsed, _) = parse_block(&[0x81, 0, 0, 0x89, 1], false).unwrap();
        assert!(!parsed.keyframe && !parsed.discardable && parsed.invisible);
    }

    #[test]
    fn damaged_blocks_are_errors() {
        let cases: [&[u8]; 7] = [
            &[],
            &[0x81, 0, 0],
            // No frame count; Xiph size missing; Xiph size too large.
            &[0x81, 0, 0, LACING_XIPH],
            &[0x81, 0, 0, LACING_XIPH, 1, 255],
            &[0x81, 0, 0, LACING_XIPH, 1, 3, 1, 1],
            // Fixed sizes that do not divide; EBML size below zero.
            &[0x81, 0, 0, LACING_FIXED, 1, 1, 2, 3],
            &[0x81, 0, 0, LACING_EBML, 2, 0x81, 0x80, 1, 1],
        ];
        for data in cases {
            assert!(parse_block(data, true).is_err(), "{data:02X?}");
        }
    }
}
