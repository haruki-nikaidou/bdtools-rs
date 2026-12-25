//! Presentation graphics of Blu-ray discs.

use super::{AvPacket, Codec, Output, Packetizer, boxed, entry};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::matroska::track::TrackKind;

/// The filter `pgs_frame_merge` has made packets of whole display sets, and each is a frame.
pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::base(TrackKind::Subtitle, "S_HDMV/PGS");
    boxed(Output::new(info, entry), Pgs)
}

struct Pgs;

impl Codec for Pgs {
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        // A display set is shown until the next one, whatever libavformat estimates.
        out.push(packet).duration = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packetizer::testing::{packet, subtitle_info};
    use ffmpeg_next::codec::Id;

    #[test]
    fn frames_have_no_duration() {
        let mut packetizer = create(&subtitle_info(Id::HDMV_PGS_SUBTITLE)).unwrap();
        let mut packet = packet([0x16, 0, 0, 0x80, 0, 0], 7);
        packet.key = false;
        packetizer.push(packet).unwrap();
        let (_, frame) = packetizer.pop().unwrap();
        assert_eq!((frame.timestamp, frame.duration), (7, None));
        assert!(frame.keyframe);
        assert_eq!(frame.data, [0x16, 0, 0, 0x80, 0, 0]);
    }
}
