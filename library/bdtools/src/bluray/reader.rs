//! Reads the clips of a playlist as if they were one file.

use std::collections::{HashMap, HashSet, VecDeque};

use bdinfo::disc::DiscStructure;
use bdinfo::error::BdError;
use bdinfo::mpls::ClipRef;
use ffmpeg_next::{Packet, codec, media};

use super::SelectedPlaylist;
use super::plan::{PlaylistPlan, TextStItem, clip_file_name};
use crate::av::demux::{Demuxer, rescale, to_ns};
use crate::av::io::AvInput;
use crate::av::stream_info::AvStreamInfo;
use crate::av::ts_repair::{Layout, RepairedStream};
use crate::av::{self, PacketReader};
use crate::error::Error;
use crate::mux::options::FileOptions;
use crate::packetizer::textst;
use crate::report::Reporter;
use crate::source::{ContainerInfo, probe_options};

const FORMAT: &str = "mpegts";
const NANOSECONDS: (i32, i32) = (1, 1_000_000_000);
const LANGUAGE: &str = "language";

/// The PIDs of the layers of Dolby Vision.
const BASE_LAYER: i32 = 0x1011;
const ENHANCEMENT_LAYER: i32 = 0x1015;

/// How far in front of the wanted time reading starts, in nanoseconds. Seeking goes by the
/// decoding time of the video, and packets of subtitles can come long before they are shown.
const SEEK_MARGIN: i64 = 3_000_000_000;
/// How far reading goes on behind the end of a play item. Video comes earlier than the audio for
/// the same time, because its decoder needs a larger buffer.
const END_MARGIN: i64 = 2_000_000_000;

/// The packets of a playlist on one timeline that starts at 0.
///
/// Only the clip that is being read is kept open. A playlist can have hundreds of clips, and
/// FFmpeg keeps up to 10 MiB of each one it has probed.
pub(super) struct PlaylistReader {
    disc: DiscStructure,
    plan: PlaylistPlan,
    container: ContainerInfo,
    options: Vec<(&'static str, String)>,
    streams: Vec<AvStreamInfo>,
    /// By stream.
    parameters: Vec<codec::Parameters>,
    enhancement_pair: Option<(usize, usize)>,
    /// The bytes of all clips in playing order.
    size: u64,
    /// The clip that is open; also after its play item, because the next one may need it again.
    clip: Option<OpenClip>,
    /// The number of the current play item, or of the next one when `playing` is `None`.
    item: usize,
    playing: Option<Playing>,
    /// Text subtitles in the order of their times; these have clips of their own.
    texts: VecDeque<TextPacket>,
    /// The time in the output that was reached, in nanoseconds.
    time: i64,
    warnings: Vec<String>,
}

/// A stream number, the start in nanoseconds and the packet.
type TextPacket = (usize, i64, Packet);

struct OpenClip {
    clip: ClipRef,
    demuxer: Demuxer,
    /// The first time in the clip, in nanoseconds.
    start: i64,
    /// Nothing was read from it yet.
    is_fresh: bool,
}

/// The state of a play item. All vectors are by stream of the clip.
struct Playing {
    /// The number of the stream in the playlist.
    routes: Vec<Option<usize>>,
    /// Whether the previous packet of the stream was kept. For video, whether there was a
    /// keyframe.
    started: Vec<bool>,
    /// The stream whose decoding time ends the item; `None` for all streams.
    leading: Option<usize>,
}

impl PlaylistReader {
    /// Looks at every clip once to find the streams.
    pub(super) fn open(
        selected: SelectedPlaylist,
        container: ContainerInfo,
        options: &FileOptions,
        reporter: &mut dyn Reporter,
    ) -> Result<Self, Error> {
        av::register();
        let SelectedPlaylist { disc, plan, .. } = selected;
        let mut reader = Self {
            options: probe_options(options),
            streams: Vec::new(),
            parameters: Vec::new(),
            enhancement_pair: None,
            size: 0,
            clip: None,
            item: 0,
            playing: None,
            texts: VecDeque::new(),
            time: 0,
            warnings: Vec::new(),
            disc,
            plan,
            container,
        };
        let mut found = Vec::new();
        let sizes = reader.scan_clips(&mut found, reporter)?;
        let items = reader.plan.items.iter();
        reader.size = items.map(|item| sizes[&clip_file_name(&item.clip)]).sum();

        let mut texts = Vec::new();
        for item in &reader.plan.textst {
            texts.extend(reader.read_text_clip(item, &mut found)?);
        }
        found.sort_by_key(|(info, _)| order(info));
        for (index, (mut info, parameters)) in found.into_iter().enumerate() {
            info.index = index;
            reader.streams.push(info);
            reader.parameters.push(parameters);
        }
        for (id, time, packet) in texts {
            if let Some(stream) = reader.stream_of(id, codec::Id::HDMV_TEXT_SUBTITLE) {
                reader.texts.push_back((stream, time, packet));
            }
        }
        let texts = reader.texts.make_contiguous();
        texts.sort_by_key(|&(_, time, _)| time);

        if !options.keep_dolby_vision_layers_separate {
            let base = reader.stream_of(BASE_LAYER, codec::Id::HEVC);
            let enhancement = reader.stream_of(ENHANCEMENT_LAYER, codec::Id::HEVC);
            reader.enhancement_pair = base.zip(enhancement);
        }
        Ok(reader)
    }

    pub(super) fn disc(&self) -> &DiscStructure {
        &self.disc
    }

    /// Opens every clip of the main path, adds its streams to `found` and returns the sizes of
    /// the files.
    fn scan_clips(
        &mut self,
        found: &mut Vec<(AvStreamInfo, codec::Parameters)>,
        reporter: &mut dyn Reporter,
    ) -> Result<HashMap<String, u64>, Error> {
        let mut seen = HashSet::new();
        let items = self.plan.items.iter();
        let clips: Vec<ClipRef> = items
            .map(|item| &item.clip)
            .filter(|clip| seen.insert(clip_file_name(clip)))
            .cloned()
            .collect();
        if clips.len() > 1 {
            reporter.info(&format!("Scanning {} clips", clips.len()));
        }
        let mut sizes = HashMap::new();
        for clip in clips {
            sizes.insert(clip_file_name(&clip), self.disc.stream_size(&clip)?);
            let opened = self.open_clip(&clip)?;
            self.add_streams(&opened, found);
            // Reading starts with the first one.
            self.clip.get_or_insert(opened);
        }
        Ok(sizes)
    }

    fn open_clip(&self, clip: &ClipRef) -> Result<OpenClip, Error> {
        let name = clip_file_name(clip);
        let mut reader = self.disc.open_stream(clip).map_err(|err| match err {
            BdError::Io(err) if err.kind() == std::io::ErrorKind::NotFound => {
                BdError::MissingClipFile(name.clone())
            }
            err => err,
        })?;
        if let Some(layout) = Layout::of(&mut reader)? {
            reader = Box::new(RepairedStream::new(reader, layout));
        }
        let input = AvInput::Reader {
            reader,
            name: name.clone(),
        };
        let demuxer = Demuxer::open(input, Some(FORMAT), &self.options, false);
        let demuxer = demuxer.map_err(|err| match err {
            Error::Av(message) => Error::Av(format!("{name}: {message}")),
            err => err,
        })?;
        let streams = demuxer.streams().iter();
        let start = streams
            .filter(|info| matches!(info.medium, media::Type::Video | media::Type::Audio))
            .filter_map(|info| Some(to_ns(info.start_time?, info.time_base)))
            .min();
        Ok(OpenClip {
            clip: clip.clone(),
            demuxer,
            start: start.unwrap_or(0),
            is_fresh: true,
        })
    }

    /// Adds the streams that no earlier clip has.
    fn add_streams(&self, clip: &OpenClip, found: &mut Vec<(AvStreamInfo, codec::Parameters)>) {
        for (index, info) in clip.demuxer.streams().iter().enumerate() {
            let is_known = |(other, _): &(AvStreamInfo, _)| is_same(other, info.id, info.codec);
            if kind_order(info.medium).is_none() || found.iter().any(is_known) {
                continue;
            }
            let mut info = info.clone();
            // The time belongs to the clip.
            info.start_time = None;
            if let Some(language) = self.language(&clip.clip, info.id) {
                info.metadata.retain(|(name, _)| name != LANGUAGE);
                info.metadata.push((LANGUAGE.to_owned(), language));
            }
            found.push((info, clip.demuxer.parameters(index)));
        }
    }

    /// The language of a PID, from the playlist or else from the description of the clip.
    fn language(&self, clip: &ClipRef, id: i32) -> Option<String> {
        let pid = u16::try_from(id).ok()?;
        if let Some(language) = self.plan.languages.get(&pid) {
            return Some(language.clone());
        }
        // The description is not necessary for reading.
        let streams = self.disc.clip_info(&clip.stem).ok()?.streams;
        let stream = streams.into_iter().find(|stream| stream.pid == pid)?;
        stream.language
    }

    fn stream_of(&self, id: i32, codec: codec::Id) -> Option<usize> {
        let mut streams = self.streams.iter();
        streams.position(|info| is_same(info, id, codec))
    }

    /// Reads the text subtitles of a clip: the PID, the start in nanoseconds and the packet of
    /// each. These clips are small.
    fn read_text_clip(
        &self,
        item: &TextStItem,
        found: &mut Vec<(AvStreamInfo, codec::Parameters)>,
    ) -> Result<Vec<(i32, i64, Packet)>, Error> {
        let mut clip = self.open_clip(&item.clip)?;
        let mut texts = Vec::new();
        let mut styles = vec![None; clip.demuxer.streams().len()];
        while let Some((stream, packet)) = clip.demuxer.next()? {
            let info = &clip.demuxer.streams()[stream];
            if info.codec != codec::Id::HDMV_TEXT_SUBTITLE {
                continue;
            }
            for (kind, segment) in textst::segments(packet.data().unwrap_or_default()) {
                if kind == textst::DIALOG_STYLE {
                    styles[stream].get_or_insert_with(|| segment.to_vec());
                } else if let Some((time, packet)) =
                    text_packet(kind, segment, item, info.time_base)
                {
                    texts.push((info.id, time, packet));
                }
            }
        }
        let known = found.len();
        self.add_streams(&clip, found);
        for (info, _) in &mut found[known..] {
            let streams = clip.demuxer.streams().iter();
            for (stream, style) in streams.zip(&styles) {
                if let (true, Some(style)) = (is_same(stream, info.id, info.codec), style) {
                    info.extradata.clone_from(style);
                }
            }
        }
        Ok(texts)
    }

    /// Goes to the start of the next play item. Returns `false` when there is none.
    fn start_item(&mut self) -> Result<bool, Error> {
        let Some(item) = self.plan.items.get(self.item) else {
            return Ok(false);
        };
        let wanted = item.in_ns.saturating_sub(SEEK_MARGIN);
        // A clip that was read can only be used again by seeking.
        let mut clip = match self.clip.take() {
            Some(clip) if clip.clip == item.clip && (clip.is_fresh || wanted > clip.start) => clip,
            previous => {
                if let Some(mut previous) = previous {
                    self.warnings.extend(warnings_of(&mut previous));
                }
                self.open_clip(&item.clip)?
            }
        };
        let streams = clip.demuxer.streams();
        let is_video = |info: &AvStreamInfo| info.medium == media::Type::Video;
        // The lowest PID is the main video.
        let videos = streams
            .iter()
            .enumerate()
            .filter(|(_, info)| is_video(info));
        let leading = videos.min_by_key(|(_, info)| info.id).map(|(i, _)| i);
        let routes = streams
            .iter()
            .map(|info| self.stream_of(info.id, info.codec))
            .collect();
        let started = vec![false; streams.len()];
        let stream = leading.unwrap_or(0);
        if let (true, Some(info)) = (wanted > clip.start, streams.get(stream)) {
            let time = from_ns(wanted, info.time_base);
            // Without seeking the clip is read from its start, which only takes longer.
            if clip.demuxer.seek(stream, time, true).is_err() {
                clip = self.open_clip(&item.clip)?;
            }
        }
        self.clip = Some(clip);
        self.playing = Some(Playing {
            routes,
            started,
            leading,
        });
        Ok(true)
    }

    /// The next packet of the main path.
    fn next_of_items(&mut self) -> Result<Option<(usize, Packet)>, Error> {
        loop {
            if self.playing.is_none() && !self.start_item()? {
                return Ok(None);
            }
            let (Some(clip), Some(playing)) = (&mut self.clip, &mut self.playing) else {
                return Ok(None);
            };
            let item = &self.plan.items[self.item];
            clip.is_fresh = false;
            let packet = clip.demuxer.next()?;
            let Some((stream, mut packet)) = packet else {
                self.end_item();
                continue;
            };
            let info = &clip.demuxer.streams()[stream];
            let ticks = |time| from_ns(time, info.time_base);
            let decoding_time = packet.dts().or(packet.pts());
            if playing.leading.is_none_or(|leading| leading == stream)
                && decoding_time.is_some_and(|time| time >= ticks(item.out_ns + END_MARGIN))
            {
                self.end_item();
                continue;
            }
            let Some(route) = playing.routes[stream] else {
                continue;
            };
            let started = &mut playing.started[stream];
            let is_inside = match packet.pts().or(packet.dts()) {
                Some(time) => (ticks(item.in_ns)..ticks(item.out_ns)).contains(&time),
                // A continuation of the packet in front of it.
                None => *started,
            };
            if info.medium == media::Type::Video {
                *started |= is_inside && packet.is_key();
            } else {
                *started = is_inside;
            }
            if !is_inside || !*started {
                continue;
            }
            let shift = ticks(item.offset_ns - item.in_ns);
            packet.set_pts(packet.pts().map(|time| time + shift));
            packet.set_dts(packet.dts().map(|time| time + shift));
            if let Some(time) = packet.dts().or(packet.pts()) {
                self.time = self.time.max(to_ns(time, info.time_base));
            }
            return Ok(Some((route, packet)));
        }
    }

    fn end_item(&mut self) {
        self.playing = None;
        self.item += 1;
    }
}

impl PacketReader for PlaylistReader {
    fn format_name(&self) -> &str {
        FORMAT
    }

    fn streams(&self) -> &[AvStreamInfo] {
        &self.streams
    }

    fn parameters(&self, stream: usize) -> codec::Parameters {
        self.parameters[stream].clone()
    }

    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn enhancement_pair(&self) -> Option<(usize, usize)> {
        self.enhancement_pair
    }

    fn next(&mut self) -> Result<Option<(usize, Packet)>, Error> {
        let is_due = |text: &TextPacket| text.1 <= self.time;
        if !self.texts.front().is_some_and(is_due)
            && let Some(packet) = self.next_of_items()?
        {
            return Ok(Some(packet));
        }
        let text = self.texts.pop_front();
        Ok(text.map(|(stream, _, packet)| (stream, packet)))
    }

    /// The bytes are estimated from the time.
    fn position(&self) -> (u64, u64) {
        let duration = u128::from(self.plan.duration_ns.max(1));
        let time = u128::try_from(self.time).unwrap_or(0).min(duration);
        let done = u128::from(self.size) * time / duration;
        (done as u64, self.size)
    }

    fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = std::mem::take(&mut self.warnings);
        if let Some(clip) = &mut self.clip {
            warnings.extend(warnings_of(clip));
        }
        let errors = self.disc.take_errors();
        warnings.extend(errors.iter().map(ToString::to_string));
        warnings
    }
}

fn warnings_of(clip: &mut OpenClip) -> Vec<String> {
    let name = clip_file_name(&clip.clip);
    let warnings = clip.demuxer.take_warnings().into_iter();
    warnings
        .map(|warning| format!("{name}: {warning}"))
        .collect()
}

fn from_ns(time: i64, time_base: (i32, i32)) -> i64 {
    rescale(time, NANOSECONDS, time_base)
}

fn is_same(info: &AvStreamInfo, id: i32, codec: codec::Id) -> bool {
    info.id == id && info.codec == codec
}

/// The place of a kind of streams among the tracks; `None` for streams that become no track.
fn kind_order(medium: media::Type) -> Option<u8> {
    match medium {
        media::Type::Video => Some(0),
        media::Type::Audio => Some(1),
        media::Type::Subtitle => Some(2),
        _ => None,
    }
}

/// Sorts streams by kind and PID. FFmpeg makes two streams with one PID of TrueHD with an AC-3
/// core.
fn order(info: &AvStreamInfo) -> (Option<u8>, i32, bool) {
    let is_core = info.codec != codec::Id::TRUEHD;
    (kind_order(info.medium), info.id, is_core)
}

/// Makes a packet for a dialog that begins within the item. The times are in the dialog.
fn text_packet(
    kind: u8,
    segment: &[u8],
    item: &TextStItem,
    time_base: (i32, i32),
) -> Option<(i64, Packet)> {
    if kind != textst::DIALOG_PRESENTATION {
        return None;
    }
    let (start, end) = textst::presentation_times(segment)?;
    if !(item.in_ns..item.out_ns).contains(&start) {
        return None;
    }
    let mut packet = Packet::copy(segment);
    let time = start + item.shift_ns;
    packet.set_pts(Some(from_ns(time, time_base)));
    packet.set_duration(from_ns(end - start, time_base));
    packet.set_flags(codec::packet::Flags::KEY);
    Some((time, packet))
}
