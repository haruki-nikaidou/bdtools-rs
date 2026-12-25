//! Matroska files with tracks that only FFmpeg can change.

use std::collections::{BTreeMap, HashMap};

use super::av::{PacketizedSource, track_plan};
use super::file::open_demuxer;
use super::{ContainerInfo, MatroskaSource, Source, SourceFrame, SourceTrack, check_selection};
use crate::av::demux::Demuxer;
use crate::av::matroska::stream_indices;
use crate::av::stream_info::AvStreamInfo;
use crate::av::{PacketReader, ffi};
use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::{self, TrackKind};
use crate::mux::options::{InputSpec, TrackOptions};
use crate::report::Reporter;
use crate::text;

/// A Matroska file that is read twice: by the native reader, and by FFmpeg for the tracks that
/// have to be changed.
///
/// The description of the file and of the tracks is the native one, and so are the frames of all
/// tracks that stay as they are.
struct MatroskaAvSource {
    native: Reader<MatroskaSource>,
    /// `None` when no track needs FFmpeg.
    av: Option<Reader<PacketizedSource<Demuxer>>>,
    /// The tracks of both.
    tracks: Vec<SourceTrack>,
    /// The character sets of text tracks.
    charsets: HashMap<u64, String>,
}

/// One of the two readers and its next frame.
struct Reader<S> {
    source: S,
    pending: Option<SourceFrame>,
    is_read: bool,
}

/// Opens the file of `native` again for the tracks with an option that needs it.
pub(super) fn open(
    native: MatroskaSource,
    input: &InputSpec,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Box<dyn Source>, Error> {
    let mut tracks = native.tracks().to_vec();
    let mut tids = BTreeMap::new();
    let mut charsets = HashMap::new();
    let entries = tracks.iter().map(|track| track.entry.clone()).collect();
    let streams = stream_indices(&Element::master(ids::TRACKS, entries));
    for (track, stream) in tracks.iter_mut().zip(streams) {
        let options = input.track_options(track.tid);
        let is_encoded = input.encode_spec(track.tid, track.kind)?.is_some();
        if track.supported && (is_encoded || needs_ffmpeg(&track.codec_id, &options)) {
            match stream {
                Some(stream) => {
                    tids.insert(stream, track.tid);
                }
                None if is_encoded => {
                    return Err(Error::Unsupported(format!(
                        "track {} ({}) cannot be encoded",
                        track.tid, track.codec_label
                    )));
                }
                None => {}
            }
        }
        if let Some(charset) = options.sub_charset
            && track.codec_id.starts_with("S_TEXT/")
        {
            if let Some(private) = track::codec_private(&track.entry) {
                let private = decode(private, &charset)?;
                track
                    .entry
                    .set(Element::binary(ids::CODEC_PRIVATE, private));
            }
            charsets.insert(track.tid, charset);
        }
    }
    let mut av = None;
    if !tids.is_empty() {
        let reader = open_demuxer(input)?;
        ctx.app.add_libavformat(ffi::libavformat_version());
        let streams = reader.streams().iter().enumerate();
        let shapes: HashMap<u64, f64> = streams
            .filter_map(|(stream, info)| Some((*tids.get(&stream)?, shape(info))))
            .collect();
        let plan = |tid, info: &_| track_plan(input, tid, info);
        let source = PacketizedSource::new(reader, &plan, Some(&tids), ctx.langs, reporter)?;
        for changed in source.tracks() {
            let track = tracks.iter_mut().find(|track| track.tid == changed.tid);
            if let Some(track) = track {
                track.supported = changed.supported;
                track.codec_id.clone_from(&changed.codec_id);
                match input.encode_spec(track.tid, track.kind)? {
                    Some(_) => {
                        let shape = shapes.get(&track.tid).copied();
                        take_encoded(&mut track.entry, &changed.entry, track.kind, shape);
                    }
                    None => take_codec(&mut track.entry, &changed.entry, track.kind),
                }
            }
        }
        av = Some(Reader::new(source));
    }
    Ok(Box::new(MatroskaAvSource {
        native: Reader::new(native),
        av,
        tracks,
        charsets,
    }))
}

/// Whether an option changes the frames or the CodecPrivate of a track with this codec.
fn needs_ffmpeg(codec_id: &str, options: &TrackOptions) -> bool {
    let is_one_of = |codecs: &[&str]| codecs.contains(&codec_id);
    options.reduce_to_core && is_one_of(&["A_DTS", "A_EAC3", "A_TRUEHD"])
        || options.remove_dialog_normalization_gain
            && is_one_of(&["A_AC3", "A_DTS", "A_EAC3", "A_TRUEHD"])
        || options.aac_is_sbr.is_some() && codec_id.starts_with("A_AAC")
        || options.fix_bitstream_timing_information == Some(true)
            && is_one_of(&["V_MPEG4/ISO/AVC", "V_MPEGH/ISO/HEVC"])
        || options.fourcc.is_some() && codec_id == "V_MS/VFW/FOURCC"
}

/// Replaces what depends on the frames that FFmpeg delivers. The rest of the native entry has more
/// than libavformat keeps.
fn take_codec(entry: &mut Element, changed: &Element, kind: TrackKind) {
    let codec = [ids::CODEC_ID, ids::CODEC_PRIVATE, ids::CODEC_DELAY];
    replace(entry, changed, &codec);
    if kind == TrackKind::Audio {
        replace_in(
            entry,
            changed,
            ids::AUDIO,
            &[
                ids::SAMPLING_FREQUENCY,
                ids::OUTPUT_SAMPLING_FREQUENCY,
                ids::CHANNELS,
            ],
        );
    }
}

/// Replaces everything that describes the coded frames. What is known about the content stays, such
/// as the stereo mode or the projection.
///
/// `shape` is the aspect ratio that libavformat found for the native track.
fn take_encoded(entry: &mut Element, changed: &Element, kind: TrackKind, shape: Option<f64>) {
    replace(
        entry,
        changed,
        &[
            ids::CODEC_ID,
            ids::CODEC_PRIVATE,
            ids::CODEC_NAME,
            ids::CODEC_DELAY,
            ids::SEEK_PRE_ROLL,
            ids::DEFAULT_DURATION,
            ids::DEFAULT_DECODED_FIELD_DURATION,
            ids::MAX_BLOCK_ADDITION_ID,
            ids::BLOCK_ADDITION_MAPPING,
        ],
    );
    match kind {
        TrackKind::Video => {
            let old_size = track::pixel_dimensions(entry);
            let old_display = track::display_dimensions(entry);
            let display = [ids::DISPLAY_WIDTH, ids::DISPLAY_HEIGHT, ids::DISPLAY_UNIT];
            // A display size that says nothing new must not stay when the pixels change.
            let mut plain = entry.clone();
            let video = plain.master_mut(&[ids::VIDEO]);
            display.iter().for_each(|&id| video.remove_all(id));
            if track::display_dimensions(&plain) == old_display {
                *entry = plain;
            }
            let coded = [
                ids::PIXEL_WIDTH,
                ids::PIXEL_HEIGHT,
                ids::FLAG_INTERLACED,
                ids::FIELD_ORDER,
                ids::COLOUR,
                ids::ALPHA_MODE,
            ];
            replace_in(entry, changed, ids::VIDEO, &coded);
            if old_size != track::pixel_dimensions(entry) {
                // The numbers of pixels to hide are those of the old size.
                let cropping = [
                    ids::PIXEL_CROP_LEFT,
                    ids::PIXEL_CROP_TOP,
                    ids::PIXEL_CROP_RIGHT,
                    ids::PIXEL_CROP_BOTTOM,
                ];
                replace_in(entry, changed, ids::VIDEO, &cropping);
            }
            // Libavformat has another opinion about the shape of cropped and of stereoscopic
            // video, so its result counts only when a filter has changed the shape.
            let new_shape = track::display_dimensions(changed).map(ratio);
            if !shape.zip(new_shape).is_some_and(is_same_shape) {
                replace_in(entry, changed, ids::VIDEO, &display);
            } else if let Some(old) = old_display
                && let Some(new) = track::display_dimensions(entry)
                && !is_same_shape((ratio(old), ratio(new)))
            {
                // The shape was that of the pixels, whose numbers have changed.
                let video = entry.master_mut(&[ids::VIDEO]);
                video.set(Element::uint(ids::DISPLAY_WIDTH, old.0));
                video.set(Element::uint(ids::DISPLAY_HEIGHT, old.1));
            }
        }
        TrackKind::Audio => replace_in(
            entry,
            changed,
            ids::AUDIO,
            &[
                ids::SAMPLING_FREQUENCY,
                ids::OUTPUT_SAMPLING_FREQUENCY,
                ids::CHANNELS,
                ids::BIT_DEPTH,
            ],
        ),
        TrackKind::Subtitle | TrackKind::Button => {}
    }
}

/// The aspect ratio of the displayed pictures.
fn shape(info: &AvStreamInfo) -> f64 {
    let (num, den) = match info.sar {
        (num @ 1.., den @ 1..) => (num, den),
        _ => (1, 1),
    };
    f64::from(info.width) * f64::from(num) / (f64::from(info.height) * f64::from(den))
}

fn ratio((width, height): (u64, u64)) -> f64 {
    width as f64 / height as f64
}

/// Whether two aspect ratios are the same apart from rounding.
fn is_same_shape((one, other): (f64, f64)) -> bool {
    (one / other - 1.0).abs() < 0.01
}

/// Takes these children from `changed`, or removes them when it does not have them.
fn replace(element: &mut Element, changed: &Element, children: &[ElementId]) {
    for &id in children {
        element.remove_all(id);
        for child in changed.find_all(id) {
            element.children_mut().push(child.clone());
        }
    }
}

/// Like [`replace`], but inside of the child `master`.
fn replace_in(entry: &mut Element, changed: &Element, master: ElementId, children: &[ElementId]) {
    let mut own = entry.children_mut().iter_mut();
    let own = own.find(|element| element.id == master);
    if let (Some(own), Some(changed)) = (own, changed.find(master)) {
        replace(own, changed, children);
    }
}

/// Text in UTF-8, whatever it was before.
fn decode(data: &[u8], charset: &str) -> Result<Vec<u8>, Error> {
    Ok(text::decode(data, Some(charset))?.into_owned().into_bytes())
}

impl<S: Source> Reader<S> {
    fn new(source: S) -> Self {
        Self {
            source,
            pending: None,
            is_read: true,
        }
    }

    /// Selects the tracks that belong to this reader.
    fn select(&mut self, tids: &[u64]) -> Result<(), Error> {
        self.is_read = !tids.is_empty();
        self.source.select(tids)
    }

    /// The time of the next frame; `None` at the end.
    fn time(&mut self) -> Result<Option<i64>, Error> {
        if self.pending.is_none() && self.is_read {
            self.pending = self.source.read()?;
            self.is_read = self.pending.is_some();
        }
        Ok(self.pending.as_ref().map(|frame| frame.sort_ts))
    }
}

impl Source for MatroskaAvSource {
    fn container(&self) -> &ContainerInfo {
        self.native.source.container()
    }

    fn tracks(&self) -> &[SourceTrack] {
        &self.tracks
    }

    fn select(&mut self, tids: &[u64]) -> Result<(), Error> {
        check_selection(&self.tracks, tids)?;
        let Some(av) = &mut self.av else {
            return self.native.select(tids);
        };
        let is_changed = |tid: &u64| av.source.tracks().iter().any(|track| track.tid == *tid);
        let (changed, native): (Vec<_>, Vec<_>) = tids.iter().copied().partition(is_changed);
        av.select(&changed)?;
        self.native.select(&native)
    }

    fn read(&mut self) -> Result<Option<SourceFrame>, Error> {
        let native = self.native.time()?;
        let changed = match &mut self.av {
            Some(av) => av.time()?,
            None => None,
        };
        let is_native = match (native, changed) {
            (Some(native), Some(changed)) => native <= changed,
            (native, _) => native.is_some(),
        };
        let next = match &mut self.av {
            Some(av) if !is_native => av.pending.take(),
            _ => self.native.pending.take(),
        };
        let Some(mut next) = next else {
            return Ok(None);
        };
        if let Some(charset) = self.charsets.get(&next.tid) {
            next.frame.data = decode(&next.frame.data, charset)?;
        }
        Ok(Some(next))
    }

    fn position(&self) -> (u64, u64) {
        // Both read the same file; the one that is behind tells how far it is.
        let native = self.native.source.position();
        match &self.av {
            Some(av) if !self.native.is_read => av.source.position(),
            Some(av) if av.is_read => native.min(av.source.position()),
            _ => native,
        }
    }

    fn encoded_frames(&self) -> Option<u64> {
        self.av.as_ref()?.source.encoded_frames()
    }

    fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = self.native.source.take_warnings();
        if let Some(av) = &mut self.av {
            warnings.extend(av.source.take_warnings());
        }
        warnings
    }
}
