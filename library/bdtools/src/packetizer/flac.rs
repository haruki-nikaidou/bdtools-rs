//! FLAC.

use super::{Packetizer, entry, invalid, passthrough};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

const STREAMINFO_LEN: usize = 34;

pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let stream_info = info.extradata.first_chunk::<STREAMINFO_LEN>();
    let private = private(stream_info.ok_or_else(|| invalid("FLAC stream info"))?);
    passthrough::with_private(info, entry::audio(info, "A_FLAC"), private)
}

/// The start of a FLAC file with STREAMINFO as the only and last metadata block.
fn private(stream_info: &[u8; STREAMINFO_LEN]) -> Vec<u8> {
    const LAST_BLOCK: u8 = 0x80;
    [
        b"fLaC",
        &[LAST_BLOCK, 0, 0, STREAMINFO_LEN as u8],
        &stream_info[..],
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::audio_info;
    use ffmpeg_next::codec::Id;

    #[test]
    fn the_private_data_is_the_start_of_a_file() {
        let mut info = audio_info(Id::FLAC);
        info.extradata = (0..34).collect();
        let entry = create(&info).unwrap().entry().unwrap();
        let expected = [&b"fLaC\x80\0\0\x22"[..], &info.extradata].concat();
        assert_eq!(track::codec_private(&entry), Some(expected.as_slice()));
        info.extradata.pop();
        assert!(create(&info).is_err());
    }
}
