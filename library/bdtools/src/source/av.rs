//! Inputs that FFmpeg demuxes. Its packets become Matroska frames, either as they are or after they
//! were encoded again.

mod encoded;
mod queue;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use ffmpeg_next::format::stream::Disposition;
use ffmpeg_next::{Packet, media};
use serde_json::Value as Json;

use super::{
    ContainerInfo, Source, SourceFrame, SourceTrack, check_selection, dimensions, push_property,
};
use crate::av::PacketReader;
use crate::av::demux::{is_attached_picture, to_ns, value_of};
use crate::av::ffi::{self, Bsf};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::{self, Language, Normalize, Tables};
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::{self, TrackKind};
use crate::mux::options::{EncodeSpec, InputSpec, TrackOptions};
use crate::packetizer::{self, AvPacket, Packetizer, PacketizerOptions};
use crate::report::Reporter;
use encoded::EncodedStream;
use queue::FrameQueue;

/// How much is read at most to complete the TrackEntries: a time in nanoseconds and a size.
const MAX_PRIMING_TIME: i64 = 20_000_000_000;
const MAX_PRIMING_SIZE: usize = 64 << 20;

/// What happens to a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackPlan {
    Copy(PacketizerOptions),
    Encode(EncodeSpec),
}

/// What the options of an input say about a track. This is the usual `plan` for
/// [`PacketizedSource::new`]; an error means that the options do not fit the track.
pub fn track_plan(input: &InputSpec, tid: u64, info: &AvStreamInfo) -> Result<TrackPlan, Error> {
    let kind = kind_of(info.medium).expect("only streams with a kind become tracks");
    Ok(match input.encode_spec(tid, kind)? {
        Some(spec) => TrackPlan::Encode(spec),
        None => TrackPlan::Copy(packetizer_options(&input.track_options(tid))),
    })
}

/// The options that the packetizers carry out.
fn packetizer_options(options: &TrackOptions) -> PacketizerOptions {
    PacketizerOptions {
        reduce_to_core: options.reduce_to_core,
        remove_dialnorm: options.remove_dialog_normalization_gain,
        aac_is_sbr: options.aac_is_sbr,
        fix_timing: options.fix_bitstream_timing_information == Some(true),
        default_duration: options.default_duration,
        fourcc: options.fourcc,
    }
}

/// Turns the packets of a [`PacketReader`] into frames.
///
/// The ID of a track is its place among the video, audio and subtitle streams. Attached pictures
/// do not count, nor does the enhancement layer that belongs to another stream.
pub struct PacketizedSource<R> {
    reader: R,
    tracks: Vec<SourceTrack>,
    /// What reading needs to know about each track; `None` for those that are not read.
    feeds: Vec<Option<TrackFeed>>,
    /// By stream.
    routes: Vec<Route>,
    queue: FrameQueue,
    finished: bool,
}

/// Where the packets of a stream go. The numbers are places in the list of tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Ignored,
    Track(usize),
    Enhancement(usize),
}

/// What happens to the packets of a track.
struct TrackFeed {
    tid: u64,
    way: Way,
    /// Packets that a decoder, a filter or the packetizer refused.
    damaged: u64,
    /// Packets of the enhancement layer without a frame; known at the end.
    unmatched: u64,
    /// Frames that had no place in an encoded track; known at the end.
    dropped: u64,
}

enum Way {
    Copy(CopiedStream),
    Encode(Box<EncodedStream>),
}

struct CopiedStream {
    base: FilteredStream,
    enhancement: Option<FilteredStream>,
    packetizer: Box<dyn Packetizer>,
}

struct FilteredStream {
    time_base: (i32, i32),
    filters: Vec<Bsf>,
}

impl<R: PacketReader> PacketizedSource<R> {
    /// Prepares all tracks. This reads the first packets when they are needed to describe a track.
    ///
    /// `plan` is asked for each track with its ID; see [`track_plan`]. `tids` gives the ID of each
    /// stream by its position in [`PacketReader::streams`], and other streams are ignored;
    /// libavformat does not tell the TrackNumber of a Matroska file, so the ID of the stream would
    /// not do. A stream that cannot become a track is reported and is there as an unsupported
    /// track.
    pub fn new(
        reader: R,
        plan: &dyn Fn(u64, &AvStreamInfo) -> Result<TrackPlan, Error>,
        tids: Option<&BTreeMap<usize, u64>>,
        langs: &Tables,
        reporter: &mut dyn Reporter,
    ) -> Result<Self, Error> {
        let pair = reader.enhancement_pair();
        let routes = routes(reader.streams(), pair, tids);
        let mut source = Self {
            tracks: Vec::new(),
            feeds: Vec::new(),
            routes: Vec::new(),
            queue: FrameQueue::default(),
            finished: false,
            reader,
        };
        let explicit_default = kinds_with_default(source.reader.streams());
        for (stream, route) in routes.iter().enumerate() {
            let Route::Track(place) = *route else {
                continue;
            };
            let info = &source.reader.streams()[stream];
            let tid = tids.map_or(place as u64, |tids| tids[&stream]);
            let has_default = explicit_default.contains(&info.medium);
            let mut track = describe(tid, info, has_default, langs);
            let enhancement = pair.filter(|&(base, _)| base == stream);
            let enhancement = enhancement.map(|(_, enhancement)| enhancement);
            let way = match plan(tid, info)? {
                TrackPlan::Copy(options) => {
                    CopiedStream::new(&source.reader, stream, enhancement, &options).map(Way::Copy)
                }
                TrackPlan::Encode(spec) => {
                    if enhancement.is_some() {
                        reporter.warn(&format!(
                            "track {tid}: the Dolby Vision enhancement layer is left out, because \
                             the video is encoded"
                        ));
                    }
                    let parameters = source.reader.parameters(stream);
                    EncodedStream::new(parameters, info, &spec)
                        .map(|stream| Way::Encode(Box::new(stream)))
                }
            };
            let feed = way.map(|way| TrackFeed::new(tid, way));
            match feed {
                Ok(feed) => {
                    track.supported = true;
                    source.feeds.push(Some(feed));
                }
                Err(err @ Error::Unsupported(_)) => {
                    reporter.warn(&format!("track {tid}: {err}"));
                    source.feeds.push(None);
                }
                Err(err) => return Err(err),
            }
            source.tracks.push(track);
        }
        source.routes = routes;
        let feeds = source.feeds.iter().flatten();
        let encoded = feeds.filter(|feed| matches!(feed.way, Way::Encode(_)));
        source.queue = FrameQueue::new(encoded.map(|feed| feed.tid));
        source.prime()?;
        source.complete_tracks(reporter);
        Ok(source)
    }

    /// Reads until all tracks can be described.
    fn prime(&mut self) -> Result<(), Error> {
        let mut size = 0;
        let mut first = None;
        let has_entry = |feed: &TrackFeed| feed.entry().is_some();
        while !self.finished && !self.feeds.iter().flatten().all(has_entry) {
            let Some((stream, packet)) = self.reader.next()? else {
                self.finish()?;
                break;
            };
            size += packet.size();
            let time = packet.dts().or(packet.pts());
            let time = time.map(|time| to_ns(time, self.reader.streams()[stream].time_base));
            let length = time.map_or(0, |time| time - *first.get_or_insert(time));
            self.push(stream, &packet)?;
            if size >= MAX_PRIMING_SIZE || length >= MAX_PRIMING_TIME {
                break;
            }
        }
        Ok(())
    }

    /// Fills in what the packetizers know, and gives up the tracks that are still unknown.
    fn complete_tracks(&mut self, reporter: &mut dyn Reporter) {
        for (track, feed) in self.tracks.iter_mut().zip(&mut self.feeds) {
            let Some(ready) = feed else {
                continue;
            };
            if let Some(packetizer) = ready.packetizer() {
                packetizer.codec_id().clone_into(&mut track.codec_id);
            }
            match ready.entry() {
                Some(entry) => track.entry = entry,
                None => {
                    reporter.warn(&format!(
                        "track {}: the headers of the codec are missing",
                        track.tid
                    ));
                    track.supported = false;
                    *feed = None;
                    self.queue.retain(|tid| tid != track.tid);
                }
            }
            add_media_properties(track);
        }
    }

    /// Sends a packet to its track.
    fn push(&mut self, stream: usize, packet: &Packet) -> Result<(), Error> {
        let (place, is_enhancement) = match self.routes[stream] {
            Route::Ignored => return Ok(()),
            Route::Track(place) => (place, false),
            Route::Enhancement(place) => (place, true),
        };
        let Some(feed) = &mut self.feeds[place] else {
            return Ok(());
        };
        feed.push(packet, is_enhancement, &mut self.queue)
    }

    /// Collects the frames that waited for other packets.
    fn finish(&mut self) -> Result<(), Error> {
        self.finished = true;
        for feed in self.feeds.iter_mut().flatten() {
            feed.finish(&mut self.queue)?;
        }
        self.queue.finish();
        Ok(())
    }
}

impl<R: PacketReader> Source for PacketizedSource<R> {
    fn container(&self) -> &ContainerInfo {
        self.reader.container()
    }

    fn tracks(&self) -> &[SourceTrack] {
        &self.tracks
    }

    fn select(&mut self, tids: &[u64]) -> Result<(), Error> {
        check_selection(&self.tracks, tids)?;
        for (track, feed) in self.tracks.iter().zip(&mut self.feeds) {
            if !tids.contains(&track.tid) {
                *feed = None;
            }
        }
        self.queue.retain(|tid| tids.contains(&tid));
        Ok(())
    }

    fn read(&mut self) -> Result<Option<SourceFrame>, Error> {
        loop {
            if let Some(frame) = self.queue.pop() {
                return Ok(Some(frame));
            }
            if self.finished {
                return Ok(None);
            }
            match self.reader.next()? {
                Some((stream, packet)) => self.push(stream, &packet)?,
                None => self.finish()?,
            }
        }
    }

    fn position(&self) -> (u64, u64) {
        self.reader.position()
    }

    fn encoded_frames(&self) -> Option<u64> {
        let feeds = self.tracks.iter().zip(&self.feeds);
        let mut videos = feeds.filter(|(track, _)| track.kind == TrackKind::Video);
        videos.find_map(|(_, feed)| match &feed.as_ref()?.way {
            Way::Copy(_) => None,
            Way::Encode(stream) => Some(stream.transcoder().encoded_frames()),
        })
    }

    fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = self.reader.take_warnings();
        for feed in self.feeds.iter_mut().flatten() {
            let count = std::mem::take(&mut feed.damaged);
            if count > 0 {
                warnings.push(format!(
                    "track {}: {count} damaged packet(s) were left out",
                    feed.tid
                ));
            }
            let count = std::mem::take(&mut feed.unmatched);
            if count > 0 {
                warnings.push(format!(
                    "track {}: {count} packet(s) of the Dolby Vision enhancement layer belong to \
                     no frame and were left out",
                    feed.tid
                ));
            }
            let count = std::mem::take(&mut feed.dropped);
            if count > 0 {
                warnings.push(format!(
                    "track {}: {count} frame(s) that do not come after the one before were left \
                     out",
                    feed.tid
                ));
            }
        }
        warnings
    }
}

impl TrackFeed {
    fn new(tid: u64, way: Way) -> Self {
        Self {
            tid,
            way,
            damaged: 0,
            unmatched: 0,
            dropped: 0,
        }
    }

    fn packetizer(&self) -> Option<&dyn Packetizer> {
        match &self.way {
            Way::Copy(stream) => Some(&*stream.packetizer),
            Way::Encode(stream) => stream.packetizer(),
        }
    }

    /// The TrackEntry, once it is known.
    fn entry(&self) -> Option<Element> {
        self.packetizer()?.entry()
    }

    fn push(
        &mut self,
        packet: &Packet,
        is_enhancement: bool,
        queue: &mut FrameQueue,
    ) -> Result<(), Error> {
        let tid = self.tid;
        let mut out = |(sort_ts, frame)| {
            queue.push(SourceFrame {
                tid,
                sort_ts,
                frame,
            });
        };
        match &mut self.way {
            // The enhancement layer does not fit another picture.
            Way::Encode(_) if is_enhancement => Ok(()),
            Way::Encode(stream) => stream
                .push(Some(packet), &mut out)
                .map_err(|err| encoding_error(tid, &err)),
            Way::Copy(stream) => {
                let result = stream.push(packet, is_enhancement);
                std::iter::from_fn(|| stream.packetizer.pop()).for_each(out);
                match result {
                    // A broken packet does not make the rest of the file unreadable.
                    Err(Error::Av(_) | Error::Invalid(_)) => {
                        self.damaged += 1;
                        Ok(())
                    }
                    result => result,
                }
            }
        }
    }

    /// Ends the streams and collects the last frames.
    fn finish(&mut self, queue: &mut FrameQueue) -> Result<(), Error> {
        let tid = self.tid;
        let mut out = |(sort_ts, frame)| {
            queue.push(SourceFrame {
                tid,
                sort_ts,
                frame,
            });
        };
        match &mut self.way {
            Way::Encode(stream) => {
                let result = stream.push(None, &mut out);
                self.damaged += stream.transcoder().damaged();
                self.dropped += stream.transcoder().dropped_frames();
                result.map_err(|err| encoding_error(tid, &err))
            }
            Way::Copy(stream) => {
                self.damaged += stream.finish();
                std::iter::from_fn(|| stream.packetizer.pop()).for_each(out);
                self.unmatched = stream.packetizer.unmatched_enhancements();
                Ok(())
            }
        }
    }
}

/// Unlike a broken packet, a broken encoder ends the work.
fn encoding_error(tid: u64, err: &Error) -> Error {
    Error::Encode(format!("track {tid}: {err}"))
}

impl CopiedStream {
    /// Prepares a track whose packets are copied. The numbers are streams of the reader.
    fn new(
        reader: &impl PacketReader,
        stream: usize,
        enhancement: Option<usize>,
        options: &PacketizerOptions,
    ) -> Result<Self, Error> {
        // This also refuses the stream before a filter sees parameters that make no sense.
        packetizer::create(&reader.streams()[stream], options)?;
        let (base, info) = FilteredStream::new(reader, stream, options)?;
        let mut packetizer = packetizer::create(&info, options)?;
        let mut filtered_enhancement = None;
        if let Some(enhancement) = enhancement {
            let (stream, info) = FilteredStream::new(reader, enhancement, options)?;
            packetizer.add_enhancement(&info)?;
            filtered_enhancement = Some(stream);
        }
        Ok(Self {
            base,
            enhancement: filtered_enhancement,
            packetizer,
        })
    }

    fn push(&mut self, packet: &Packet, is_enhancement: bool) -> Result<(), Error> {
        let packetizer = &mut self.packetizer;
        match &mut self.enhancement {
            Some(stream) if is_enhancement => stream.push(Some(packet), 0, &mut |packet| {
                packetizer.push_enhancement(packet)
            }),
            _ => self
                .base
                .push(Some(packet), 0, &mut |packet| packetizer.push(packet)),
        }
    }

    /// Sends the end of the streams and returns the number of errors.
    fn finish(&mut self) -> u64 {
        let packetizer = &mut self.packetizer;
        let mut results = vec![
            self.base
                .push(None, 0, &mut |packet| packetizer.push(packet)),
        ];
        if let Some(stream) = &mut self.enhancement {
            results.push(stream.push(None, 0, &mut |packet| packetizer.push_enhancement(packet)));
        }
        results.push(packetizer.flush());
        results.iter().filter(|result| result.is_err()).count() as u64
    }
}

impl FilteredStream {
    /// Makes the filters that the packetizer of the stream needs, and the description of the
    /// stream after them.
    fn new(
        reader: &impl PacketReader,
        stream: usize,
        options: &PacketizerOptions,
    ) -> Result<(Self, AvStreamInfo), Error> {
        let mut info = reader.streams()[stream].clone();
        let mut filters = Vec::new();
        for (name, args) in packetizer::bsf_chain(&info, options) {
            let parameters = reader.parameters(stream);
            let bsf = Bsf::new(name, args.as_deref(), &parameters, info.time_base)?;
            let extradata = bsf.out_extradata();
            if !extradata.is_empty() {
                info.extradata = extradata;
            }
            filters.push(bsf);
        }
        let time_base = info.time_base;
        Ok((Self { time_base, filters }, info))
    }

    /// Sends a packet, or the end of the stream, through the filters from number `filter` on and
    /// hands what comes out to `out`.
    fn push(
        &mut self,
        packet: Option<&Packet>,
        filter: usize,
        out: &mut dyn FnMut(AvPacket) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(bsf) = self.filters.get_mut(filter) else {
            return packet.map_or(Ok(()), |packet| out(convert(packet, self.time_base)));
        };
        let mut result = bsf.send(packet);
        // Even a filter that refused a packet must be emptied before the next one.
        while let Some(filtered) = self.filters[filter].receive()? {
            let pushed = self.push(Some(&filtered), filter + 1, out);
            result = result.and(pushed);
        }
        if packet.is_none() {
            let flushed = self.push(None, filter + 1, out);
            result = result.and(flushed);
        }
        result
    }
}

/// Chooses the streams that become tracks.
fn routes(
    streams: &[AvStreamInfo],
    enhancement_pair: Option<(usize, usize)>,
    tids: Option<&BTreeMap<usize, u64>>,
) -> Vec<Route> {
    let mut count = 0;
    let mut routes: Vec<_> = streams
        .iter()
        .enumerate()
        .map(|(stream, info)| {
            let is_enhancement = enhancement_pair.is_some_and(|(_, other)| other == stream);
            let is_track = kind_of(info.medium).is_some()
                && !is_attached_picture(info)
                && !is_enhancement
                && tids.is_none_or(|tids| tids.contains_key(&stream));
            if !is_track {
                return Route::Ignored;
            }
            count += 1;
            Route::Track(count - 1)
        })
        .collect();
    if let Some((base, enhancement)) = enhancement_pair
        && let Route::Track(place) = routes[base]
    {
        routes[enhancement] = Route::Enhancement(place);
    }
    routes
}

fn kind_of(medium: media::Type) -> Option<TrackKind> {
    match medium {
        media::Type::Video => Some(TrackKind::Video),
        media::Type::Audio => Some(TrackKind::Audio),
        media::Type::Subtitle => Some(TrackKind::Subtitle),
        _ => None,
    }
}

/// The kinds of streams of which one is marked as the default. Then the others are known not to
/// be.
fn kinds_with_default(streams: &[AvStreamInfo]) -> Vec<media::Type> {
    let streams = streams.iter().filter(|info| !is_attached_picture(info));
    streams
        .filter(|info| disposition(info).contains(Disposition::DEFAULT))
        .map(|info| info.medium)
        .collect()
}

fn disposition(info: &AvStreamInfo) -> Disposition {
    Disposition::from_bits_truncate(info.disposition as _)
}

fn convert(packet: &Packet, time_base: (i32, i32)) -> AvPacket {
    let flags = ffi::packet_flags(packet);
    let duration = to_ns(packet.duration(), time_base);
    AvPacket {
        data: packet.data().unwrap_or_default().to_vec(),
        pts: packet.pts().map(|time| to_ns(time, time_base)),
        dts: packet.dts().map(|time| to_ns(time, time_base)),
        duration: u64::try_from(duration)
            .ok()
            .filter(|&duration| duration > 0),
        key: flags.key,
        disposable: flags.disposable,
        side_data: packet
            .side_data()
            .map(|data| (data.kind(), data.data().to_vec()))
            .collect(),
    }
}

/// Describes a track as far as the stream tells it. It is not supported yet.
fn describe(tid: u64, info: &AvStreamInfo, has_default: bool, langs: &Tables) -> SourceTrack {
    let kind = kind_of(info.medium).expect("only streams with a kind become tracks");
    let mut codec_label = ffi::codec_long_name(info.codec);
    if let Some(profile) = ffi::profile_name(info.codec, info.profile) {
        codec_label.push_str(&format!(" ({profile})"));
    }
    let track_type = Element::uint(ids::TRACK_TYPE, kind.track_type());
    let name = value_of(&info.metadata, "title");
    SourceTrack {
        tid,
        kind,
        supported: false,
        codec_id: String::new(),
        codec_label,
        entry: Element::master(ids::TRACK_ENTRY, vec![track_type]),
        uid: None,
        language: language(info, langs),
        name: name.map(str::to_owned),
        flags: flags(info, has_default),
        properties: stream_properties(info, langs),
    }
}

/// The language; `None` when the file does not know it. MPEG-TS can have several, of which the
/// first one counts.
fn language(info: &AvStreamInfo, langs: &Tables) -> Option<Language> {
    let value = value_of(&info.metadata, "language")?;
    let first = value.split(',').next()?;
    let language = lang::parse(first, langs, Normalize::Off).ok()?;
    (language.ietf != "und").then_some(language)
}

fn flags(info: &AvStreamInfo, has_default: bool) -> Vec<(ElementId, u64)> {
    let disposition = disposition(info);
    let mut flags = Vec::new();
    if has_default {
        let is_default = disposition.contains(Disposition::DEFAULT);
        flags.push((ids::FLAG_DEFAULT, is_default.into()));
    }
    for (bit, id) in [
        (Disposition::FORCED, ids::FLAG_FORCED),
        (Disposition::HEARING_IMPAIRED, ids::FLAG_HEARING_IMPAIRED),
        (Disposition::VISUAL_IMPAIRED, ids::FLAG_VISUAL_IMPAIRED),
        (Disposition::DESCRIPTIONS, ids::FLAG_TEXT_DESCRIPTIONS),
        (Disposition::ORIGINAL, ids::FLAG_ORIGINAL),
        (Disposition::COMMENT, ids::FLAG_COMMENTARY),
    ] {
        if disposition.contains(bit) {
            flags.push((id, 1));
        }
    }
    flags
}

/// The properties that do not need a packetizer.
fn stream_properties(info: &AvStreamInfo, langs: &Tables) -> Vec<(String, Json)> {
    let mut out = Vec::new();
    let disposition = disposition(info);
    let flag = |bit| Some(disposition.contains(bit));
    push_property(&mut out, "default_track", flag(Disposition::DEFAULT));
    push_property(&mut out, "forced_track", flag(Disposition::FORCED));
    let language = language(info, langs).map_or("und".to_owned(), |language| language.iso639_2);
    push_property(&mut out, "language", Some(language));
    push_property(&mut out, "number", Some(info.id));
    push_property(&mut out, "stream_id", Some(info.id));
    let name = value_of(&info.metadata, "title");
    push_property(&mut out, "track_name", name);
    if info.width > 0 && info.height > 0 {
        let size = dimensions((info.width.into(), info.height.into()));
        push_property(&mut out, "pixel_dimensions", Some(size));
    }
    let known = |value: u32| Some(value).filter(|&value| value > 0);
    push_property(&mut out, "audio_channels", known(info.channels));
    let frequency = known(info.sample_rate);
    push_property(&mut out, "audio_sampling_frequency", frequency);
    out
}

/// Adds the properties that are taken from the finished TrackEntry.
fn add_media_properties(track: &mut SourceTrack) {
    let (out, entry) = (&mut track.properties, &track.entry);
    push_property(out, "codec_id", Some(track.codec_id.as_str()));
    push_property(out, "default_duration", track::default_duration(entry));
    let display = track::display_dimensions(entry).map(dimensions);
    push_property(out, "display_dimensions", display);
    push_property(out, "audio_bits_per_sample", track::bit_depth(entry));
}
