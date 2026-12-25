//! Remuxes files with the packetizers, the transcoder and the writer of this library, without its
//! muxer.

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;

use bdtools::av::ffi::{self, Bsf};
use bdtools::av::io::{AvInput, open};
use bdtools::ebml::Element;
use bdtools::error::Error;
use bdtools::matroska::schema::ids;
use bdtools::matroska::track::TrackKind;
use bdtools::matroska::writer::{
    Compression, CueMode, Frame, LacingMode, OutTrack, SegmentWriter, WriterOptions,
};
use bdtools::mux::options::EncodeSpec;
use bdtools::packetizer::{AvPacket, Packetizer, PacketizerOptions, bsf_chain, create};
use bdtools::source::transcode::Transcoder;
use ffmpeg_next::{Packet, Rescale, media};

const SCALE: u64 = 1_000_000;

/// What happened to a stream of the input.
pub struct Remuxed {
    /// Frames that were left out because their timestamp is negative.
    pub negative: usize,
}

struct Stream {
    index: usize,
    time_base: (i32, i32),
    filters: Vec<Bsf>,
    transcoder: Option<Transcoder>,
    input_time_base: (i32, i32),
    /// `None` while the transcoder waits for HDR metadata.
    packetizer: Option<Box<dyn Packetizer>>,
    frames: VecDeque<(i64, Frame)>,
}

impl Stream {
    /// Sends a packet, or the end of the stream, through the filters from `filter` on.
    fn push(&mut self, packet: Option<&Packet>, filter: usize, origin: i64) -> Result<(), Error> {
        let Some(bsf) = self.filters.get_mut(filter) else {
            return self.transcode(packet, origin);
        };
        bsf.send(packet)?;
        while let Some(filtered) = self.filters[filter].receive()? {
            self.push(Some(&filtered), filter + 1, origin)?;
        }
        match packet {
            Some(_) => Ok(()),
            None => self.push(None, filter + 1, origin),
        }
    }
}

impl Stream {
    fn transcode(&mut self, packet: Option<&Packet>, origin: i64) -> Result<(), Error> {
        let Some(transcoder) = &mut self.transcoder else {
            return self.packetize(packet, origin);
        };
        match packet {
            Some(packet) => {
                // The demuxer of the library moves the start before anything else, too: rounding
                // to samples must not make a time negative.
                let shift = origin.rescale((1, 1_000_000_000), self.input_time_base);
                let mut packet = packet.clone();
                packet.set_pts(packet.pts().map(|time| time - shift));
                packet.set_dts(packet.dts().map(|time| time - shift));
                transcoder.send(&packet)?;
            }
            None => transcoder.flush()?,
        }
        while let Some(encoded) = self.transcoder.as_mut().and_then(Transcoder::receive) {
            self.packetize(Some(&encoded), 0)?;
        }
        match packet {
            Some(_) => Ok(()),
            None => self.packetize(None, origin),
        }
    }

    fn packetize(&mut self, packet: Option<&Packet>, origin: i64) -> Result<(), Error> {
        if let (None, Some(transcoder)) = (&self.packetizer, &self.transcoder) {
            let opts = PacketizerOptions::default();
            self.packetizer = Some(create(transcoder.info(), &opts)?);
        }
        let packetizer = self.packetizer.as_mut().expect("made above or before");
        match packet {
            Some(packet) => packetizer.push(convert(packet, self.time_base, origin))?,
            None => packetizer.flush()?,
        }
        self.frames.extend(std::iter::from_fn(|| packetizer.pop()));
        Ok(())
    }
}

fn to_ns(time: i64, (num, den): (i32, i32)) -> i64 {
    let (num, den) = (i128::from(num) * 1_000_000_000, i128::from(den));
    let time = (i128::from(time) * num + den / 2).div_euclid(den);
    i64::try_from(time).unwrap()
}

fn convert(packet: &Packet, time_base: (i32, i32), origin: i64) -> AvPacket {
    let flags = ffi::packet_flags(packet);
    let duration = to_ns(packet.duration(), time_base);
    AvPacket {
        data: packet.data().unwrap_or_default().to_vec(),
        pts: packet.pts().map(|time| to_ns(time, time_base) - origin),
        dts: packet.dts().map(|time| to_ns(time, time_base) - origin),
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

/// Writes all streams of `input` to the Matroska file `output` and encodes the ones at the
/// positions that have a spec.
pub fn transcode(
    input: &Path,
    output: &Path,
    opts: &PacketizerOptions,
    specs: &[(usize, EncodeSpec)],
) -> Result<Remuxed, Error> {
    bdtools::av::init(0);
    let mut av = open(AvInput::Path(input.into()), None, &[])?;
    let infos: Vec<_> = av
        .streams()
        .map(|stream| ffi::stream_info(&stream))
        .collect();
    let mut origin = 0;
    if ffi::is_ts_discont(&av) {
        let starts = infos
            .iter()
            .filter(|info| matches!(info.medium, media::Type::Video | media::Type::Audio))
            .filter_map(|info| Some(to_ns(info.start_time?, info.time_base)));
        origin = starts.min().unwrap_or(0);
    }
    let mut streams = Vec::new();
    for mut info in infos {
        if let Some((_, spec)) = specs.iter().find(|(index, _)| *index == info.index) {
            let parameters = av.stream(info.index).unwrap().parameters().clone();
            let transcoder = Transcoder::new(parameters, &info, spec, None)?;
            let packetizer = match transcoder.awaits_hdr() {
                true => None,
                false => Some(create(transcoder.info(), opts)?),
            };
            streams.push(Stream {
                index: info.index,
                input_time_base: info.time_base,
                time_base: transcoder.info().time_base,
                filters: Vec::new(),
                transcoder: Some(transcoder),
                packetizer,
                frames: VecDeque::new(),
            });
            continue;
        }
        let mut filters = Vec::new();
        for (name, args) in bsf_chain(&info, opts) {
            let parameters = av.stream(info.index).unwrap().parameters();
            let bsf = Bsf::new(name, args.as_deref(), &parameters, info.time_base)?;
            let extradata = bsf.out_extradata();
            if !extradata.is_empty() {
                info.extradata = extradata;
            }
            filters.push(bsf);
        }
        streams.push(Stream {
            index: info.index,
            input_time_base: info.time_base,
            time_base: info.time_base,
            filters,
            transcoder: None,
            packetizer: Some(create(&info, opts)?),
            frames: VecDeque::new(),
        });
    }
    loop {
        let mut packet = Packet::empty();
        match packet.read(&mut av) {
            Ok(()) => {}
            Err(ffmpeg_next::Error::Eof) => break,
            Err(err) => return Err(err.into()),
        }
        let index = packet.stream();
        if let Some(stream) = streams.iter_mut().find(|stream| stream.index == index) {
            stream.push(Some(&packet), 0, origin)?;
        }
    }
    for stream in &mut streams {
        stream.push(None, 0, origin)?;
    }
    write(streams, output)
}

fn write(mut streams: Vec<Stream>, output: &Path) -> Result<Remuxed, Error> {
    let mut tracks = Vec::new();
    for (i, stream) in streams.iter().enumerate() {
        let packetizer = stream.packetizer.as_ref();
        let packetizer = packetizer.ok_or_else(|| Error::Unsupported("no packets".into()))?;
        let entry = packetizer.entry();
        let mut entry = entry.ok_or_else(|| Error::Unsupported("no entry".into()))?;
        entry.set(Element::uint(ids::TRACK_NUMBER, i as u64 + 1));
        entry.set(Element::uint(ids::TRACK_UID, i as u64 + 1));
        let kind = packetizer.kind();
        tracks.push(OutTrack {
            entry,
            kind,
            cue_mode: CueMode::Keyframes,
            compression: Compression::None,
            lacing: LacingMode::Off,
            primary_video: kind == TrackKind::Video,
        });
    }
    let info = |duration| {
        Element::master(
            ids::INFO,
            vec![
                Element::uint(ids::TIMESTAMP_SCALE, SCALE),
                Element::text(ids::MUXING_APP, "bdtools"),
                Element::text(ids::WRITING_APP, "bdtools"),
                Element::float(ids::DURATION, duration),
            ],
        )
    };
    let opts = WriterOptions {
        webm: false,
        timestamp_scale: SCALE,
        cluster_max_ns: 5_000 * SCALE,
        cluster_max_blocks: 65_535,
        write_cues: true,
        clusters_in_seek_head: false,
        enable_durations: false,
        chapters_reserve: None,
        tags_reserve: None,
    };
    let file = File::create(output)?;
    let mut writer = SegmentWriter::create(file, opts, info(0.0), tracks, None, None, None)?;
    let mut negative = 0;
    let mut end = 0;
    // The frame with the smallest time comes next.
    while let Some((i, _)) = streams
        .iter()
        .enumerate()
        .filter_map(|(i, stream)| Some((i, stream.frames.front()?.0)))
        .min_by_key(|&(_, time)| time)
    {
        let (_, mut frame) = streams[i].frames.pop_front().unwrap();
        if frame.timestamp < 0 {
            negative += 1;
            continue;
        }
        frame.track = i;
        end = end.max(frame.timestamp as u64 + frame.duration.unwrap_or(0));
        writer.write_frame(frame)?;
    }
    writer.finish(info(end as f64 / SCALE as f64), None, None)?;
    Ok(Remuxed { negative })
}
