//! Turns the packets of libavformat into Matroska frames and TrackEntries, one packetizer per
//! track.
//!
//! The caller first runs the packets through the bitstream filters of [`bsf_chain`]. When a
//! filter changes the extradata, the [`AvStreamInfo`] given to [`create`] must have the new one;
//! new extradata in the side data of a packet is picked up by the packetizers that need it.
//!
//! The mapping of the codecs follows `libavformat/matroskaenc.c` of FFmpeg (LGPL-2.1-or-later).

mod aac;
mod acm;
mod av1;
mod core_audio;
mod dialnorm;
pub(crate) mod dovi;
mod dvbsub;
mod entry;
mod flac;
mod h264;
pub(crate) mod hevc;
mod mpegvideo;
pub(crate) mod nal;
mod opus;
mod order;
mod passthrough;
mod pgs;
#[cfg(test)]
pub(crate) mod testing;
mod text;
pub(crate) mod textst;
mod vfw;
mod vobsub;
mod vvc;
mod wavpack;
mod xiph;

use std::collections::VecDeque;

use ffmpeg_next::codec::packet::side_data::Type as SideData;
use ffmpeg_next::codec::{Id, packet};
use ffmpeg_next::media;

use self::order::{Picture, Reorder};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::track::{self, TrackKind};
use crate::matroska::writer::Frame;

/// A packet of libavformat with its times in nanoseconds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AvPacket {
    pub data: Vec<u8>,
    pub pts: Option<i64>,
    pub dts: Option<i64>,
    pub duration: Option<u64>,
    pub key: bool,
    pub disposable: bool,
    pub side_data: Vec<(packet::side_data::Type, Vec<u8>)>,
}

impl AvPacket {
    fn side_data(&self, wanted: SideData) -> Option<&[u8]> {
        self.side_data
            .iter()
            .find(|(kind, _)| *kind == wanted)
            .map(|(_, data)| data.as_slice())
    }
}

/// What the user wants to be changed in a track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PacketizerOptions {
    /// Keep only the core of DTS, TrueHD and E-AC-3; done by [`bsf_chain`].
    pub reduce_to_core: bool,
    pub remove_dialnorm: bool,
    /// Whether AAC has spectral band replication; `None` to look at the stream.
    pub aac_is_sbr: Option<bool>,
    /// Write the frame rate into H.264 and HEVC streams; done by [`bsf_chain`].
    pub fix_timing: bool,
    /// Nanoseconds per frame.
    pub default_duration: Option<u64>,
    /// For video that is stored as in AVI files.
    pub fourcc: Option<[u8; 4]>,
}

/// Turns the packets of one track into frames.
pub trait Packetizer {
    fn kind(&self) -> TrackKind;

    fn codec_id(&self) -> &str;

    /// A TrackEntry with the codec and media elements: TrackType, CodecID, CodecPrivate,
    /// DefaultDuration, Video or Audio and so on, but no TrackNumber and TrackUID. `None` until
    /// the headers of the codec are known, which can take some packets.
    fn entry(&self) -> Option<Element>;

    /// Adds the next packet in decoding order.
    fn push(&mut self, packet: AvPacket) -> Result<(), Error>;

    /// Announces that the stream `info` is the Dolby Vision enhancement layer of this track. This
    /// comes before the first packet. The entry is then complete when the parameter sets of both
    /// layers are known, and a frame waits for the enhancement packet with the same presentation
    /// time.
    fn add_enhancement(&mut self, info: &AvStreamInfo) -> Result<(), Error>;

    /// Adds the next packet of the enhancement layer in decoding order. It may come before or
    /// after the packet of the base layer with the same presentation time.
    fn push_enhancement(&mut self, packet: AvPacket) -> Result<(), Error>;

    /// How many packets of the enhancement layer belonged to no frame. The number is final after
    /// [`Packetizer::flush`] when no frame is left.
    fn unmatched_enhancements(&self) -> u64;

    /// Finishes the frames that wait for another packet, of this or the enhancement layer.
    fn flush(&mut self) -> Result<(), Error>;

    /// The next frame in decoding order and the time by which it is interleaved with other
    /// tracks. The packetizer does not know its track: the caller sets [`Frame::track`], which is
    /// 0 here.
    fn pop(&mut self) -> Option<(i64, Frame)>;
}

/// The part of a packetizer that depends on the codec.
trait Codec {
    /// Turns a packet into frames of `out`.
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        out.push(packet);
        Ok(())
    }

    fn flush(&mut self, _out: &mut Output) -> Result<(), Error> {
        Ok(())
    }

    fn add_enhancement(&mut self, _info: &AvStreamInfo, _out: &mut Output) -> Result<(), Error> {
        Err(no_enhancement())
    }

    fn push_enhancement(&mut self, _packet: AvPacket, _out: &mut Output) -> Result<(), Error> {
        Err(no_enhancement())
    }

    fn unmatched_enhancements(&self) -> u64 {
        0
    }

    fn pop(&mut self, out: &mut Output) -> Option<(i64, Frame)> {
        out.queue.pop_front()
    }
}

/// For codecs whose packets are frames.
struct AsIs;

impl Codec for AsIs {}

/// The packetizer for a codec.
struct Track<C> {
    out: Output,
    codec: C,
}

impl<C: Codec> Packetizer for Track<C> {
    fn kind(&self) -> TrackKind {
        self.out.kind
    }

    fn codec_id(&self) -> &str {
        track::codec_id(&self.out.entry)
    }

    fn entry(&self) -> Option<Element> {
        let is_complete = self.out.ready && !self.out.lacks_duration;
        is_complete.then(|| self.out.entry.clone())
    }

    fn push(&mut self, packet: AvPacket) -> Result<(), Error> {
        self.codec.push(packet, &mut self.out)
    }

    fn add_enhancement(&mut self, info: &AvStreamInfo) -> Result<(), Error> {
        self.codec.add_enhancement(info, &mut self.out)
    }

    fn push_enhancement(&mut self, packet: AvPacket) -> Result<(), Error> {
        self.codec.push_enhancement(packet, &mut self.out)
    }

    fn unmatched_enhancements(&self) -> u64 {
        self.codec.unmatched_enhancements()
    }

    fn flush(&mut self) -> Result<(), Error> {
        self.out.lacks_duration = false;
        self.codec.flush(&mut self.out)?;
        if let Some(reorder) = &mut self.out.reorder {
            reorder.flush();
        }
        self.out.queue_shown();
        Ok(())
    }

    fn pop(&mut self) -> Option<(i64, Frame)> {
        self.codec.pop(&mut self.out)
    }
}

/// The entry and the finished frames of a track.
struct Output {
    kind: TrackKind,
    entry: Element,
    /// Whether the entry has everything.
    ready: bool,
    /// Whether the DefaultDuration comes from the first packet.
    lacks_duration: bool,
    sample_rate: u32,
    /// The time between the timestamps of libavformat and those of Matroska.
    offset: i64,
    /// The end of the previous frame without `offset`.
    next: Option<i64>,
    /// Finds the presentation times when the packets have none.
    reorder: Option<Reorder>,
    queue: VecDeque<(i64, Frame)>,
}

impl Output {
    /// The output for a complete entry.
    fn new(info: &AvStreamInfo, entry: Element) -> Self {
        let kind = track::kind(&entry).expect("entries are made with a kind");
        let offset = match kind {
            TrackKind::Audio => i64::try_from(track::codec_delay(&entry)).unwrap_or(0),
            _ => 0,
        };
        let lacks_duration =
            has_equal_frames(info.codec) && track::default_duration(&entry).is_none();
        Self {
            kind,
            entry,
            ready: true,
            lacks_duration,
            sample_rate: info.sample_rate,
            offset,
            next: None,
            reorder: None,
            queue: VecDeque::new(),
        }
    }

    /// The output for an entry that gets its CodecPrivate later.
    fn incomplete(info: &AvStreamInfo, entry: Element) -> Self {
        Self {
            ready: false,
            ..Self::new(info, entry)
        }
    }

    fn set_private(&mut self, private: Vec<u8>) {
        self.entry.set(Element::binary(ids::CODEC_PRIVATE, private));
    }

    /// Whether the packetizer must tell the order of the pictures. This depends on the first
    /// packet.
    fn is_reordering(&mut self, packet: &AvPacket) -> bool {
        if self.next.is_none() && self.reorder.is_none() && packet.pts.is_none() {
            let default_duration = track::default_duration(&self.entry).unwrap_or(0);
            self.reorder = Some(Reorder::new(default_duration));
        }
        self.reorder.is_some()
    }

    /// Queues a frame like [`Output::push`], but later when the pictures are reordered.
    fn push_picture(&mut self, packet: AvPacket, picture: Option<Picture>) {
        match &mut self.reorder {
            Some(reorder) => {
                reorder.push(packet, picture);
                self.queue_shown();
            }
            None => {
                self.push(packet);
            }
        }
    }

    fn queue_shown(&mut self) {
        while let Some(packet) = self.reorder.as_mut().and_then(Reorder::pop) {
            self.push(packet);
        }
    }

    /// Queues a frame with the times, flags and data of the packet and returns it for changes.
    fn push(&mut self, packet: AvPacket) -> &mut Frame {
        let discard_padding = match self.kind {
            TrackKind::Audio => discard_padding(&packet, self.sample_rate),
            _ => None,
        };
        let timestamp = match self.kind {
            TrackKind::Video => packet.pts.or(packet.dts).or(self.next),
            _ => packet.pts.or(self.next).or(packet.dts),
        }
        .unwrap_or(0);
        let duration = packet.duration.filter(|&duration| duration > 0);
        if self.lacks_duration {
            self.lacks_duration = false;
            self.set_default_duration(duration);
        }
        let length = duration
            .or_else(|| track::default_duration(&self.entry))
            .and_then(|duration| i64::try_from(duration).ok())
            .unwrap_or(0);
        self.next = Some(timestamp.saturating_add(length));
        let sort_ts = packet.dts.unwrap_or(timestamp).saturating_add(self.offset);
        let mut timestamp = timestamp.saturating_add(self.offset);
        // The first packet starts at 0, but its container may have rounded to milliseconds.
        if self.offset > 0 && (-ROUNDING..0).contains(&timestamp) {
            timestamp = 0;
        }
        let frame = Frame {
            track: 0,
            timestamp,
            duration,
            keyframe: packet.key || self.kind == TrackKind::Subtitle,
            discardable: packet.disposable,
            data: packet.data,
            additions: Vec::new(),
            discard_padding,
            codec_state: None,
        };
        let (_, frame) = self.queue.push_back_mut((sort_ts, frame));
        frame
    }

    /// `duration` can be rounded, but the frame has a whole number of samples.
    fn set_default_duration(&mut self, duration: Option<u64>) {
        let rate = u128::from(self.sample_rate);
        let samples = u128::from(duration.unwrap_or(0)) * rate + 500_000_000;
        let samples = u64::try_from(samples / 1_000_000_000).unwrap_or(0);
        if samples > 0 {
            let duration = entry::samples_to_ns(samples, self.sample_rate);
            self.entry
                .set(Element::uint(ids::DEFAULT_DURATION, duration));
        }
    }
}

/// The largest error of a time in milliseconds.
const ROUNDING: i64 = 1_000_000;

/// Whether all frames of a track have the same number of samples.
fn has_equal_frames(codec: Id) -> bool {
    matches!(
        codec,
        Id::AAC
            | Id::AC3
            | Id::EAC3
            | Id::DTS
            | Id::TRUEHD
            | Id::MLP
            | Id::MP1
            | Id::MP2
            | Id::MP3
            | Id::FLAC
            | Id::TTA
            | Id::WAVPACK
    )
}

/// The time at the end of the packet that is not to be played, from `AV_PKT_DATA_SKIP_SAMPLES`:
/// the samples to skip at the start and at the end as little-endian numbers, then two reasons.
fn discard_padding(packet: &AvPacket, sample_rate: u32) -> Option<i64> {
    let data = packet.side_data(SideData::SkipSamples)?;
    let samples = u32::from_le_bytes(*data.get(4..)?.first_chunk()?);
    if samples == 0 {
        return None;
    }
    i64::try_from(entry::samples_to_ns(samples.into(), sample_rate)).ok()
}

fn boxed<C: Codec + 'static>(out: Output, codec: C) -> Result<Box<dyn Packetizer>, Error> {
    Ok(Box::new(Track { out, codec }))
}

/// The bitstream filters the packets of a stream need before they come to its packetizer: names
/// and options.
pub fn bsf_chain(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Vec<(&'static str, Option<String>)> {
    let mut chain = Vec::new();
    match info.codec {
        Id::AAC if info.extradata.is_empty() => chain.push(("aac_adtstoasc", None)),
        Id::HDMV_PGS_SUBTITLE => chain.push(("pgs_frame_merge", None)),
        Id::VP9 => chain.push(("vp9_superframe", None)),
        // AVI files can have two pictures in a packet and an empty one after it.
        Id::MPEG4 => chain.push(("mpeg4_unpack_bframes", None)),
        Id::MOV_TEXT => chain.push(("mov2textsub", None)),
        Id::DTS if opts.reduce_to_core => chain.push(("dca_core", None)),
        Id::TRUEHD if opts.reduce_to_core => chain.push(("truehd_core", None)),
        Id::EAC3 if opts.reduce_to_core => chain.push(("eac3_core", None)),
        _ => {}
    }
    if opts.fix_timing
        && let Some((num, den)) = nominal_frame_rate(info, opts)
    {
        match info.codec {
            // fixed_frame_rate_flag stays: the filter fails when it is changed in a stream without
            // HRD parameters.
            Id::H264 => {
                let tick_rate = format!("tick_rate={}/{den}", 2 * num);
                chain.push(("h264_metadata", Some(tick_rate)));
            }
            Id::HEVC => chain.push(("hevc_metadata", Some(format!("tick_rate={num}/{den}")))),
            _ => {}
        }
    }
    chain
}

/// The frame rate as a fraction, from the duration the user gave or from the stream.
fn nominal_frame_rate(info: &AvStreamInfo, opts: &PacketizerOptions) -> Option<(u64, u64)> {
    let duration = opts.default_duration.filter(|&duration| duration > 0);
    duration.map(frame_rate_of).or(entry::frame_rate(info))
}

/// The frame rate as a fraction for a duration in nanoseconds, which is not 0. The duration may be
/// rounded, so this looks for the usual rate behind it: a whole number or a multiple of 1000/1001.
pub(crate) fn frame_rate_of(duration: u64) -> (u64, u64) {
    const SECOND: u64 = 1_000_000_000;
    let usual = [(1, 1), (1000, 1001)].into_iter().find_map(|(scale, den)| {
        let second = SECOND * den;
        let rate = entry::rounded_ratio(second, duration.checked_mul(scale)?);
        let same = rate > 0 && entry::rounded_ratio(second, rate * scale) == duration;
        same.then_some((rate * scale, den))
    });
    usual.unwrap_or((SECOND, duration))
}

/// Makes the packetizer for a stream. [`Error::Unsupported`] when the codec cannot be stored in
/// Matroska or when the stream lacks parameters.
pub fn create(info: &AvStreamInfo, opts: &PacketizerOptions) -> Result<Box<dyn Packetizer>, Error> {
    match info.medium {
        media::Type::Video if info.width == 0 || info.height == 0 => {
            return Err(Error::Unsupported("video of unknown size".into()));
        }
        media::Type::Audio if info.sample_rate == 0 || info.channels == 0 => {
            return Err(Error::Unsupported("audio of unknown format".into()));
        }
        _ => {}
    }
    match info.codec {
        Id::H264 => h264::create(info, opts),
        Id::HEVC => hevc::create(info, opts),
        Id::VVC => vvc::create(info, opts),
        Id::AV1 => av1::create(info, opts),
        Id::MPEG1VIDEO => mpegvideo::create(info, opts, "V_MPEG1"),
        Id::MPEG2VIDEO => mpegvideo::create(info, opts, "V_MPEG2"),
        Id::MPEG4 => mpegvideo::create_asp(info, opts),
        Id::VP8 => passthrough::video(info, opts, "V_VP8", Vec::new()),
        Id::VP9 => passthrough::video(info, opts, "V_VP9", Vec::new()),
        Id::FFV1 => passthrough::video(info, opts, "V_FFV1", info.extradata.clone()),
        Id::THEORA => {
            let private = xiph::theora_private(&info.extradata)?;
            passthrough::video(info, opts, "V_THEORA", private)
        }
        Id::PRORES => passthrough::prores(info, opts),

        Id::AC3 => {
            let patch = dialnorm(opts, dialnorm::remove_ac3);
            passthrough::changed_audio(info, "A_AC3", patch, None)
        }
        Id::EAC3 => {
            let patch = dialnorm(opts, dialnorm::remove_ac3);
            let core = opts.reduce_to_core.then_some(core_audio::eac3 as _);
            passthrough::changed_audio(info, "A_EAC3", patch, core)
        }
        Id::DTS => {
            let patch = dialnorm(opts, dialnorm::remove_dts);
            let core = opts.reduce_to_core.then_some(core_audio::dts as _);
            passthrough::changed_audio(info, "A_DTS", patch, core)
        }
        Id::TRUEHD => {
            let patch = dialnorm(opts, dialnorm::remove_truehd);
            passthrough::changed_audio(info, "A_TRUEHD", patch, None)
        }
        Id::MLP => passthrough::audio(info, "A_MLP"),
        Id::MP1 => passthrough::audio(info, "A_MPEG/L1"),
        Id::MP2 => passthrough::audio(info, "A_MPEG/L2"),
        Id::MP3 => passthrough::audio(info, "A_MPEG/L3"),
        Id::TTA => passthrough::audio(info, "A_TTA1"),
        Id::PCM_U8 => passthrough::pcm(info, "A_PCM/INT/LIT", 8),
        Id::PCM_S16LE => passthrough::pcm(info, "A_PCM/INT/LIT", 16),
        Id::PCM_S24LE => passthrough::pcm(info, "A_PCM/INT/LIT", 24),
        Id::PCM_S32LE => passthrough::pcm(info, "A_PCM/INT/LIT", 32),
        Id::PCM_S16BE => passthrough::pcm(info, "A_PCM/INT/BIG", 16),
        Id::PCM_S24BE => passthrough::pcm(info, "A_PCM/INT/BIG", 24),
        Id::PCM_S32BE => passthrough::pcm(info, "A_PCM/INT/BIG", 32),
        Id::PCM_F32LE => passthrough::pcm(info, "A_PCM/FLOAT/IEEE", 32),
        Id::PCM_F64LE => passthrough::pcm(info, "A_PCM/FLOAT/IEEE", 64),
        Id::AAC => aac::create(info, opts),
        Id::FLAC => flac::create(info),
        Id::OPUS => opus::create(info),
        Id::VORBIS => xiph::vorbis(info),
        Id::ALAC => passthrough::alac(info),
        Id::WAVPACK => wavpack::create(info),

        Id::HDMV_PGS_SUBTITLE => pgs::create(info),
        Id::HDMV_TEXT_SUBTITLE => textst::create(info),
        Id::DVD_SUBTITLE => vobsub::create(info),
        Id::DVB_SUBTITLE => dvbsub::create(info),
        Id::SUBRIP | Id::TEXT | Id::MOV_TEXT => text::plain(info),
        Id::ASS | Id::SSA => text::ass(info),
        Id::WEBVTT => text::webvtt(info),

        _ => match info.medium {
            media::Type::Video => vfw::create(info, opts),
            media::Type::Audio => acm::create(info),
            _ => Err(unsupported(info)),
        },
    }
}

fn dialnorm(opts: &PacketizerOptions, remove: fn(&mut [u8])) -> Option<fn(&mut [u8])> {
    opts.remove_dialnorm.then_some(remove)
}

/// The error for a codec that has no mapping.
fn unsupported(info: &AvStreamInfo) -> Error {
    Error::Unsupported(format!("codec {} in Matroska", info.codec.name()))
}

/// The error for an enhancement layer that the track does not have.
fn no_enhancement() -> Error {
    Error::Unsupported("an enhancement layer for this track".into())
}

/// The error for extradata or a packet that is not what the codec prescribes.
fn invalid(info: &str) -> Error {
    Error::Invalid(format!("invalid {info}"))
}

#[cfg(test)]
mod tests;
