//! Reading packets with libavformat.

use std::collections::VecDeque;

use ffmpeg_next::format::context::Input;
use ffmpeg_next::format::stream::Disposition;
use ffmpeg_next::{Packet, codec, media};

use super::PacketReader;
use super::decode::PcmDecoder;
use super::ffi::{self, AvChapter};
use super::io::{self, AvInput};
use super::stream_info::AvStreamInfo;
use crate::chapters::{FlatChapter, from_flat};
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::packetizer::{self, PacketizerOptions};
use crate::source::{Attachment, ContainerInfo};

/// The option of the demuxers for raw video that gives the frame rate as a fraction. It is the
/// rate of streams that do not tell theirs; [`Demuxer`] applies it to the others, too.
pub const FRAME_RATE: &str = "framerate";

/// Demuxers for raw video, which report the option [`FRAME_RATE`], or its default, as the frame
/// rate even when the packets have other durations.
const RAW_VIDEO: [&str; 7] = [
    "h264",
    "hevc",
    "vvc",
    "mpegvideo",
    "m4v",
    "cavsvideo",
    "vc1",
];

/// An opened file.
pub struct Demuxer {
    input: Input,
    format_name: String,
    size: u64,
    streams: Vec<AvStreamInfo>,
    /// By stream; for the streams that have to be decoded.
    decoders: Vec<Option<PcmDecoder>>,
    /// By stream, what is subtracted from all times, in units of the time base.
    origins: Vec<i64>,
    container: ContainerInfo,
    /// Packets that were read and not delivered yet.
    queue: VecDeque<(usize, Packet)>,
    at_end: bool,
    corrupt_packets: u64,
}

impl Demuxer {
    /// Opens an input; see [`io::open`] for the first three arguments.
    ///
    /// Formats such as MPEG-TS begin at any time. With `zero_origin`, their times are moved so
    /// that the first audio or video stream begins at 0.
    pub fn open(
        input: AvInput,
        format: Option<&str>,
        options: &[(&str, String)],
        zero_origin: bool,
    ) -> Result<Self, Error> {
        let input = io::open(input, format, options)?;
        let streams: Vec<_> = input
            .streams()
            .map(|stream| ffi::stream_info(&stream))
            .collect();
        let mut demuxer = Self {
            format_name: input.format().name().to_owned(),
            size: ffi::io_size(&input),
            decoders: streams.iter().map(|_| None).collect(),
            origins: vec![0; streams.len()],
            container: ContainerInfo::default(),
            queue: VecDeque::new(),
            at_end: false,
            corrupt_packets: 0,
            input,
            streams,
        };
        if RAW_VIDEO.contains(&demuxer.format_name()) {
            let rate = options.iter().find(|(name, _)| *name == FRAME_RATE);
            demuxer.repair_frame_rate(rate.and_then(|(_, rate)| parse_rate(rate)))?;
        }
        demuxer.open_decoders()?;
        let mut origin = 0;
        if zero_origin && ffi::is_ts_discont(&demuxer.input) {
            origin = demuxer.move_origin();
        }
        demuxer.container = demuxer.describe_container(origin);
        // The pictures are attachments now.
        for index in 0..demuxer.streams.len() {
            if is_attached_picture(&demuxer.streams[index]) {
                ffi::set_discard(&mut demuxer.input, index, true);
            }
        }
        Ok(demuxer)
    }

    /// Makes the frame rate of a raw stream agree with its packets. A rate from the user wins:
    /// then the time base changes, so that a frame lasts as long as the user wants.
    fn repair_frame_rate(&mut self, wanted: Option<(i32, i32)>) -> Result<(), Error> {
        self.read_packet()?;
        let (Some(stream), Some((_, packet))) = (self.streams.first_mut(), self.queue.front())
        else {
            return Ok(());
        };
        let duration = packet.duration();
        if duration <= 0 {
            return Ok(());
        }
        if let Some((num, den)) = wanted {
            stream.time_base = ffi::reduce(den.into(), i64::from(num).saturating_mul(duration));
        }
        let (num, den) = stream.time_base;
        stream.avg_frame_rate = ffi::reduce(den.into(), i64::from(num).saturating_mul(duration));
        stream.r_frame_rate = stream.avg_frame_rate;
        Ok(())
    }

    /// Prepares to decode the PCM streams in a form that no packetizer takes.
    fn open_decoders(&mut self) -> Result<(), Error> {
        for (index, info) in self.streams.iter_mut().enumerate() {
            let is_pcm = info.codec.name().starts_with("pcm_");
            if !is_pcm || info.sample_rate == 0 || info.channels == 0 {
                continue;
            }
            let options = PacketizerOptions::default();
            if matches!(
                packetizer::create(info, &options),
                Err(Error::Unsupported(_))
            ) && let Some(stream) = self.input.stream(index)
            {
                let (decoder, decoded) = PcmDecoder::new(stream.parameters().clone(), info)?;
                self.decoders[index] = Some(decoder);
                *info = decoded;
            }
        }
        Ok(())
    }

    /// Makes the first audio or video stream begin at 0 and returns the time where it began, in
    /// nanoseconds.
    fn move_origin(&mut self) -> i64 {
        let streams = self.streams.iter();
        let starts = streams
            .filter(|info| matches!(info.medium, media::Type::Audio | media::Type::Video))
            .filter_map(|info| Some((info.start_time?, info.time_base)));
        let first = starts.min_by_key(|&(start, time_base)| to_ns(start, time_base));
        let Some((start, time_base)) = first else {
            return 0;
        };
        for (info, origin) in self.streams.iter_mut().zip(&mut self.origins) {
            *origin = rescale(start, time_base, info.time_base);
            info.start_time = info.start_time.map(|time| time - *origin);
        }
        to_ns(start, time_base)
    }

    fn describe_container(&self, origin: i64) -> ContainerInfo {
        let metadata = ffi::metadata(&self.input);
        let title = value_of(&metadata, "title");
        let duration = u64::try_from(self.input.duration()).ok();
        let duration = duration.filter(|&duration| duration > 0);
        let duration = duration.map(|duration| duration.saturating_mul(1000));
        let attachments = self.input.streams().zip(&self.streams);
        let attachments = attachments
            .filter_map(|(stream, info)| attachment(info, || ffi::attached_picture(&stream)));
        let mut properties = Vec::new();
        properties.extend(duration.map(|duration| ("duration".to_owned(), duration.into())));
        properties.extend(title.map(|title| ("title".to_owned(), title.into())));
        ContainerInfo {
            format: self.input.format().description().to_owned(),
            title: title.map(str::to_owned),
            duration,
            chapters: chapters(&ffi::chapters(&self.input), origin),
            attachments: attachments.collect(),
            properties,
            ..ContainerInfo::default()
        }
    }

    /// Moves all streams near a time of one of them; see [`ffi::seek_stream`]. The time is in the
    /// time base of the stream and on the time line of the packets.
    pub fn seek(&mut self, stream: usize, time: i64, backward: bool) -> Result<(), Error> {
        let origin = self.origins.get(stream).copied().unwrap_or(0);
        ffi::seek_stream(&mut self.input, stream, time + origin, backward)?;
        self.queue.clear();
        self.at_end = false;
        for decoder in self.decoders.iter_mut().flatten() {
            decoder.reset();
        }
        Ok(())
    }

    /// Reads one packet of the file into the queue, or none when it is not wanted.
    fn read_packet(&mut self) -> Result<(), Error> {
        let mut packet = Packet::empty();
        match packet.read(&mut self.input) {
            Ok(()) => {}
            Err(ffmpeg_next::Error::Eof) => {
                self.at_end = true;
                for (index, decoder) in self.decoders.iter_mut().enumerate() {
                    if let Some(decoder) = decoder {
                        decoder.decode(None, |packet| self.queue.push_back((index, packet)))?;
                    }
                }
                return Ok(());
            }
            Err(err) => return Err(err.into()),
        }
        let index = packet.stream();
        // Streams that appear later have no description, so nobody can use them.
        let Some(info) = self.streams.get(index) else {
            return Ok(());
        };
        let flags = ffi::packet_flags(&packet);
        let is_unwanted = flags.discard && !is_priming(info, packet.pts());
        if is_unwanted || is_attached_picture(info) {
            return Ok(());
        }
        if flags.corrupt {
            self.corrupt_packets += 1;
            return Ok(());
        }
        let origin = self.origins[index];
        packet.set_pts(packet.pts().map(|time| time - origin));
        packet.set_dts(packet.dts().map(|time| time - origin));
        match &mut self.decoders[index] {
            Some(decoder) => {
                let queue = &mut self.queue;
                let damaged = decoder.damaged();
                decoder.decode(Some(&packet), |packet| queue.push_back((index, packet)))?;
                self.corrupt_packets += decoder.damaged() - damaged;
            }
            None => self.queue.push_back((index, packet)),
        }
        Ok(())
    }
}

impl PacketReader for Demuxer {
    fn format_name(&self) -> &str {
        &self.format_name
    }

    fn streams(&self) -> &[AvStreamInfo] {
        &self.streams
    }

    /// # Panics
    ///
    /// When there is no stream with this number.
    fn parameters(&self, stream: usize) -> codec::Parameters {
        if self.decoders[stream].is_some() {
            return ffi::pcm_parameters(&self.streams[stream]);
        }
        let stream = self.input.stream(stream);
        let stream = stream.expect("every description belongs to a stream");
        stream.parameters().clone()
    }

    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn next(&mut self) -> Result<Option<(usize, Packet)>, Error> {
        while self.queue.is_empty() && !self.at_end {
            self.read_packet()?;
        }
        Ok(self.queue.pop_front())
    }

    fn position(&self) -> (u64, u64) {
        let done = if self.at_end {
            self.size
        } else {
            ffi::io_position(&self.input).min(self.size)
        };
        (done, self.size)
    }

    fn take_warnings(&mut self) -> Vec<String> {
        match std::mem::take(&mut self.corrupt_packets) {
            0 => Vec::new(),
            count => vec![format!("{count} corrupt packet(s) were left out")],
        }
    }
}

/// Whether a packet has the samples in front of the first one to be played. libavformat marks it
/// as one to be thrown away, but the decoder needs it, and CodecDelay tells players to skip it.
fn is_priming(info: &AvStreamInfo, pts: Option<i64>) -> bool {
    let Ok(rate) = i32::try_from(info.sample_rate) else {
        return false;
    };
    let delay = rescale(info.initial_padding.into(), (1, rate), info.time_base);
    delay > 0 && pts.is_some_and(|pts| pts >= -delay)
}

/// Whether a video stream is only a picture that belongs to the file.
pub(crate) fn is_attached_picture(info: &AvStreamInfo) -> bool {
    Disposition::from_bits_truncate(info.disposition as _).contains(Disposition::ATTACHED_PIC)
}

/// The value of a metadata entry that is not empty.
pub(crate) fn value_of<'a>(metadata: &'a [(String, String)], key: &str) -> Option<&'a str> {
    let mut entries = metadata.iter();
    let (_, value) = entries.find(|(other, _)| other.eq_ignore_ascii_case(key))?;
    Some(value.as_str()).filter(|value| !value.is_empty())
}

fn attachment(info: &AvStreamInfo, picture: impl FnOnce() -> Vec<u8>) -> Option<Attachment> {
    let name = value_of(&info.metadata, "filename");
    let mime = value_of(&info.metadata, "mimetype");
    let (name, mime, data) = if info.medium == media::Type::Attachment {
        let mime = mime.unwrap_or("application/octet-stream");
        (name.unwrap_or("attachment"), mime, info.extradata.clone())
    } else if is_attached_picture(info) {
        let (default_name, default_mime) = match info.codec {
            codec::Id::MJPEG => ("cover.jpg", "image/jpeg"),
            codec::Id::PNG => ("cover.png", "image/png"),
            codec::Id::BMP => ("cover.bmp", "image/bmp"),
            codec::Id::WEBP => ("cover.webp", "image/webp"),
            codec::Id::GIF => ("cover.gif", "image/gif"),
            _ => return None,
        };
        let (name, mime) = (name.unwrap_or(default_name), mime.unwrap_or(default_mime));
        (name, mime, picture())
    } else {
        return None;
    };
    (!data.is_empty()).then(|| Attachment {
        name: name.to_owned(),
        mime: mime.to_owned(),
        description: None,
        uid: None,
        data,
    })
}

/// One edition with all chapters, whose times are relative to `origin` nanoseconds.
fn chapters(list: &[AvChapter], origin: i64) -> Option<Element> {
    let chapters: Vec<_> = list
        .iter()
        .map(|chapter| {
            let time = |time| {
                let time = to_ns(time, chapter.time_base).saturating_sub(origin);
                u64::try_from(time).unwrap_or(0)
            };
            FlatChapter {
                start: time(chapter.start),
                end: chapter.end.map(time),
                name: value_of(&chapter.metadata, "title")
                    .unwrap_or_default()
                    .to_owned(),
            }
        })
        .collect();
    if chapters.is_empty() {
        return None;
    }
    let mut chapters = from_flat(chapters);
    let editions = chapters.children_mut().iter_mut();
    let atoms = editions.flat_map(|edition| edition.children_mut());
    for child in atoms.flat_map(|atom| atom.children_mut()) {
        if child.id == ids::CHAPTER_DISPLAY {
            child.set(Element::text(ids::CHAP_LANGUAGE, "und"));
        }
    }
    Some(chapters)
}

/// Reads a fraction or a whole number.
fn parse_rate(rate: &str) -> Option<(i32, i32)> {
    let (num, den) = rate.split_once('/').unwrap_or((rate, "1"));
    let rate = (num.parse().ok()?, den.parse().ok()?);
    (rate.0 > 0 && rate.1 > 0).then_some(rate)
}

/// Turns a time in units of `time_base` seconds into nanoseconds, rounded to the nearest.
pub(crate) fn to_ns(time: i64, time_base: (i32, i32)) -> i64 {
    rescale(time, time_base, (1, 1_000_000_000))
}

/// Turns a time in units of `from` seconds into units of `to` seconds, rounded to the nearest.
pub(crate) fn rescale(time: i64, from: (i32, i32), to: (i32, i32)) -> i64 {
    let num = i128::from(from.0) * i128::from(to.1);
    let den = i128::from(from.1) * i128::from(to.0);
    if den <= 0 {
        return 0;
    }
    let time = (i128::from(time) * num + den / 2).div_euclid(den);
    time.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_rounded_to_the_nearest() {
        assert_eq!(to_ns(1, (1, 90_000)), 11_111);
        assert_eq!(to_ns(-1, (1, 90_000)), -11_111);
        assert_eq!(to_ns(1, (1001, 24_000)), 41_708_333);
        assert_eq!(rescale(135, (1, 90_000), (1, 1000)), 2);
        assert_eq!(rescale(-134, (1, 90_000), (1, 1000)), -1);
        assert_eq!(to_ns(i64::MAX, (1, 1)), i64::MAX);
    }

    #[test]
    fn rates_are_positive_fractions() {
        assert_eq!(parse_rate("24000/1001"), Some((24000, 1001)));
        assert_eq!(parse_rate("25"), Some((25, 1)));
        for wrong in ["0", "1/0", "-1", "25fps", ""] {
            assert_eq!(parse_rate(wrong), None, "{wrong}");
        }
    }
}
