//! Filter graphs between a decoder and an encoder.

use ffmpeg_next::Frame;

use super::ffi::{self, Graph, GraphKind, PictureOutput, SampleOutput};
use crate::error::Error;

/// The pictures that go into a graph. Numbers of FFmpeg enumerations are kept as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoInput {
    pub width: u32,
    pub height: u32,
    /// An `AVPixelFormat`.
    pub format: i32,
    pub time_base: (i32, i32),
    pub sar: (i32, i32),
    /// Not positive when unknown.
    pub frame_rate: (i32, i32),
    pub color_space: i32,
    pub color_range: i32,
}

impl VideoInput {
    fn source_args(&self) -> String {
        let (sar_num, sar_den) = self.sar;
        let mut args = format!(
            "video_size={}x{}:pix_fmt={}:time_base={}/{}:pixel_aspect={sar_num}/{}:\
             colorspace={}:range={}",
            self.width,
            self.height,
            self.format,
            self.time_base.0,
            self.time_base.1,
            sar_den.max(1),
            self.color_space,
            self.color_range,
        );
        let (num, den) = self.frame_rate;
        if num > 0 && den > 0 {
            args += &format!(":frame_rate={num}/{den}");
        }
        args
    }
}

/// The samples that go into a graph. The unit of their timestamps is one sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInput {
    /// An `AVSampleFormat`.
    pub format: i32,
    pub sample_rate: u32,
    /// The name of a channel layout.
    pub layout: String,
}

impl AudioInput {
    fn source_args(&self) -> String {
        format!(
            "time_base=1/{0}:sample_rate={0}:sample_fmt={1}:channel_layout={2}",
            self.sample_rate, self.format, self.layout
        )
    }
}

/// What the samples that leave a graph may be. Of several rates or layouts, the graph takes the
/// one that is closest to what it has; an empty list allows all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTarget {
    /// The name of a sample format.
    pub format: String,
    pub sample_rates: Vec<u32>,
    pub layouts: Vec<String>,
}

impl AudioTarget {
    fn filter(&self) -> String {
        let mut filter = format!("aformat=sample_fmts={}", self.format);
        if !self.sample_rates.is_empty() {
            let rates: Vec<String> = self.sample_rates.iter().map(u32::to_string).collect();
            filter += &format!(":sample_rates={}", rates.join("|"));
        }
        if !self.layouts.is_empty() {
            filter += &format!(":channel_layouts={}", self.layouts.join("|"));
        }
        filter
    }
}

/// A graph with one input and one output.
pub struct FilterGraph {
    graph: Graph,
}

impl FilterGraph {
    /// A graph that runs the filters of the user, if any, scales to `size`, if given, and
    /// converts to the pixel format with the given name.
    pub fn video(
        input: &VideoInput,
        user: Option<&str>,
        size: Option<(u32, u32)>,
        pix_fmt: &str,
        threads: u32,
    ) -> Result<Self, Error> {
        let mut chain = user.unwrap_or("null").to_owned();
        if let Some((width, height)) = size {
            chain += &format!(",scale={width}:{height}");
        }
        chain += &format!(",format=pix_fmts={pix_fmt}");
        Self::new(
            GraphKind::Video,
            &input.source_args(),
            &chain,
            user,
            threads,
        )
    }

    /// A graph that runs the filters of the user, if any, and converts to `target`.
    pub fn audio(
        input: &AudioInput,
        user: Option<&str>,
        target: &AudioTarget,
        threads: u32,
    ) -> Result<Self, Error> {
        let chain = format!("{},{}", user.unwrap_or("anull"), target.filter());
        Self::new(
            GraphKind::Audio,
            &input.source_args(),
            &chain,
            user,
            threads,
        )
    }

    fn new(
        kind: GraphKind,
        source_args: &str,
        chain: &str,
        user: Option<&str>,
        threads: u32,
    ) -> Result<Self, Error> {
        let graph =
            Graph::new(kind, source_args, chain, threads).map_err(|err| match (err, user) {
                // Without filters of the user it cannot be their fault.
                (Error::Av(message), Some(user)) => {
                    Error::Invalid(format!("cannot use the filter graph '{user}': {message}"))
                }
                (err, _) => err,
            })?;
        Ok(Self { graph })
    }

    /// Gives the graph a frame, or `None` at the end. After each call,
    /// [`receive`](Self::receive) must be called until it returns `None`.
    pub fn send(&mut self, frame: Option<&Frame>) -> Result<(), Error> {
        self.graph.send(frame)
    }

    /// The next frame; `None` when the graph needs more or has delivered everything.
    pub fn receive(&mut self) -> Result<Option<Frame>, Error> {
        self.graph.receive()
    }

    /// Lets every audio frame except the last have this number of samples.
    pub fn set_frame_size(&mut self, samples: u32) {
        self.graph.set_frame_size(samples);
    }

    /// The unit of the timestamps of received frames.
    pub fn time_base(&self) -> (i32, i32) {
        self.graph.time_base()
    }

    pub fn picture_output(&self) -> PictureOutput {
        self.graph.picture_output()
    }

    pub fn sample_output(&self) -> Result<SampleOutput, Error> {
        self.graph.sample_output()
    }
}

/// The sample format to encode: the one the decoder makes, or the same samples in the other
/// arrangement, when the encoder takes it, so that nothing is lost; else the first one of the
/// encoder. An empty list of the encoder allows all.
pub fn choose_sample_format(decoded: i32, supported: &[i32]) -> i32 {
    let same = [Some(decoded), ffi::other_arrangement(decoded)];
    same.into_iter()
        .flatten()
        .find(|format| supported.contains(format))
        .or(supported.first().copied())
        .unwrap_or(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::av::encode::find_encoder;
    use ffmpeg_next::format::{Pixel, Sample, sample};
    use ffmpeg_next::media::Type;
    use ffmpeg_next::{ffi as sys, frame};

    fn number(format: Sample) -> i32 {
        sys::AVSampleFormat::from(format) as i32
    }

    #[test]
    fn samples_keep_their_precision() {
        use sample::Type::{Packed, Planar};
        let choice = |decoded, encoder| {
            let encoder = find_encoder(encoder, Type::Audio).unwrap();
            choose_sample_format(number(decoded), &ffi::supported_sample_formats(encoder))
        };
        // 24 bits in 32: a lossless encoder must not cut them.
        assert_eq!(
            choice(Sample::I32(Packed), "flac"),
            number(Sample::I32(Packed))
        );
        assert_eq!(
            choice(Sample::I32(Planar), "flac"),
            number(Sample::I32(Packed))
        );
        assert_eq!(
            choice(Sample::I16(Planar), "flac"),
            number(Sample::I16(Packed))
        );
        // FLAC has no floating-point samples.
        assert_eq!(
            choice(Sample::F32(Planar), "flac"),
            number(Sample::I16(Packed))
        );
        assert_eq!(
            choice(Sample::F32(Packed), "libopus"),
            number(Sample::F32(Packed))
        );
        assert_eq!(
            choice(Sample::F32(Packed), "aac"),
            number(Sample::F32(Planar))
        );
        assert_eq!(
            choice(Sample::I16(Packed), "aac"),
            number(Sample::F32(Planar))
        );
        let (float, planar) = (number(Sample::F32(Packed)), number(Sample::I16(Planar)));
        assert_eq!(choose_sample_format(planar, &[float]), float);
        assert_eq!(choose_sample_format(planar, &[]), planar);
    }

    fn input() -> VideoInput {
        VideoInput {
            width: 64,
            height: 48,
            format: sys::AVPixelFormat::from(Pixel::YUV420P) as i32,
            time_base: (1, 1000),
            sar: (4, 3),
            frame_rate: (25, 1),
            color_space: 2,
            color_range: 0,
        }
    }

    #[test]
    fn pictures_are_filtered() {
        let mut graph =
            FilterGraph::video(&input(), Some("scale=32:24"), None, "yuv420p10le", 1).unwrap();
        let output = graph.picture_output();
        assert_eq!((output.width, output.height), (32, 24));
        assert_eq!(
            output.format,
            sys::AVPixelFormat::from(Pixel::YUV420P10LE) as i32
        );
        assert_eq!((output.sar, output.frame_rate), ((4, 3), (25, 1)));
        assert_eq!(graph.time_base(), (1, 1000));
        for i in 0..3 {
            let mut frame = frame::Video::new(Pixel::YUV420P, 64, 48);
            for plane in 0..frame.planes() {
                frame.data_mut(plane).fill(16);
            }
            frame.set_pts(Some(i * 40));
            graph.send(Some(&frame)).unwrap();
            // The graph has its own reference.
            drop(frame);
            let filtered = graph.receive().unwrap().unwrap();
            assert_eq!(filtered.pts(), Some(i * 40));
            assert_eq!(ffi::picture_format(&filtered), (32, 24, output.format));
            assert!(graph.receive().unwrap().is_none());
        }
        graph.send(None).unwrap();
        assert!(graph.receive().unwrap().is_none());
    }

    #[test]
    fn a_wrong_graph_is_named() {
        for user in [
            "nonsense",
            "scale=x:y",
            "split",
            "null,",
            "anull",
            "[a]null",
            "color,null",
        ] {
            let result = FilterGraph::video(&input(), Some(user), None, "yuv420p", 1);
            match result.map(drop) {
                Err(Error::Invalid(message)) => assert!(message.contains(user), "{message}"),
                other => panic!("{user}: {other:?}"),
            }
        }
    }

    #[test]
    fn samples_are_converted_and_cut_into_frames() {
        let input = AudioInput {
            format: number(Sample::I16(sample::Type::Packed)),
            sample_rate: 48_000,
            layout: "stereo".into(),
        };
        let target = AudioTarget {
            format: "fltp".into(),
            sample_rates: vec![8000, 44_100],
            layouts: vec!["mono".into(), "stereo".into(), "5.1".into()],
        };
        let mut graph = FilterGraph::audio(&input, None, &target, 1).unwrap();
        // The closest rate and layout.
        let expected = SampleOutput {
            format: number(Sample::F32(sample::Type::Planar)),
            sample_rate: 44_100,
            layout: "stereo".into(),
        };
        assert_eq!(graph.sample_output().unwrap(), expected);
        graph.set_frame_size(1000);
        let mut sizes = Vec::new();
        for i in 0..11 {
            let frame = (i < 10).then(|| {
                let layout = ffmpeg_next::ChannelLayout::STEREO;
                let mut frame = frame::Audio::new(Sample::I16(sample::Type::Packed), 480, layout);
                frame.set_rate(48_000);
                frame.data_mut(0).fill(0);
                frame.set_pts(Some(i * 480));
                frame
            });
            graph.send(frame.as_deref()).unwrap();
            while let Some(frame) = graph.receive().unwrap() {
                sizes.push(ffi::sample_count(&frame));
            }
        }
        // 4800 samples at 48 kHz are 4410 at 44.1 kHz.
        assert_eq!(sizes, [1000, 1000, 1000, 1000, 410]);
    }
}
