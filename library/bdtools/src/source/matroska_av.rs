//! Matroska files with tracks that only FFmpeg can change.

use std::collections::{BTreeMap, HashMap};

use super::av::{PacketizedSource, TrackPlan};
use super::file::{open_demuxer, packetizer_options};
use super::{ContainerInfo, MatroskaSource, Source, SourceFrame, SourceTrack, check_selection};
use crate::av::demux::Demuxer;
use crate::av::ffi;
use crate::av::matroska::stream_indices;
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
        if track.supported
            && (needs_ffmpeg(&track.codec_id, &options)
                || input.encode_spec(track.tid, track.kind)?.is_some())
            && let Some(stream) = stream
        {
            tids.insert(stream, track.tid);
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
        let plan = |tid, _: &_| TrackPlan::Copy(packetizer_options(&input.track_options(tid)));
        let source = PacketizedSource::new(reader, &plan, Some(&tids), ctx.langs, reporter)?;
        for changed in source.tracks() {
            let track = tracks.iter_mut().find(|track| track.tid == changed.tid);
            if let Some(track) = track {
                track.supported = changed.supported;
                track.codec_id.clone_from(&changed.codec_id);
                take_codec(&mut track.entry, &changed.entry, track.kind);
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
    let replace = |entry: &mut Element, changed: &Element, id: ElementId| match changed.find(id) {
        Some(element) => entry.set(element.clone()),
        None => entry.remove_all(id),
    };
    for id in [ids::CODEC_ID, ids::CODEC_PRIVATE, ids::CODEC_DELAY] {
        replace(entry, changed, id);
    }
    if kind != TrackKind::Audio {
        return;
    }
    let mut audio = entry.find(ids::AUDIO).cloned();
    if let (Some(audio), Some(changed)) = (&mut audio, changed.find(ids::AUDIO)) {
        for id in [
            ids::SAMPLING_FREQUENCY,
            ids::OUTPUT_SAMPLING_FREQUENCY,
            ids::CHANNELS,
        ] {
            replace(audio, changed, id);
        }
    }
    if let Some(audio) = audio {
        entry.set(audio);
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

    fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = self.native.source.take_warnings();
        if let Some(av) = &mut self.av {
            warnings.extend(av.source.take_warnings());
        }
        warnings
    }
}
