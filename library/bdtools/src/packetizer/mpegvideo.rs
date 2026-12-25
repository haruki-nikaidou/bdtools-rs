//! MPEG-1, MPEG-2 and MPEG-4 part 2 video.

use std::collections::VecDeque;

use super::{AvPacket, Codec, Output, Packetizer, PacketizerOptions, boxed, entry};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

/// MPEG-1 and MPEG-2. The CodecPrivate is the sequence header.
pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
    codec_id: &str,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::incomplete(info, entry::video(info, opts, codec_id));
    let mut codec = MpegVideo {
        needs_sequence_header: true,
        times: MissingTimes::new(mpeg_picture),
    };
    codec.look_for_sequence_header(&info.extradata, &mut out);
    boxed(out, codec)
}

/// MPEG-4 ASP, as in DivX and Xvid.
pub(super) fn create_asp(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::new(info, entry::video(info, opts, "V_MPEG4/ISO/ASP"));
    if !info.extradata.is_empty() {
        out.set_private(info.extradata.clone());
    }
    let codec = MpegVideo {
        needs_sequence_header: false,
        times: MissingTimes::new(asp_picture),
    };
    boxed(out, codec)
}

struct MpegVideo {
    needs_sequence_header: bool,
    times: MissingTimes,
}

impl MpegVideo {
    fn look_for_sequence_header(&mut self, data: &[u8], out: &mut Output) {
        if let Some(header) = sequence_header(data) {
            out.set_private(header.to_vec());
            out.ready = true;
            self.needs_sequence_header = false;
        }
    }
}

impl Codec for MpegVideo {
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        if self.needs_sequence_header {
            self.look_for_sequence_header(&packet.data, out);
        }
        self.times.push(packet, out);
        Ok(())
    }

    fn flush(&mut self, out: &mut Output) -> Result<(), Error> {
        self.times.flush(out);
        Ok(())
    }
}

/// How a picture takes part in the prediction of others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picture {
    /// Others may refer to it: it is stored before the pictures that are shown before it.
    Reference,
    /// Nothing refers to it: it is shown when it is decoded.
    Bidirectional,
}

/// Completes missing presentation times.
///
/// Raw streams and AVI files have only the order of decoding, and libavformat gives the packets
/// decoding times and leaves the presentation times of reference pictures open. Such a picture
/// is shown when the next reference picture is decoded.
struct MissingTimes {
    picture: fn(&[u8]) -> Option<Picture>,
    /// A reference picture whose presentation time is not known yet, and the pictures after it.
    held: Option<AvPacket>,
    waiting: VecDeque<AvPacket>,
    is_first: bool,
    /// What makes the first picture of a stream without presentation times start when its
    /// decoding does.
    shift: i64,
}

impl MissingTimes {
    fn new(picture: fn(&[u8]) -> Option<Picture>) -> Self {
        Self {
            picture,
            held: None,
            waiting: VecDeque::new(),
            is_first: true,
            shift: 0,
        }
    }

    fn push(&mut self, packet: AvPacket, out: &mut Output) {
        let picture = (self.picture)(&packet.data).unwrap_or(Picture::Bidirectional);
        if picture == Picture::Bidirectional {
            match self.held {
                Some(_) => self.waiting.push_back(packet),
                None => self.emit(packet, out),
            }
            return;
        }
        if self.held.is_some() {
            // libavformat gives the first picture of some raw streams a wrong time.
            let is_open = self.is_first && packet.pts.is_none();
            self.release(packet.dts, is_open, out);
        }
        if packet.pts.is_none() || self.is_first && packet.pts == packet.dts {
            self.held = Some(packet);
        } else {
            self.is_first = false;
            self.emit(packet, out);
        }
    }

    /// Emits the held picture, which is shown at `time` when it has no time or a wrong one, and
    /// those that wait for it.
    fn release(&mut self, time: Option<i64>, is_wrong: bool, out: &mut Output) {
        let Some(mut held) = self.held.take() else {
            return;
        };
        if held.pts.is_none() || is_wrong {
            held.pts = time.or(held.pts);
            if self.is_first
                && let Some(start) = held.dts
                && let Some(second) = self.waiting.front().map_or(time, |packet| packet.dts)
            {
                self.shift = second - start;
            }
        }
        self.is_first = false;
        self.emit(held, out);
        while let Some(packet) = self.waiting.pop_front() {
            self.emit(packet, out);
        }
    }

    fn flush(&mut self, out: &mut Output) {
        let last = self.waiting.back().or(self.held.as_ref());
        let end = last.and_then(|packet| {
            let duration = i64::try_from(packet.duration.unwrap_or(0)).ok()?;
            packet.dts?.checked_add(duration)
        });
        let is_open = self.is_first && !self.waiting.is_empty();
        self.release(end, is_open, out);
    }

    fn emit(&self, mut packet: AvPacket, out: &mut Output) {
        packet.pts = packet.pts.or(packet.dts).map(|pts| pts - self.shift);
        out.push(packet);
    }
}

/// The position after a start code with this last byte.
fn after_start_code(data: &[u8], code: u8) -> Option<usize> {
    let pos = data.windows(4).position(|bytes| bytes == [0, 0, 1, code])?;
    Some(pos + 4)
}

fn mpeg_picture(data: &[u8]) -> Option<Picture> {
    let pos = after_start_code(data, 0x00)?;
    // temporal_reference (10 bits), picture_coding_type (3 bits)
    match data.get(pos + 1)? >> 3 & 7 {
        3 => Some(Picture::Bidirectional),
        _ => Some(Picture::Reference),
    }
}

fn asp_picture(data: &[u8]) -> Option<Picture> {
    let pos = after_start_code(data, 0xB6)?;
    match data.get(pos)? >> 6 {
        2 => Some(Picture::Bidirectional),
        _ => Some(Picture::Reference),
    }
}

/// The sequence header and, for MPEG-2, the sequence extension after it.
fn sequence_header(data: &[u8]) -> Option<&[u8]> {
    const EXTENSION: u8 = 0xB5;
    const SEQUENCE_EXTENSION: u8 = 1;
    let start = after_start_code(data, 0xB3)? - 4;
    let data = &data[start..];
    let mut end = 4;
    loop {
        let next = data[end..]
            .windows(3)
            .position(|bytes| bytes == [0, 0, 1])
            .map(|pos| end + pos);
        let Some(next) = next else {
            return Some(data);
        };
        match data.get(next + 3..next + 5) {
            Some(&[EXTENSION, kind]) if kind >> 4 == SEQUENCE_EXTENSION => end = next + 4,
            _ => return Some(&data[..next]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{pop_all, video_info};
    use ffmpeg_next::codec::Id;

    const SEQUENCE: [u8; 12] = [0, 0, 1, 0xB3, 0x14, 0, 0xF0, 0x21, 0xFF, 0xFF, 0xE0, 0x18];
    const EXTENSION: [u8; 10] = [0, 0, 1, 0xB5, 0x14, 0x8A, 0, 1, 0, 0];

    /// A picture whose decoding slot is `slot`. `types` are 1 for I, 2 for P, 3 for B.
    fn mpeg2(kind: u8, slot: i64, pts: Option<i64>) -> AvPacket {
        AvPacket {
            data: vec![0, 0, 1, 0, 0, kind << 3, 0xFF, 0xF8],
            pts,
            dts: Some(slot * 40),
            duration: Some(40),
            ..AvPacket::default()
        }
    }

    fn times(packets: Vec<AvPacket>, codec: Id) -> Vec<(i64, i64)> {
        let mut info = video_info(codec);
        info.extradata = SEQUENCE.to_vec();
        let mut packetizer = super::super::create(&info, &PacketizerOptions::default()).unwrap();
        for packet in packets {
            packetizer.push(packet).unwrap();
        }
        packetizer.flush().unwrap();
        let frames = pop_all(&mut *packetizer);
        frames
            .iter()
            .map(|(sort_ts, frame)| (*sort_ts, frame.timestamp))
            .collect()
    }

    #[test]
    fn a_raw_stream_gets_presentation_times() {
        let b = |slot| mpeg2(3, slot, Some(slot * 40));
        let packets = |first| {
            vec![
                mpeg2(1, 0, first),
                mpeg2(2, 1, None),
                b(2),
                b(3),
                mpeg2(2, 4, None),
                b(5),
            ]
        };
        // Shown: I B B P B P
        let expected = [
            (0, 0),
            (40, 120),
            (80, 40),
            (120, 80),
            (160, 200),
            (200, 160),
        ];
        assert_eq!(times(packets(None), Id::MPEG2VIDEO), expected);
        // libavformat says this for the first picture of MPEG-1 streams.
        assert_eq!(times(packets(Some(0)), Id::MPEG1VIDEO), expected);
    }

    #[test]
    fn pictures_may_be_shown_before_the_first_one() {
        // Stored I B P, shown B I P.
        let packets = vec![mpeg2(1, 0, None), mpeg2(3, 1, Some(40)), mpeg2(2, 2, None)];
        let expected = [(0, 40), (40, 0), (80, 80)];
        assert_eq!(times(packets, Id::MPEG2VIDEO), expected);
    }

    #[test]
    fn known_presentation_times_are_kept() {
        let packets = vec![
            mpeg2(1, 0, Some(40)),
            mpeg2(2, 1, Some(160)),
            mpeg2(3, 2, Some(80)),
            // As in program streams that do not time every picture.
            mpeg2(2, 4, None),
            mpeg2(3, 5, Some(200)),
            mpeg2(2, 6, Some(280)),
        ];
        let expected = [
            (0, 40),
            (40, 160),
            (80, 80),
            (160, 240),
            (200, 200),
            (240, 280),
        ];
        assert_eq!(times(packets, Id::MPEG2VIDEO), expected);
        // Without B-pictures decoding and presentation are the same.
        let packets = (0..3).map(|i| mpeg2(2, i, Some(i * 40))).collect();
        let expected = [(0, 0), (40, 40), (80, 80)];
        assert_eq!(times(packets, Id::MPEG2VIDEO), expected);
        assert_eq!(
            times(vec![mpeg2(1, 1, Some(40))], Id::MPEG2VIDEO),
            [(40, 40)]
        );
    }

    #[test]
    fn asp_pictures_are_reordered_too() {
        let picture = |kind: u8, slot: i64, pts| AvPacket {
            data: vec![0, 0, 1, 0xB6, kind << 6 | 0x10, 1],
            ..mpeg2(1, slot, pts)
        };
        let packets = vec![
            picture(0, 0, None),
            picture(1, 1, None),
            picture(2, 2, Some(80)),
            picture(1, 3, None),
        ];
        let expected = [(0, 0), (40, 80), (80, 40), (120, 120)];
        assert_eq!(times(packets, Id::MPEG4), expected);
    }

    #[test]
    fn the_private_data_is_the_sequence_header() {
        let group = [0, 0, 1, 0xB8, 0, 8, 0, 0];
        let data = [&[0, 0, 1, 9][..], &SEQUENCE, &EXTENSION, &group].concat();
        let expected = [&SEQUENCE[..], &EXTENSION].concat();
        assert_eq!(sequence_header(&data), Some(expected.as_slice()));
        assert_eq!(sequence_header(&SEQUENCE), Some(&SEQUENCE[..]));
        assert_eq!(sequence_header(&group), None);

        // It is taken from the first packet when the extradata has none.
        let info = video_info(Id::MPEG2VIDEO);
        let opts = PacketizerOptions::default();
        let mut packetizer = create(&info, &opts, "V_MPEG2").unwrap();
        assert_eq!(packetizer.entry(), None);
        let mut packet = mpeg2(1, 0, Some(40));
        packet.data = [data, packet.data].concat();
        packetizer.push(packet).unwrap();
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(expected.as_slice()));
    }
}
