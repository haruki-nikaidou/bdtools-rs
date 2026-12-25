//! Text subtitles of Blu-ray discs, "TextST".

use super::{AvPacket, Codec, Output, Packetizer, boxed, entry};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::matroska::track::TrackKind;

pub(crate) const DIALOG_STYLE: u8 = 0x81;
pub(crate) const DIALOG_PRESENTATION: u8 = 0x82;

/// The CodecPrivate is the dialog style segment; a frame is a dialog presentation segment.
pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::base(TrackKind::Subtitle, "S_HDMV/TEXTST");
    let mut out = Output::incomplete(info, entry);
    look_for_style(&info.extradata, &mut out);
    boxed(out, TextSt)
}

struct TextSt;

impl Codec for TextSt {
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        look_for_style(&packet.data, out);
        for (kind, segment) in segments(&packet.data) {
            if kind != DIALOG_PRESENTATION {
                continue;
            }
            let Some((start, end)) = presentation_times(segment) else {
                continue;
            };
            let mut frame = AvPacket {
                data: segment.to_vec(),
                ..packet.clone()
            };
            if packet.pts.is_none() {
                frame.pts = Some(start);
                frame.dts = None;
                frame.duration = u64::try_from(end - start).ok();
            }
            out.push(frame);
        }
        Ok(())
    }
}

fn look_for_style(data: &[u8], out: &mut Output) {
    if !out.ready
        && let Some((_, style)) = segments(data).find(|(kind, _)| *kind == DIALOG_STYLE)
    {
        out.set_private(style.to_vec());
        out.ready = true;
    }
}

/// The types of the segments and the segments with their headers, a type and 2 length bytes.
pub(crate) fn segments(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let &[kind, high, low] = data.first_chunk()?;
        let len = 3 + usize::from(u16::from_be_bytes([high, low]));
        let (segment, rest) = data.split_at_checked(len)?;
        data = rest;
        Some((kind, segment))
    })
}

/// The start and the end of a dialog presentation segment in nanoseconds. They are numbers of
/// 33 bits at the end of 5 bytes, in units of 1/90000 s.
pub(crate) fn presentation_times(segment: &[u8]) -> Option<(i64, i64)> {
    let time = |bytes: &[u8]| {
        let ticks = bytes
            .iter()
            .fold(0, |ticks, &byte| ticks << 8 | i64::from(byte));
        (ticks & 0x1_FFFF_FFFF) * 100_000 / 9
    };
    Some((time(segment.get(3..8)?), time(segment.get(8..13)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{packet, subtitle_info};
    use ffmpeg_next::codec::Id;

    const STYLE: [u8; 5] = [DIALOG_STYLE, 0, 2, 7, 8];
    /// From 1 s to 3 s, with bits above the 33 of the start set.
    const DIALOG: [u8; 14] = [
        DIALOG_PRESENTATION,
        0,
        11,
        0xFE,
        0,
        1,
        0x5F,
        0x90,
        0,
        0,
        4,
        0x1E,
        0xB0,
        9,
    ];

    #[test]
    fn segments_become_the_private_data_and_frames() {
        let info = subtitle_info(Id::HDMV_TEXT_SUBTITLE);
        let mut packetizer = create(&info).unwrap();
        let mut untimed = packet(STYLE, 0);
        (untimed.pts, untimed.dts, untimed.duration) = (None, None, None);
        packetizer.push(untimed.clone()).unwrap();
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(&STYLE[..]));
        assert_eq!(packetizer.pop(), None);

        untimed.data = DIALOG.to_vec();
        packetizer.push(untimed).unwrap();
        let (sort_ts, frame) = packetizer.pop().unwrap();
        assert_eq!((sort_ts, frame.timestamp), (1_000_000_000, 1_000_000_000));
        assert_eq!(frame.duration, Some(2_000_000_000));
        assert_eq!(frame.data, DIALOG);

        // The times of a packet are better known.
        packetizer.push(packet(DIALOG, 5)).unwrap();
        let (_, frame) = packetizer.pop().unwrap();
        assert_eq!((frame.timestamp, frame.duration), (5, Some(40)));
    }

    #[test]
    fn short_and_unknown_segments_are_skipped() {
        let mut info = subtitle_info(Id::HDMV_TEXT_SUBTITLE);
        info.extradata = STYLE.to_vec();
        let mut packetizer = create(&info).unwrap();
        assert!(packetizer.entry().is_some());
        let short = [DIALOG_PRESENTATION, 0, 1, 0];
        let cut = &DIALOG[..13];
        let data = [&short[..], &[0x83, 0, 0], &DIALOG, cut].concat();
        packetizer.push(packet(data, 5)).unwrap();
        assert_eq!(packetizer.pop().unwrap().1.data, DIALOG);
        assert_eq!(packetizer.pop(), None);
    }
}
