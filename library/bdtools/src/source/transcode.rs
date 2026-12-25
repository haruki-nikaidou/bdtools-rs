//! Encodes one track again: packets go in, packets of another codec come out.

use std::collections::VecDeque;

use ffmpeg_next::codec::packet::side_data::Type as PacketData;
use ffmpeg_next::frame::side_data::Type as FrameData;
use ffmpeg_next::{Codec, Frame, Packet, Rescale, codec, media};

use crate::av::decode::Decoder;
use crate::av::encode::{Encoder, find_encoder};
use crate::av::ffi::{self, AudioSettings, EncoderSettings, VideoSettings};
use crate::av::filter::{AudioInput, AudioTarget, FilterGraph, VideoInput, choose_sample_format};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::mux::options::EncodeSpec;

/// The transfer functions of HDR10 (PQ) and HLG, as `AVColorTransferCharacteristic`.
const HDR_TRANSFERS: [i32; 2] = [16, 18];

/// The kinds of static HDR metadata, in packets and in frames; the data is the same.
const HDR_DATA: [(PacketData, FrameData); 2] = [
    (
        PacketData::MasteringDisplayMetadata,
        FrameData::MasteringDisplayMetadata,
    ),
    (PacketData::ContentLightLevel, FrameData::ContentLightLevel),
];

/// Decoder, filter graph and encoder of a track.
///
/// Everything is set up at once from the stream parameters, so that a wrong encoder, option or
/// filter is an error before anything is written, and [`info`](Self::info) describes the output
/// from the start. This needs what libavformat finds by probing: the picture size and pixel
/// format, or the sample format, sample rate and channels. A stream without them is
/// [`Error::Unsupported`]. Missing extradata is no problem; the decoders read the headers in the
/// packets.
///
/// When the format changes in the stream, the graph is made again, and its output is converted to
/// what the encoder was opened for.
pub struct Transcoder {
    decoder: Decoder,
    graph: FilterGraph,
    encoder: Encoder,
    stage: Stage,
    user_filter: Option<String>,
    threads: u32,
    /// The time base of the packets that come in.
    time_base: (i32, i32),
    info: AvStreamInfo,
    /// Whether a frame has been decoded.
    started: bool,
    last_pts: Option<i64>,
    encoded_frames: u64,
    dropped_frames: u64,
    packets: VecDeque<Packet>,
}

/// What depends on the kind of track.
enum Stage {
    Video {
        input: VideoInput,
        /// The size and the name of the pixel format that the encoder gets.
        size: (u32, u32),
        pix_fmt: String,
    },
    Audio {
        input: AudioInput,
        /// What the encoder gets.
        target: AudioTarget,
        clock: SampleClock,
        /// Cuts the samples into frames for an encoder that needs a fixed size. It stays when the
        /// graph in front of it changes, because only the last frame may be shorter.
        framer: Option<FilterGraph>,
    },
}

impl Transcoder {
    /// Sets up the transcoder for a stream with these parameters. With `None` threads,
    /// libavcodec chooses their number.
    pub fn new(
        parameters: codec::Parameters,
        info: &AvStreamInfo,
        spec: &EncodeSpec,
        threads: Option<u32>,
    ) -> Result<Self, Error> {
        let threads = threads.unwrap_or(0);
        // The cheapest check comes first; it also refuses other kinds of streams.
        let codec = find_encoder(&spec.encoder, info.medium)?;
        let user_filter = spec.filter.clone();
        let user = user_filter.as_deref();
        let (stage, graph, settings) = match info.medium {
            media::Type::Audio => {
                let input = audio_input(info)?;
                let supported = ffi::supported_sample_formats(codec);
                let format = choose_sample_format(input.format, &supported);
                let target = AudioTarget {
                    format: ffi::sample_format_name(format).unwrap_or_default(),
                    sample_rates: ffi::supported_sample_rates(codec),
                    layouts: ffi::supported_channel_layouts(codec),
                };
                let graph = FilterGraph::audio(&input, user, &target, threads)?;
                let output = graph.sample_output()?;
                let settings = AudioSettings {
                    format: output.format,
                    sample_rate: output.sample_rate,
                    layout: output.layout,
                    bits_per_raw_sample: raw_bits(output.format, info.bits_per_raw_sample),
                };
                let stage = Stage::Audio {
                    input,
                    target: AudioTarget {
                        sample_rates: vec![settings.sample_rate],
                        layouts: vec![settings.layout.clone()],
                        ..target
                    },
                    clock: SampleClock::default(),
                    framer: None,
                };
                (stage, graph, EncoderSettings::Audio(settings))
            }
            _ => {
                let (input, native) = video_input(info)?;
                let pix_fmt = spec.pix_fmt.clone().unwrap_or(native);
                let graph = FilterGraph::video(&input, user, None, &pix_fmt, threads).map_err(
                    |err| match (&spec.pix_fmt, err) {
                        (Some(name), Error::Av(message)) => Error::Invalid(format!(
                            "cannot use the pixel format '{name}': {message}"
                        )),
                        (_, err) => err,
                    },
                )?;
                let output = graph.picture_output();
                let settings = VideoSettings {
                    width: output.width,
                    height: output.height,
                    format: output.format,
                    sar: output.sar,
                    frame_rate: output.frame_rate,
                    time_base: video_time_base(codec, graph.time_base(), output.frame_rate),
                    color_primaries: info.color_primaries,
                    color_trc: info.color_trc,
                    color_space: info.color_space,
                    color_range: info.color_range,
                    chroma_location: info.chroma_location,
                };
                let stage = Stage::Video {
                    input,
                    size: (output.width, output.height),
                    pix_fmt,
                };
                (stage, graph, EncoderSettings::Video(settings))
            }
        };
        let encoder = Encoder::new(codec, &settings, &spec.options, spec.bit_rate, threads)?;
        let mut this = Self {
            decoder: Decoder::new(parameters, info.time_base, threads)?,
            graph,
            info: output_info(&encoder, info),
            encoder,
            stage,
            user_filter,
            threads,
            time_base: info.time_base,
            started: false,
            last_pts: None,
            encoded_frames: 0,
            dropped_frames: 0,
            packets: VecDeque::new(),
        };
        this.add_framer(&settings)?;
        Ok(this)
    }

    fn add_framer(&mut self, settings: &EncoderSettings) -> Result<(), Error> {
        if let Stage::Audio { target, framer, .. } = &mut self.stage
            && let EncoderSettings::Audio(settings) = settings
            && let Some(size) = self.encoder.frame_size()
        {
            let input = AudioInput {
                format: settings.format,
                sample_rate: settings.sample_rate,
                layout: settings.layout.clone(),
            };
            let mut graph = FilterGraph::audio(&input, None, target, self.threads)?;
            graph.set_frame_size(size);
            *framer = Some(graph);
        }
        Ok(())
    }

    /// Describes the encoded stream like a stream of an input, for
    /// [`packetizer::create`](crate::packetizer::create). The packets have its `time_base`.
    ///
    /// Only the static HDR metadata can be missing at first, see
    /// [`awaits_hdr`](Self::awaits_hdr).
    pub fn info(&self) -> &AvStreamInfo {
        &self.info
    }

    /// Whether the video is HDR, but its container does not have all of the static metadata.
    /// Then [`info`](Self::info) gets it from the first picture, which is before the first packet
    /// comes out.
    pub fn awaits_hdr(&self) -> bool {
        let has = |wanted| self.info.side_data.iter().any(|(kind, _)| *kind == wanted);
        !self.started
            && self.info.medium == media::Type::Video
            && HDR_TRANSFERS.contains(&self.info.color_trc)
            && !HDR_DATA.iter().all(|&(kind, _)| has(kind))
    }

    /// Adds the next packet of the stream.
    pub fn send(&mut self, packet: &Packet) -> Result<(), Error> {
        self.decode(Some(packet))
    }

    /// Ends the stream and finishes all frames.
    pub fn flush(&mut self) -> Result<(), Error> {
        self.decode(None)?;
        self.graph.send(None)?;
        self.take_filtered()?;
        if let Stage::Audio {
            framer: Some(framer),
            ..
        } = &mut self.stage
        {
            framer.send(None)?;
        }
        self.take_framed()?;
        self.encoder.send(None)?;
        self.take_encoded()
    }

    /// The next encoded packet, if there is one.
    pub fn receive(&mut self) -> Option<Packet> {
        self.packets.pop_front()
    }

    /// The number of frames given to the encoder so far.
    pub fn encoded_frames(&self) -> u64 {
        self.encoded_frames
    }

    /// The number of pictures that were left out because they are not later than the one before, or
    /// of audio frames that were left out because they overlap the one before.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    /// The number of errors in the stream that the decoder skipped.
    pub fn damaged(&self) -> u64 {
        self.decoder.damaged()
    }

    fn decode(&mut self, packet: Option<&Packet>) -> Result<(), Error> {
        self.decoder.send(packet)?;
        while let Some(mut frame) = self.decoder.receive()? {
            self.adapt_graph(&mut frame)?;
            if !self.set_time(&mut frame) {
                self.dropped_frames += 1;
                continue;
            }
            if !self.started {
                self.started = true;
                self.add_hdr(&frame);
            }
            self.graph.send(Some(&frame))?;
            self.take_filtered()?;
        }
        Ok(())
    }

    /// Makes the graph again when the frame has another format than the ones before.
    fn adapt_graph(&mut self, frame: &mut Frame) -> Result<(), Error> {
        let user = self.user_filter.as_deref();
        let graph = match &mut self.stage {
            Stage::Video {
                input,
                size,
                pix_fmt,
            } => {
                let (width, height, format) = ffi::picture_format(frame);
                if (width, height, format) == (input.width, input.height, input.format) {
                    return Ok(());
                }
                (input.width, input.height, input.format) = (width, height, format);
                FilterGraph::video(input, user, Some(*size), pix_fmt, self.threads)?
            }
            Stage::Audio { input, target, .. } => {
                ffi::complete_channel_layout(frame);
                let (format, sample_rate, layout) = ffi::sample_format(frame);
                let new = AudioInput {
                    format,
                    sample_rate,
                    layout,
                };
                if new == *input {
                    return Ok(());
                }
                *input = new;
                FilterGraph::audio(input, user, target, self.threads)?
            }
        };
        // What the old graph still holds comes first.
        self.graph.send(None)?;
        self.take_filtered()?;
        self.graph = graph;
        Ok(())
    }

    /// Sets the time of a decoded frame; `false` when it must be left out.
    fn set_time(&mut self, frame: &mut Frame) -> bool {
        let time = frame.timestamp().or(frame.pts());
        match &mut self.stage {
            Stage::Video { .. } => {
                frame.set_pts(time);
                ffi::clear_picture_type(frame);
            }
            Stage::Audio { input, clock, .. } => {
                let unit = (1, input.sample_rate.cast_signed());
                let samples = i64::from(ffi::sample_count(frame));
                // Containers round times to their unit.
                let tolerance = 2_i64.rescale(self.time_base, unit).max(1);
                let time = time.map(|time| time.rescale(self.time_base, unit));
                let time = clock.next(time, samples, input.sample_rate, tolerance);
                frame.set_pts(time);
                ffi::set_frame_duration(frame, samples);
                return time.is_some();
            }
        }
        true
    }

    /// Completes the HDR metadata by that of a picture.
    fn add_hdr(&mut self, frame: &Frame) {
        if self.info.medium != media::Type::Video {
            return;
        }
        for (kind, frame_kind) in HDR_DATA {
            let is_known = self.info.side_data.iter().any(|(known, _)| *known == kind);
            if let (false, Some(data)) = (is_known, frame.side_data(frame_kind)) {
                self.info.side_data.push((kind, data.data().to_vec()));
            }
        }
    }

    fn take_filtered(&mut self) -> Result<(), Error> {
        while let Some(mut frame) = self.graph.receive()? {
            let time_base = self.graph.time_base();
            if let Stage::Audio {
                framer: Some(framer),
                ..
            } = &mut self.stage
            {
                // The framer has the sample rate of the encoder, whose unit is one sample.
                rescale(&mut frame, time_base, framer.time_base());
                framer.send(Some(&frame))?;
                self.take_framed()?;
            } else {
                self.encode(frame, time_base)?;
            }
        }
        Ok(())
    }

    fn take_framed(&mut self) -> Result<(), Error> {
        while let Stage::Audio {
            framer: Some(framer),
            ..
        } = &mut self.stage
        {
            let time_base = framer.time_base();
            let Some(frame) = framer.receive()? else {
                return Ok(());
            };
            self.encode(frame, time_base)?;
        }
        Ok(())
    }

    fn encode(&mut self, mut frame: Frame, time_base: (i32, i32)) -> Result<(), Error> {
        rescale(&mut frame, time_base, self.encoder.time_base());
        if matches!(self.stage, Stage::Video { .. }) {
            // Encoders need increasing times. A picture without one follows the one before.
            let pts = frame.pts().unwrap_or_else(|| {
                let duration = ffi::frame_duration(&frame).max(1);
                self.last_pts.map_or(0, |last| last + duration)
            });
            if self.last_pts.is_some_and(|last| pts <= last) {
                self.dropped_frames += 1;
                return Ok(());
            }
            frame.set_pts(Some(pts));
            self.last_pts = Some(pts);
        }
        self.encoded_frames += 1;
        self.encoder.send(Some(&frame))?;
        self.take_encoded()
    }

    fn take_encoded(&mut self) -> Result<(), Error> {
        while let Some(packet) = self.encoder.receive()? {
            // The FLAC encoder ends with a packet that only has new headers. The checksum of all
            // samples in them is not needed.
            if packet.size() > 0 {
                self.packets.push_back(packet);
            }
        }
        Ok(())
    }
}

/// Gives frames of samples exact times without overlaps.
///
/// A time that is off by no more than the rounding of the container is replaced by the end of the
/// frame before. Where two parts of a playlist meet, the last frame of the first part usually
/// reaches into the second one. Then either the next frame is left out or it comes a bit later,
/// whichever moves the samples less, so that they are never off by more than half a frame.
#[derive(Debug, Default)]
struct SampleClock {
    /// The end of the last frame, with the sample rate that is the unit.
    end: Option<(i64, u32)>,
}

impl SampleClock {
    /// The time of a frame with this many samples, all in samples; `None` to leave it out.
    fn next(
        &mut self,
        time: Option<i64>,
        samples: i64,
        sample_rate: u32,
        tolerance: i64,
    ) -> Option<i64> {
        let unit = |rate: u32| (1, rate.cast_signed());
        let expected = self
            .end
            .map(|(end, rate)| end.rescale(unit(rate), unit(sample_rate)));
        let time = match (time, expected) {
            (Some(time), Some(expected)) => {
                let overlap = expected - time;
                if overlap > tolerance && overlap * 2 >= samples {
                    return None;
                }
                // Only a gap that is no rounding stays.
                if overlap < -tolerance { time } else { expected }
            }
            (time, expected) => time.or(expected).unwrap_or(0),
        };
        self.end = Some((time + samples, sample_rate));
        Some(time)
    }
}

fn rescale(frame: &mut Frame, from: (i32, i32), to: (i32, i32)) {
    if from != to {
        frame.set_pts(frame.pts().map(|pts| pts.rescale(from, to)));
        let duration = ffi::frame_duration(frame).rescale(from, to);
        ffi::set_frame_duration(frame, duration);
    }
}

/// The number of used bits to tell an encoder: only samples of 32 bits are larger than what they
/// are made from.
fn raw_bits(format: i32, source_bits: i32) -> i32 {
    let is_32_bit = matches!(
        ffi::sample_format_name(format).as_deref(),
        Some("s32" | "s32p")
    );
    if is_32_bit && (1..32).contains(&source_bits) {
        source_bits
    } else {
        0
    }
}

/// What the graph gets, and the name of the pixel format.
fn video_input(info: &AvStreamInfo) -> Result<(VideoInput, String), Error> {
    let format = ffi::pixel_format_name(info.format);
    let (Some(format), true) = (format, info.width > 0 && info.height > 0) else {
        return Err(Error::Unsupported(
            "encoding video of unknown size or pixel format".into(),
        ));
    };
    let is_known = |(num, den): (i32, i32)| num > 0 && den > 0;
    let input = VideoInput {
        width: info.width,
        height: info.height,
        format: info.format,
        time_base: info.time_base,
        sar: info.sar,
        frame_rate: if is_known(info.avg_frame_rate) {
            info.avg_frame_rate
        } else {
            info.r_frame_rate
        },
        color_space: info.color_space,
        color_range: info.color_range,
    };
    Ok((input, format))
}

/// The unit of the times of an encoder: that of the graph, which is that of the stream unless a
/// filter of the user has changed it. MPEG-1, 2 and 4 cannot store such fine units; their encoders
/// get one picture as the unit.
fn video_time_base(codec: Codec, graph: (i32, i32), frame_rate: (i32, i32)) -> (i32, i32) {
    let needs_rate = ffi::has_fixed_frame_rates(codec) || codec.id() == codec::Id::MPEG4;
    match frame_rate {
        (num, den) if needs_rate && num > 0 && den > 0 => (den, num),
        _ => graph,
    }
}

fn audio_input(info: &AvStreamInfo) -> Result<AudioInput, Error> {
    let format = ffi::sample_format_name(info.format);
    if format.is_none() || info.sample_rate == 0 || info.channels == 0 {
        return Err(Error::Unsupported(
            "encoding audio of unknown format".into(),
        ));
    }
    Ok(AudioInput {
        format: info.format,
        sample_rate: info.sample_rate,
        layout: ffi::channel_layout_name(info.channels, info.channel_mask),
    })
}

/// The stream of the encoder in the place of the source stream. Of the side data only the static
/// HDR metadata still applies: Dolby Vision, for example, does not survive.
fn output_info(encoder: &Encoder, source: &AvStreamInfo) -> AvStreamInfo {
    let is_hdr = |wanted: &PacketData| HDR_DATA.iter().any(|(kind, _)| kind == wanted);
    let side_data = source.side_data.iter();
    AvStreamInfo {
        index: source.index,
        id: source.id,
        disposition: source.disposition,
        metadata: source.metadata.clone(),
        side_data: side_data
            .filter(|(kind, _)| is_hdr(kind))
            .cloned()
            .collect(),
        ..encoder.info()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_times_become_exact() {
        let mut clock = SampleClock::default();
        // AAC frames of 1024 samples at 48 kHz in a container with milliseconds.
        let times = [0, 21, 43, 64, 85];
        for (i, time) in (0..).zip(times) {
            let time = clock.next(Some(time * 48), 1024, 48_000, 96);
            assert_eq!(time, Some(i * 1024));
        }
        // Without a time the frame follows the one before; a real gap stays.
        assert_eq!(clock.next(None, 1024, 48_000, 96), Some(5 * 1024));
        assert_eq!(clock.next(Some(48_000), 1024, 48_000, 96), Some(48_000));
        // The end of the last frame is the same time at another sample rate.
        let time = clock.next(None, 10, 96_000, 96);
        assert_eq!(time, Some(2 * (48_000 + 1024)));
    }

    #[test]
    fn overlaps_do_not_add_up() {
        let mut clock = SampleClock::default();
        let mut next = |time| clock.next(Some(time), 1536, 48_000, 2);
        assert_eq!(next(0), Some(0));
        // Overlaps by 536 samples: the samples move back by that much.
        assert_eq!(next(1000), Some(1536));
        assert_eq!(next(2536), Some(3072));
        // Another 536 are too much together. The next frame leaves a gap of 464 samples.
        assert_eq!(next(3536), None);
        assert_eq!(next(5072), Some(5072));
    }

    #[test]
    fn only_wide_samples_have_unused_bits() {
        let format = |name: &str| {
            (0..12)
                .find(|&format| ffi::sample_format_name(format).as_deref() == Some(name))
                .unwrap()
        };
        assert_eq!(raw_bits(format("s32"), 24), 24);
        assert_eq!(raw_bits(format("s32p"), 20), 20);
        assert_eq!(raw_bits(format("s32"), 32), 0);
        assert_eq!(raw_bits(format("s32"), 0), 0);
        assert_eq!(raw_bits(format("s16"), 24), 0);
        assert_eq!(raw_bits(format("fltp"), 24), 0);
    }
}
