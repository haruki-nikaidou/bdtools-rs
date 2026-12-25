//! WavPack. The frames follow `mkv_reformat_wavpack` of FFmpeg (`libavformat/matroskaenc.c`,
//! LGPL-2.1-or-later).

use super::{AvPacket, Codec, Output, Packetizer, boxed, entry, invalid};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

/// The latest version of the format.
const DEFAULT_VERSION: u16 = 0x410;

pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::new(info, entry::audio(info, "A_WAVPACK4"));
    let private = match info.extradata.as_slice() {
        version @ [_, _] => version.to_vec(),
        _ => DEFAULT_VERSION.to_le_bytes().to_vec(),
    };
    out.set_private(private);
    boxed(out, WavPack)
}

struct WavPack;

impl Codec for WavPack {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        packet.data = shorten_headers(&packet.data).ok_or_else(|| invalid("WavPack block"))?;
        out.push(packet);
        Ok(())
    }
}

/// A frame has a block for one or two channels each. Matroska keeps from the header of a block
/// the flags and the CRC, from the first one also the number of samples; the size is there only
/// when there are several blocks.
fn shorten_headers(mut data: &[u8]) -> Option<Vec<u8>> {
    const HEADER_LEN: usize = 32;
    /// The size in the header does not count its own field and the one before.
    const UNCOUNTED: usize = 8;
    const INITIAL_BLOCK: u32 = 1 << 11;
    const FINAL_BLOCK: u32 = 1 << 12;

    let mut out = Vec::with_capacity(data.len());
    while data.len() >= HEADER_LEN {
        let (header, rest) = data.split_first_chunk::<HEADER_LEN>()?;
        let number = |pos: usize| {
            let bytes = [
                header[pos],
                header[pos + 1],
                header[pos + 2],
                header[pos + 3],
            ];
            u32::from_le_bytes(bytes)
        };
        if !header.starts_with(b"wvpk") {
            return None;
        }
        let size = (number(4) as usize).checked_sub(HEADER_LEN - UNCOUNTED)?;
        let (samples, flags) = (&header[20..24], &header[24..28]);
        let is_first = number(24) & INITIAL_BLOCK != 0;
        let is_last = number(24) & FINAL_BLOCK != 0;
        let (block, rest) = rest.split_at_checked(size)?;
        if is_first {
            out.extend_from_slice(samples);
        }
        out.extend_from_slice(flags);
        out.extend_from_slice(&header[28..]); // the CRC
        if !(is_first && is_last) {
            out.extend_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
        }
        out.extend_from_slice(block);
        data = rest;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::audio_info;
    use ffmpeg_next::codec::Id;

    fn block(flags: u32, data: &[u8]) -> Vec<u8> {
        let size = u32::try_from(data.len()).unwrap() + 24;
        let numbers = [0, 0, 1024, flags, 0xAABB_CCDD];
        [
            b"wvpk",
            &size.to_le_bytes()[..],
            &0x0410_u32.to_le_bytes(),
            &numbers.map(u32::to_le_bytes).concat(),
            data,
        ]
        .concat()
    }

    #[test]
    fn a_single_block_has_no_size() {
        let expected = [0, 4, 0, 0, 1, 0x18, 0, 0, 0xDD, 0xCC, 0xBB, 0xAA, 7, 8];
        let data = block(0x1801, &[7, 8]);
        assert_eq!(shorten_headers(&data), Some(expected.to_vec()));
        assert_eq!(shorten_headers(&data[..33]), None);
        assert_eq!(shorten_headers(&[b'x'; 40]), None);
    }

    #[test]
    fn several_blocks_have_sizes() {
        let data = [block(0x0800, &[1]), block(0, &[2, 3]), block(0x1000, &[4])].concat();
        #[rustfmt::skip]
        let expected = [
            0, 4, 0, 0,  0, 8, 0, 0,  0xDD, 0xCC, 0xBB, 0xAA,  1, 0, 0, 0,  1,
            0, 0, 0, 0,  0xDD, 0xCC, 0xBB, 0xAA,  2, 0, 0, 0,  2, 3,
            0, 0x10, 0, 0,  0xDD, 0xCC, 0xBB, 0xAA,  1, 0, 0, 0,  4,
        ];
        assert_eq!(shorten_headers(&data), Some(expected.to_vec()));
    }

    #[test]
    fn the_private_data_is_the_version() {
        let mut info = audio_info(Id::WAVPACK);
        let private = |info: &AvStreamInfo| {
            let entry = create(info).unwrap().entry().unwrap();
            track::codec_private(&entry).unwrap().to_vec()
        };
        assert_eq!(private(&info), [0x10, 4]);
        info.extradata = vec![3, 4];
        assert_eq!(private(&info), [3, 4]);
    }
}
