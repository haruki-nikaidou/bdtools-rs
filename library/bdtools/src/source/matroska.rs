//! Matroska and WebM files as inputs, read without FFmpeg.

use std::collections::{HashMap, VecDeque};

use bdinfo::vfs::ReadSeek;
use serde_json::Value as Json;

use super::codec;
use super::{Attachment, ContainerInfo, OpenPurpose, Source, SourceFrame, SourceTrack};
use crate::context::Context;
use crate::ebml::{Element, Value};
use crate::error::Error;
use crate::lang::{self, Language, Normalize, Tables};
use crate::matroska::cluster::{BlockRecord, ClusterReader, frame_times};
use crate::matroska::compression::{
    ContentEncoding, content_encodings, decode_codec_private, decode_frame,
};
use crate::matroska::index::{ParseMode, SegmentIndex, index_segment};
use crate::matroska::load::load_merged;
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::{self, TrackKind};
use crate::matroska::writer::Frame;
use crate::matroska::{attachments, info, tags};
use crate::report::Reporter;

type Reader = Box<dyn ReadSeek + Send>;

/// How far into the file `minimum_timestamp` is looked for, in nanoseconds.
const PROBE_DURATION: i64 = 10_000_000_000;

/// The flags of a TrackEntry that a user can set.
const FLAGS: [ElementId; 8] = [
    ids::FLAG_DEFAULT,
    ids::FLAG_ENABLED,
    ids::FLAG_FORCED,
    ids::FLAG_HEARING_IMPAIRED,
    ids::FLAG_VISUAL_IMPAIRED,
    ids::FLAG_TEXT_DESCRIPTIONS,
    ids::FLAG_ORIGINAL,
    ids::FLAG_COMMENTARY,
];

/// The flags that `identify` shows only when the file has them.
const OPTIONAL_FLAG_PROPERTIES: [(&str, ElementId); 5] = [
    ("flag_commentary", ids::FLAG_COMMENTARY),
    ("flag_hearing_impaired", ids::FLAG_HEARING_IMPAIRED),
    ("flag_original", ids::FLAG_ORIGINAL),
    ("flag_text_descriptions", ids::FLAG_TEXT_DESCRIPTIONS),
    ("flag_visual_impaired", ids::FLAG_VISUAL_IMPAIRED),
];

/// The elements of a TrackEntry that the muxer writes itself.
const MUXER_ELEMENTS: [ElementId; 8] = [
    ids::TRACK_NUMBER,
    ids::TRACK_UID,
    ids::NAME,
    ids::LANGUAGE,
    ids::LANGUAGE_BCP47,
    ids::CONTENT_ENCODINGS,
    ids::FLAG_LACING,
    ids::VOID,
];

/// A Matroska or WebM file.
///
/// The ID of a track is its place among the TrackEntry elements. Tags for tracks that do not exist
/// are left out.
pub struct MatroskaSource {
    container: ContainerInfo,
    tracks: Vec<SourceTrack>,
    /// What reading needs to know, by track ID.
    decoding: Vec<TrackDecoding>,
    /// Track IDs by TrackNumber.
    tids: HashMap<u64, usize>,
    reader: ClusterReader<Reader>,
    finished: bool,
    file_len: u64,
    /// Frames of the last block that were not delivered yet.
    pending: VecDeque<SourceFrame>,
}

struct TrackDecoding {
    selected: bool,
    encodings: Vec<ContentEncoding>,
    default_duration: Option<u64>,
}

impl MatroskaSource {
    /// Reads everything but the frames. All supported tracks are selected at first.
    ///
    /// With [`OpenPurpose::Identify`] the first 10 s are searched for the smallest timestamp of
    /// each track.
    pub fn open(
        mut r: Reader,
        purpose: OpenPurpose,
        ctx: &Context,
        reporter: &mut dyn Reporter,
    ) -> Result<Self, Error> {
        let index = index_segment(&mut r, ParseMode::Fast)?;
        let mut load = |id| load_merged(&mut r, &index, id);
        let segment_info = load(ids::INFO)?.unwrap_or_else(|| Element::master(ids::INFO, vec![]));
        let entries = load(ids::TRACKS)?
            .map_or_else(Vec::new, |tracks| take_children(tracks, ids::TRACK_ENTRY));
        let chapters = load(ids::CHAPTERS)?;
        let tags = load(ids::TAGS)?;
        let attached = load(ids::ATTACHMENTS)?;
        let timestamp_scale = info::timestamp_scale(&segment_info);

        let mut tids = HashMap::new();
        let mut tracks = Vec::with_capacity(entries.len());
        let mut decoding = Vec::with_capacity(entries.len());
        for (tid, entry) in entries.into_iter().enumerate() {
            if let Some(number) = track::number(&entry) {
                tids.entry(number).or_insert(tid);
            }
            let (track, state) = source_track(tid as u64, entry, ctx.langs, reporter);
            tracks.push(track);
            decoding.push(state);
        }
        if purpose == OpenPurpose::Identify {
            let minimums = minimum_timestamps(&mut r, &index, timestamp_scale, &tids, reporter)?;
            for (tid, timestamp) in minimums {
                push(
                    &mut tracks[tid].properties,
                    "minimum_timestamp",
                    Some(timestamp),
                );
            }
        }
        let container = container_info(&segment_info, chapters, tags, attached, &tracks);
        Ok(Self {
            container,
            tracks,
            decoding,
            tids,
            finished: false,
            file_len: index.file_len,
            reader: ClusterReader::new(r, &index, timestamp_scale)?,
            pending: VecDeque::new(),
        })
    }

    /// Queues the frames of a block.
    fn queue(&mut self, tid: usize, mut record: BlockRecord) -> Result<(), Error> {
        let track = &self.decoding[tid];
        let times = frame_times(&record, track.default_duration);
        let last = record.frames.len().saturating_sub(1);
        let frames = std::mem::take(&mut record.frames);
        for (index, (data, (timestamp, duration))) in frames.into_iter().zip(times).enumerate() {
            let frame = Frame {
                track: 0,
                timestamp,
                duration,
                keyframe: record.keyframe,
                discardable: record.discardable,
                data: decode_frame(&track.encodings, data)?,
                // What belongs to a whole laced block goes to the frame where it takes effect.
                additions: std::mem::take(&mut record.additions),
                codec_state: record.codec_state.take(),
                discard_padding: record.discard_padding.filter(|_| index == last),
            };
            self.pending.push_back(SourceFrame {
                tid: tid as u64,
                sort_ts: timestamp,
                frame,
            });
        }
        Ok(())
    }
}

impl Source for MatroskaSource {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn tracks(&self) -> &[SourceTrack] {
        &self.tracks
    }

    fn select(&mut self, tids: &[u64]) -> Result<(), Error> {
        for &tid in tids {
            let track = self.tracks.iter().find(|track| track.tid == tid);
            let track = track
                .ok_or_else(|| Error::Invalid(format!("there is no track with the ID {tid}")))?;
            if !track.supported {
                return Err(Error::Unsupported(format!(
                    "track {tid} ({}) cannot be read",
                    track.codec_label
                )));
            }
        }
        for (tid, track) in self.decoding.iter_mut().enumerate() {
            track.selected = tids.contains(&(tid as u64));
        }
        Ok(())
    }

    fn read(&mut self) -> Result<Option<SourceFrame>, Error> {
        loop {
            if let Some(frame) = self.pending.pop_front() {
                return Ok(Some(frame));
            }
            let Some(record) = self.reader.next()? else {
                self.finished = true;
                return Ok(None);
            };
            if let Some(&tid) = self.tids.get(&record.track)
                && self.decoding[tid].selected
            {
                self.queue(tid, record)?;
            }
        }
    }

    fn position(&self) -> (u64, u64) {
        let done = if self.finished {
            self.file_len
        } else {
            self.reader.position()
        };
        (done, self.file_len)
    }
}

/// The children of a master with the given ID.
fn take_children(element: Element, id: ElementId) -> Vec<Element> {
    let Value::Master(mut children) = element.value else {
        return Vec::new();
    };
    children.retain(|child| child.id == id);
    children
}

fn source_track(
    tid: u64,
    mut entry: Element,
    langs: &Tables,
    reporter: &mut dyn Reporter,
) -> (SourceTrack, TrackDecoding) {
    let kind = track::kind(&entry);
    let mut supported = kind.is_some();
    // An unusable CodecPrivate is left out of an unsupported track, too.
    let decoded = content_encodings(&entry).and_then(|encodings| {
        let private = track::codec_private(&entry)
            .map(|private| decode_codec_private(&encodings, private.to_vec()))
            .transpose()?;
        Ok((encodings, private))
    });
    let (encodings, private) = decoded.unwrap_or_else(|_| {
        supported = false;
        (Vec::new(), None)
    });

    let codec_id = track::codec_id(&entry).to_owned();
    let mut codec_label = codec::label(&codec_id, private.as_deref());
    if kind.is_none() {
        let number = entry.uint_of(ids::TRACK_TYPE).unwrap_or(0);
        codec_label.push_str(&format!(", track type {number}"));
    }
    let language = track_language(tid, &entry, langs, reporter);
    let name = track::name(&entry).map(str::to_owned);
    let uid = track::uid(&entry);
    let default_duration = track::default_duration(&entry);
    let properties = track_properties(&entry, private.as_deref());
    let mut flags = Vec::new();
    for id in FLAGS {
        flags.extend(entry.uint_of(id).map(|value| (id, value)));
    }

    entry
        .children_mut()
        .retain(|child| !MUXER_ELEMENTS.contains(&child.id) && !FLAGS.contains(&child.id));
    match private {
        Some(private) => entry.set(Element::binary(ids::CODEC_PRIVATE, private)),
        None => entry.remove_all(ids::CODEC_PRIVATE),
    }
    let track = SourceTrack {
        tid,
        kind: kind.unwrap_or(TrackKind::Button),
        supported,
        codec_id,
        codec_label,
        entry,
        uid,
        language,
        name,
        flags,
        properties,
    };
    let decoding = TrackDecoding {
        selected: supported,
        encodings,
        default_duration,
    };
    (track, decoding)
}

/// The language of a track, which is English when the file says nothing. The tag is kept as it is;
/// the muxer normalizes it.
fn track_language(
    tid: u64,
    entry: &Element,
    langs: &Tables,
    reporter: &mut dyn Reporter,
) -> Option<Language> {
    let tags = track::language_ietf(entry).into_iter();
    for tag in tags.chain([track::language(entry)]) {
        match lang::parse(tag, langs, Normalize::Off) {
            Ok(language) => return Some(language),
            Err(err) => reporter.warn(&format!("track {tid}: {err}")),
        }
    }
    None
}

/// Adds a property when there is a value.
fn push(properties: &mut Vec<(String, Json)>, name: &str, value: Option<impl Into<Json>>) {
    properties.extend(value.map(|value| (name.to_owned(), value.into())));
}

fn dimensions((width, height): (u64, u64)) -> String {
    format!("{width}x{height}")
}

fn track_properties(entry: &Element, codec_private: Option<&[u8]>) -> Vec<(String, Json)> {
    let mut out = Vec::new();
    let private_len = codec_private.map_or(0, <[u8]>::len) as u64;
    push(&mut out, "codec_id", Some(track::codec_id(entry)));
    push(&mut out, "codec_private_length", Some(private_len));
    push(&mut out, "default_duration", track::default_duration(entry));
    let flag = |id| Some(track::flag(entry, id));
    push(&mut out, "default_track", flag(ids::FLAG_DEFAULT));
    push(&mut out, "enabled_track", flag(ids::FLAG_ENABLED));
    push(&mut out, "forced_track", flag(ids::FLAG_FORCED));
    for (name, id) in OPTIONAL_FLAG_PROPERTIES {
        push(&mut out, name, entry.uint_of(id).map(|value| value != 0));
    }
    push(&mut out, "language", Some(track::language(entry)));
    push(&mut out, "language_ietf", track::language_ietf(entry));
    push(&mut out, "number", track::number(entry));
    push(&mut out, "uid", track::uid(entry));
    push(&mut out, "track_name", track::name(entry));
    let pixels = track::pixel_dimensions(entry).map(dimensions);
    push(&mut out, "pixel_dimensions", pixels);
    let display = track::display_dimensions(entry).map(dimensions);
    push(&mut out, "display_dimensions", display);
    push(&mut out, "audio_channels", track::channels(entry));
    let frequency = track::sampling_frequency(entry).map(|hz| hz.round() as u64);
    push(&mut out, "audio_sampling_frequency", frequency);
    push(&mut out, "audio_bits_per_sample", track::bit_depth(entry));
    out
}

/// The smallest timestamp of each track at the start of the file, by track ID. Damaged data ends
/// the search with a warning.
fn minimum_timestamps(
    r: &mut Reader,
    index: &SegmentIndex,
    timestamp_scale: u64,
    tids: &HashMap<u64, usize>,
    reporter: &mut dyn Reporter,
) -> Result<HashMap<usize, i64>, Error> {
    let mut reader = ClusterReader::new(r, index, timestamp_scale)?;
    let mut minimums: HashMap<usize, i64> = HashMap::new();
    let mut end = None;
    loop {
        let record = match reader.next() {
            Ok(Some(record)) => record,
            Ok(None) => break,
            Err(err @ Error::Ebml { .. }) => {
                reporter.warn(&err.to_string());
                break;
            }
            Err(err) => return Err(err),
        };
        let timestamp = record.timestamp;
        if timestamp > *end.get_or_insert(timestamp.saturating_add(PROBE_DURATION)) {
            break;
        }
        if let Some(&tid) = tids.get(&record.track) {
            let minimum = minimums.entry(tid).or_insert(timestamp);
            *minimum = timestamp.min(*minimum);
        }
    }
    Ok(minimums)
}

fn container_info(
    segment_info: &Element,
    chapters: Option<Element>,
    tags: Option<Element>,
    attached: Option<Element>,
    tracks: &[SourceTrack],
) -> ContainerInfo {
    let mut container = ContainerInfo {
        format: "Matroska".to_owned(),
        title: info::title(segment_info).map(str::to_owned),
        duration: info::duration(segment_info),
        chapters,
        segment_uid: info::segment_uuid(segment_info),
        properties: container_properties(segment_info),
        ..ContainerInfo::default()
    };
    if let Some(tags) = tags {
        for tag in take_children(tags, ids::TAG) {
            sort_tag(tag, tracks, &mut container);
        }
    }
    if let Some(attached) = attached {
        let files = take_children(attached, ids::ATTACHED_FILE);
        container.attachments = files.into_iter().map(attachment).collect();
    }
    container
}

/// Adds a Tag to the global ones or to those of its tracks. One for several tracks is repeated,
/// and each copy names only its own track.
fn sort_tag(tag: Element, tracks: &[SourceTrack], container: &mut ContainerInfo) {
    let uids: Vec<u64> = tags::track_uids(&tag).collect();
    if uids.is_empty() {
        container.global_tags.push(tag);
        return;
    }
    for uid in uids {
        let Some(track) = tracks.iter().find(|track| track.uid == Some(uid)) else {
            continue;
        };
        let mut copy = tag.clone();
        for targets in copy.children_mut() {
            if targets.id == ids::TARGETS {
                targets
                    .children_mut()
                    .retain(|child| child.id != ids::TAG_TRACK_UID || child.as_uint() == Some(uid));
            }
        }
        container.track_tags.push((track.tid, copy));
    }
}

fn attachment(mut file: Element) -> Attachment {
    let data = file.children_mut().iter_mut().find_map(|child| {
        let value = &mut child.value;
        match value {
            Value::Binary(data) if child.id == ids::FILE_DATA => Some(std::mem::take(data)),
            _ => None,
        }
    });
    Attachment {
        name: attachments::name(&file).to_owned(),
        mime: attachments::media_type(&file).to_owned(),
        description: attachments::description(&file).map(str::to_owned),
        uid: attachments::uid(&file),
        data: data.unwrap_or_default(),
    }
}

fn container_properties(segment_info: &Element) -> Vec<(String, Json)> {
    let mut out = Vec::new();
    let date = info::date_utc(segment_info).and_then(info::timestamp_from_date);
    push(
        &mut out,
        "date_utc",
        date.map(|date| date.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()),
    );
    push(&mut out, "duration", info::duration(segment_info));
    push(
        &mut out,
        "muxing_application",
        info::muxing_app(segment_info),
    );
    let uid = info::segment_uuid(segment_info);
    push(
        &mut out,
        "segment_uid",
        uid.map(|uid| format!("{:032x}", u128::from_be_bytes(uid))),
    );
    push(
        &mut out,
        "timestamp_scale",
        Some(info::timestamp_scale(segment_info)),
    );
    push(&mut out, "title", info::title(segment_info));
    push(
        &mut out,
        "writing_application",
        info::writing_app(segment_info),
    );
    out
}
