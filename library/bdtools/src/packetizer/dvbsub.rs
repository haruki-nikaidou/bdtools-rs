//! DVB subtitles.

use super::{Packetizer, entry, invalid, passthrough};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::matroska::track::TrackKind;

/// The composition and the ancillary page ID, 2 bytes each, and the subtitling type.
const PRIVATE_LEN: usize = 5;

pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let private = info.extradata.get(..PRIVATE_LEN);
    let private = private.ok_or_else(|| invalid("DVB subtitle description"))?;
    let entry = entry::base(TrackKind::Subtitle, "S_DVBSUB");
    passthrough::with_private(info, entry, private.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::subtitle_info;
    use ffmpeg_next::codec::Id;

    #[test]
    fn only_the_first_service_is_described() {
        let mut info = subtitle_info(Id::DVB_SUBTITLE);
        assert!(create(&info).is_err());
        info.extradata = vec![0, 1, 0, 2, 0x10, 0, 3, 0, 4, 0x20];
        let entry = create(&info).unwrap().entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(&[0, 1, 0, 2, 0x10][..]));
    }
}
