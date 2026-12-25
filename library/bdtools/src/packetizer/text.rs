//! Text subtitles: SubRip, ASS and WebVTT.

use super::{AvPacket, Codec, Output, Packetizer, SideData, boxed, entry, passthrough};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::track::TrackKind;

/// The BlockAddID of the settings and the identifier of a WebVTT cue.
const CUE_ADDITION: u64 = 1;

/// Plain text, or text with the tags of SubRip.
pub(super) fn plain(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::base(TrackKind::Subtitle, "S_TEXT/UTF8");
    boxed(Output::new(info, entry), Plain)
}

struct Plain;

impl Codec for Plain {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        let is_line_break = |byte: &u8| matches!(byte, b'\r' | b'\n');
        let end = packet.data.iter().rposition(|byte| !is_line_break(byte));
        packet.data.truncate(end.map_or(0, |i| i + 1));
        // MP4 files have empty samples between the subtitles.
        if !packet.data.is_empty() {
            out.push(packet);
        }
        Ok(())
    }
}

/// ASS and SSA; libavformat makes its packets as Matroska has them. The CodecPrivate is the
/// script without the events.
pub(super) fn ass(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::base(TrackKind::Subtitle, "S_TEXT/ASS");
    passthrough::with_private(info, entry, info.extradata.clone())
}

pub(super) fn webvtt(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let mut entry = entry::base(TrackKind::Subtitle, "S_TEXT/WEBVTT");
    entry.set(Element::uint(ids::MAX_BLOCK_ADDITION_ID, CUE_ADDITION));
    boxed(Output::new(info, entry), WebVtt)
}

struct WebVtt;

impl Codec for WebVtt {
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        let settings = packet.side_data(SideData::WebVTTSettings).unwrap_or(&[]);
        let identifier = packet.side_data(SideData::WebVTTIdentifier).unwrap_or(&[]);
        let addition = (!settings.is_empty() || !identifier.is_empty())
            .then(|| [settings, b"\n", identifier, b"\n"].concat());
        let frame = out.push(packet);
        frame
            .additions
            .extend(addition.map(|data| (CUE_ADDITION, data)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{packet, subtitle_info};
    use ffmpeg_next::codec::Id;

    #[test]
    fn line_breaks_at_the_end_are_cut() {
        let mut packetizer = plain(&subtitle_info(Id::SUBRIP)).unwrap();
        assert_eq!(packetizer.kind(), TrackKind::Subtitle);
        packetizer.push(packet(*b"a\r\nb \r\n\n", 0)).unwrap();
        packetizer.push(packet(*b"\r\n", 40)).unwrap();
        packetizer.push(packet(*b"", 80)).unwrap();
        packetizer.push(packet(*b"c", 120)).unwrap();
        let (_, frame) = packetizer.pop().unwrap();
        assert_eq!(frame.data, b"a\r\nb ");
        assert_eq!(frame.duration, Some(40));
        assert_eq!(packetizer.pop().unwrap().1.data, b"c");
        assert_eq!(packetizer.pop(), None);
    }

    #[test]
    fn a_cue_keeps_its_settings_and_identifier() {
        let mut packetizer = webvtt(&subtitle_info(Id::WEBVTT)).unwrap();
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::max_block_addition_id(&entry), 1);
        let mut cue = packet(*b"text", 0);
        packetizer.push(cue.clone()).unwrap();
        cue.side_data = vec![(SideData::WebVTTIdentifier, b"id 1".to_vec())];
        packetizer.push(cue.clone()).unwrap();
        cue.side_data
            .push((SideData::WebVTTSettings, b"align:left".to_vec()));
        packetizer.push(cue).unwrap();
        let mut additions = || packetizer.pop().unwrap().1.additions;
        assert_eq!(additions(), []);
        assert_eq!(additions(), [(1, b"\nid 1\n".to_vec())]);
        assert_eq!(additions(), [(1, b"align:left\nid 1\n".to_vec())]);
    }
}
