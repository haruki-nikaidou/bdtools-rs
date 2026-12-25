//! Vorbis and Theora, whose three headers are the CodecPrivate.

use super::{AvPacket, Codec, Output, Packetizer, boxed, entry, invalid};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

const VORBIS_HEADER_LEN: usize = 30;
const THEORA_HEADER_LEN: usize = 42;

pub(super) fn vorbis(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let headers = split_headers(&info.extradata, VORBIS_HEADER_LEN);
    let headers = headers.ok_or_else(|| invalid("Vorbis headers"))?;
    let mut out = Output::new(info, entry::audio(info, "A_VORBIS"));
    out.set_private(lace_headers(headers));
    boxed(out, Vorbis { is_first: true })
}

pub(super) fn theora_private(extradata: &[u8]) -> Result<Vec<u8>, Error> {
    split_headers(extradata, THEORA_HEADER_LEN)
        .map(lace_headers)
        .ok_or_else(|| invalid("Theora headers"))
}

struct Vorbis {
    is_first: bool,
}

impl Codec for Vorbis {
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        // The first packet gives no samples, and libavformat puts it before the time 0. The
        // decoder needs it, so the track starts with it.
        if self.is_first
            && let Some(pts @ ..0) = packet.pts
        {
            out.offset = -pts;
        }
        self.is_first = false;
        out.push(packet);
        Ok(())
    }
}

/// Splits extradata of FFmpeg into the three headers. It has either their lengths in 2 bytes in
/// front of each, or is already as in Matroska.
fn split_headers(extradata: &[u8], first_len: usize) -> Option<[&[u8]; 3]> {
    if let Some((&len, _)) = extradata.split_first_chunk()
        && usize::from(u16::from_be_bytes(len)) == first_len
    {
        let mut rest = extradata;
        let mut header = || {
            let (&len, after) = rest.split_first_chunk()?;
            let (header, after) = after.split_at_checked(u16::from_be_bytes(len).into())?;
            rest = after;
            Some(header)
        };
        return Some([header()?, header()?, header()?]);
    }
    let mut rest = extradata.strip_prefix(&[2])?;
    let mut len = || {
        let mut len = 0;
        loop {
            let (&byte, after) = rest.split_first()?;
            rest = after;
            len += usize::from(byte);
            if byte != 0xFF {
                return Some(len);
            }
        }
    };
    let lens = [len()?, len()?];
    let (first, rest) = rest.split_at_checked(lens[0])?;
    let (second, third) = rest.split_at_checked(lens[1])?;
    Some([first, second, third])
}

/// The number of headers less one, the lengths of all but the last one in Xiph lacing, and the
/// headers.
fn lace_headers(headers: [&[u8]; 3]) -> Vec<u8> {
    let mut out = vec![2];
    for header in &headers[..2] {
        out.extend(std::iter::repeat_n(0xFF, header.len() / 0xFF));
        out.push((header.len() % 0xFF) as u8);
    }
    out.extend(headers.concat());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packetizer::testing::{audio_info, packet, pop_all};
    use ffmpeg_next::codec::Id;

    fn headers() -> [Vec<u8>; 3] {
        [vec![1; VORBIS_HEADER_LEN], vec![2; 255], vec![3; 600]]
    }

    fn extradata() -> Vec<u8> {
        let with_len = |header: &Vec<u8>| {
            let len = u16::try_from(header.len()).unwrap().to_be_bytes();
            [&len[..], header].concat()
        };
        headers().iter().map(with_len).collect::<Vec<_>>().concat()
    }

    #[test]
    fn the_headers_are_laced() {
        let [first, second, third] = headers();
        let expected = [&[2, 30, 255, 0][..], &first, &second, &third].concat();
        let extradata = extradata();
        let split = split_headers(&extradata, VORBIS_HEADER_LEN).unwrap();
        assert_eq!(split, [&first[..], &second, &third]);
        assert_eq!(lace_headers(split), expected);
        // The result is understood too.
        assert_eq!(split_headers(&expected, VORBIS_HEADER_LEN), Some(split));
    }

    #[test]
    fn broken_headers_are_an_error() {
        for data in [&[][..], &[2, 5], &[2, 5, 1, 0], &[0, 30, 1], &[9; 40]] {
            assert_eq!(split_headers(data, VORBIS_HEADER_LEN), None, "{data:?}");
        }
        assert!(theora_private(&extradata()).is_err());
    }

    #[test]
    fn a_track_does_not_start_before_zero() {
        let mut info = audio_info(Id::VORBIS);
        info.extradata = extradata();
        let mut packetizer = vorbis(&info).unwrap();
        for time in [-100, 0, 100] {
            packetizer.push(packet([0], time)).unwrap();
        }
        let times = pop_all(&mut *packetizer).into_iter();
        let times: Vec<_> = times.map(|(sort, frame)| (sort, frame.timestamp)).collect();
        assert_eq!(times, [(0, 0), (100, 100), (200, 200)]);
    }
}
