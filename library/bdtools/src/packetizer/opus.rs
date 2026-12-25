//! Opus.

use super::{Packetizer, entry, invalid, passthrough};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;

/// How long a decoder must run before its output is right after a seek, 80 ms.
const SEEK_PRE_ROLL: u64 = 80_000_000;

pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    if !info.extradata.starts_with(b"OpusHead") {
        return Err(invalid("Opus header"));
    }
    let mut entry = entry::audio(info, "A_OPUS");
    entry.set(Element::uint(ids::SEEK_PRE_ROLL, SEEK_PRE_ROLL));
    passthrough::with_private(info, entry, info.extradata.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::SideData;
    use crate::packetizer::testing::{audio_info, packet};
    use ffmpeg_next::codec::Id;

    #[test]
    fn delay_and_padding_are_stored() {
        let mut info = audio_info(Id::OPUS);
        assert!(create(&info).is_err());
        info.extradata = b"OpusHead\x01\x02\x38\x01\x80\xBB\0\0\0\0\0".to_vec();
        info.initial_padding = 312;
        let mut packetizer = create(&info).unwrap();
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(&info.extradata[..]));
        assert_eq!(track::codec_delay(&entry), 6_500_000);
        assert_eq!(track::seek_pre_roll(&entry), 80_000_000);

        // The time of the first packet is before 0; the timestamp in the file is not.
        let mut first = packet([1], -6_500_000);
        let skip = |start: u32, end: u32| {
            let data = [&start.to_le_bytes()[..], &end.to_le_bytes(), &[0, 0]].concat();
            vec![(SideData::SkipSamples, data)]
        };
        first.side_data = skip(312, 0);
        packetizer.push(first).unwrap();
        let mut last = packet([2], 13_500_000);
        last.side_data = skip(0, 648);
        packetizer.push(last).unwrap();
        let (sort_ts, frame) = packetizer.pop().unwrap();
        assert_eq!((sort_ts, frame.timestamp), (0, 0));
        assert_eq!(frame.discard_padding, None);
        let (_, frame) = packetizer.pop().unwrap();
        assert_eq!(frame.timestamp, 20_000_000);
        assert_eq!(frame.discard_padding, Some(13_500_000));
    }
}
