//! Video that is stored like in AVI files, with a `BITMAPINFOHEADER`. Written like
//! `ff_put_bmp_header` of FFmpeg (`libavformat/riffenc.c`, LGPL-2.1-or-later).

use ffmpeg_next::codec::Id;

use super::{AvPacket, Codec, Output, Packetizer, PacketizerOptions, boxed, entry, unsupported};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let four_cc = four_cc(info, opts).ok_or_else(|| unsupported(info))?;
    let header = header(info, four_cc).ok_or_else(|| unsupported(info))?;
    let mut out = Output::new(info, entry::video(info, opts, "V_MS/VFW/FOURCC"));
    out.set_private(header);
    boxed(out, Vfw)
}

struct Vfw;

impl Codec for Vfw {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        // As in AVI files, the timestamps are those of decoding.
        packet.pts = packet.dts.or(packet.pts);
        out.push(packet);
        Ok(())
    }
}

fn four_cc(info: &AvStreamInfo, opts: &PacketizerOptions) -> Option<[u8; 4]> {
    if opts.fourcc.is_some() {
        return opts.fourcc;
    }
    match info.codec {
        // Matroska has other mappings for these.
        Id::RV10 | Id::RV20 | Id::RV30 | Id::RV40 | Id::SVQ1 | Id::SVQ3 | Id::RAWVIDEO => None,
        Id::VC1 => Some(*b"WVC1"),
        // The codes in QuickTime files are others than those in AVI files.
        Id::MJPEG => Some(*b"MJPG"),
        _ => {
            let four_cc = info.codec_tag.to_le_bytes();
            let is_text = four_cc.iter().all(|byte| matches!(byte, b' '..=b'~'));
            is_text.then_some(four_cc)
        }
    }
}

/// The header with the extradata behind it.
fn header(info: &AvStreamInfo, four_cc: [u8; 4]) -> Option<Vec<u8>> {
    const HEADER_LEN: usize = 40;
    let size = u32::try_from(HEADER_LEN + info.extradata.len()).ok()?;
    let bits = u16::try_from(info.bits_per_coded_sample)
        .ok()
        .filter(|&bits| bits > 0)
        .unwrap_or(24);
    let image_bits = u64::from(info.width) * u64::from(info.height) * u64::from(bits);
    let mut header = Vec::with_capacity(HEADER_LEN + info.extradata.len() + 1);
    header.extend_from_slice(&size.to_le_bytes());
    header.extend_from_slice(&info.width.to_le_bytes());
    header.extend_from_slice(&info.height.to_le_bytes());
    header.extend_from_slice(&1_u16.to_le_bytes()); // planes
    header.extend_from_slice(&bits.to_le_bytes());
    header.extend_from_slice(&four_cc);
    let image_size = u32::try_from(image_bits.div_ceil(8)).ok()?;
    header.extend_from_slice(&image_size.to_le_bytes());
    // Pixels per meter in both directions, the number of colours and of important ones.
    header.extend_from_slice(&[0; 16]);
    header.extend_from_slice(&info.extradata);
    if header.len() % 2 == 1 {
        header.push(0);
    }
    Some(header)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{packet, video_info};

    fn private(info: &AvStreamInfo, opts: &PacketizerOptions) -> Vec<u8> {
        let entry = create(info, opts).unwrap().entry().unwrap();
        assert_eq!(track::codec_id(&entry), "V_MS/VFW/FOURCC");
        track::codec_private(&entry).unwrap().to_vec()
    }

    #[test]
    fn the_private_data_is_a_bitmap_info_header() {
        let mut info = video_info(Id::VC1);
        info.extradata = vec![0, 0, 1, 0x0F, 5];
        #[rustfmt::skip]
        let expected = [
            45, 0, 0, 0,  0x40, 1, 0, 0,  240, 0, 0, 0,  1, 0,  24, 0,
            b'W', b'V', b'C', b'1',  0, 0x84, 3, 0,
            0, 0, 0, 0,  0, 0, 0, 0,  0, 0, 0, 0,  0, 0, 0, 0,
            // The extradata with a byte to make the length even.
            0, 0, 1, 0x0F, 5, 0,
        ];
        assert_eq!(private(&info, &PacketizerOptions::default()), expected);
    }

    #[test]
    fn the_code_comes_from_the_user_or_the_file() {
        let mut info = video_info(Id::MSMPEG4V3);
        info.codec_tag = u32::from_le_bytes(*b"DIV3");
        let mut opts = PacketizerOptions::default();
        assert_eq!(private(&info, &opts)[16..20], *b"DIV3");
        opts.fourcc = Some(*b"MP43");
        assert_eq!(private(&info, &opts)[16..20], *b"MP43");

        // Such a number is a stream type of MPEG-TS and not a code.
        info.codec_tag = 0x1B;
        assert!(create(&info, &PacketizerOptions::default()).is_err());
        info.codec = Id::RV40;
        info.codec_tag = u32::from_le_bytes(*b"RV40");
        assert!(create(&info, &PacketizerOptions::default()).is_err());
    }

    #[test]
    fn timestamps_are_decoding_times() {
        let mut packetizer = create(&video_info(Id::VC1), &PacketizerOptions::default()).unwrap();
        let mut packet = packet([1], 120);
        packet.dts = Some(40);
        packetizer.push(packet).unwrap();
        let (sort_ts, frame) = packetizer.pop().unwrap();
        assert_eq!((sort_ts, frame.timestamp), (40, 40));
    }
}
