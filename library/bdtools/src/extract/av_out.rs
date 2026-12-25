//! Extracts tracks through libavformat: its Matroska demuxer reads the packets, and one muxer per
//! track writes them unchanged.

use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use encoding_rs::{Encoder, EncoderResult, Encoding};
use ffmpeg_next::codec::packet::side_data;
use ffmpeg_next::format::context::{Input, Output, StreamIo};
use ffmpeg_next::{Dictionary, Packet, Rational, Rescale as _, codec, format, media};

use super::create_file;
use crate::av::ffi;
use crate::av::io::{AvInput, open};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::report::Reporter;

/// A muxer of libavformat with the options it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Muxer {
    name: &'static str,
    options: &'static [(&'static str, &'static str)],
}

impl Muxer {
    const fn new(name: &'static str) -> Self {
        Self { name, options: &[] }
    }

    fn writes_text(self) -> bool {
        matches!(self.name, "srt" | "ass" | "webvtt")
    }
}

/// A track to extract.
pub(super) struct AvTrack<'a> {
    pub tid: u64,
    /// The index of the libavformat stream.
    pub stream: usize,
    pub path: &'a Path,
    pub muxer: Muxer,
}

/// The muxer for the usual file format of a codec.
pub(super) fn muxer_for(codec_id: &str, path: &Path) -> Option<Muxer> {
    let name = match codec_id {
        "V_MPEG4/ISO/AVC" => "h264",
        "V_MPEGH/ISO/HEVC" => "hevc",
        "V_MPEGI/ISO/VVC" => "vvc",
        "V_MPEG1" => "mpeg1video",
        "V_MPEG2" => "mpeg2video",
        "V_VP8" | "V_VP9" | "V_AV1" => "ivf",
        "V_THEORA" | "A_VORBIS" | "A_OPUS" => "ogg",
        "V_MS/VFW/FOURCC" => "avi",
        "A_AC3" => "ac3",
        "A_EAC3" => "eac3",
        "A_DTS" => "dts",
        "A_TRUEHD" => "truehd",
        "A_MLP" => "mlp",
        "A_MPEG/L2" => "mp2",
        "A_MPEG/L3" => {
            return Some(Muxer {
                name: "mp3",
                options: &[("id3v2_version", "0"), ("write_xing", "0")],
            });
        }
        "A_FLAC" => "flac",
        "A_TTA1" => "tta",
        "A_WAVPACK4" => "wv",
        "A_ALAC" => "caf",
        "A_PCM/INT/LIT" | "A_PCM/INT/BIG" | "A_PCM/FLOAT/IEEE" => {
            let is_w64 = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("w64"));
            if is_w64 { "w64" } else { "wav" }
        }
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => "srt",
        "S_TEXT/ASS" | "S_TEXT/SSA" | "S_ASS" | "S_SSA" => "ass",
        "S_TEXT/WEBVTT" => "webvtt",
        "S_HDMV/PGS" => "sup",
        _ if codec_id.starts_with("A_AAC") => "adts",
        _ if codec_id.starts_with("D_WEBVTT/") => "webvtt",
        _ => return None,
    };
    Some(Muxer::new(name))
}

/// Copies the packets of all given tracks in one pass. When the source is damaged, the files are
/// finished with what was read, and the error is returned.
pub(super) fn copy(
    src: &Path,
    tracks: &[AvTrack<'_>],
    charset: Option<&'static Encoding>,
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let mut input = open(AvInput::Path(src.to_owned()), None, &[])?;
    let streams = input.streams().count();
    for stream in 0..streams {
        ffi::set_discard(&mut input, stream, true);
    }
    // The position in `writers` for every stream.
    let mut writer_of = vec![None; streams];
    let mut writers = Vec::with_capacity(tracks.len());
    for track in tracks {
        let slot = writer_of
            .get_mut(track.stream)
            .ok_or_else(|| Error::Matroska(format!("FFmpeg does not find track {}", track.tid)))?;
        *slot = Some(writers.len());
        ffi::set_discard(&mut input, track.stream, false);
        writers.push(TrackWriter::create(&input, track, charset).map_err(|err| track.error(err))?);
    }

    let read = copy_packets(&mut input, &writer_of, &mut writers, tracks, reporter);
    for (track, mut writer) in tracks.iter().zip(writers) {
        writer
            .output
            .write_trailer()
            .map_err(|err| track.error(err.into()))?;
        if writer.lost_characters.load(Ordering::Relaxed) {
            reporter.warn(&format!(
                "track {}: some characters do not exist in the character set and became '?'",
                track.tid
            ));
        }
    }
    read
}

impl AvTrack<'_> {
    fn error(&self, err: Error) -> Error {
        match err {
            Error::Av(msg) => Error::Av(format!("track {}: {msg}", self.tid)),
            other => other,
        }
    }
}

fn copy_packets(
    input: &mut Input,
    writer_of: &[Option<usize>],
    writers: &mut [TrackWriter],
    tracks: &[AvTrack<'_>],
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let size = ffi::io_size(input);
    let mut is_damaged = false;
    loop {
        let mut packet = Packet::empty();
        match packet.read(input) {
            Ok(()) => {}
            Err(ffmpeg_next::Error::Eof) => break,
            // The demuxer goes on behind the damage.
            Err(ffmpeg_next::Error::InvalidData) => {
                is_damaged = true;
                continue;
            }
            Err(err) => return Err(err.into()),
        }
        // Packets that were read while probing come in spite of the discard setting.
        if let Some(Some(index)) = writer_of.get(packet.stream()).copied() {
            writers[index]
                .write(packet)
                .map_err(|err| tracks[index].error(err))?;
        }
        reporter.progress(ffi::io_position(input), size);
    }
    reporter.progress(size, size);
    if is_damaged {
        reporter.warn("the source is damaged; parts of it were skipped");
    }
    Ok(())
}

/// The output file of one track.
struct TrackWriter {
    output: Output,
    /// The time bases of the input stream and the output stream.
    time_bases: (Rational, Rational),
    timing: Timing,
    exact_duration: Option<ExactDuration>,
    last_dts: Option<i64>,
    /// The bytes per sample to reverse.
    swapped_sample: Option<usize>,
    /// Set when a character could not be converted.
    lost_characters: Arc<AtomicBool>,
}

impl TrackWriter {
    fn create(
        input: &Input,
        track: &AvTrack<'_>,
        charset: Option<&'static Encoding>,
    ) -> Result<Self, Error> {
        let stream = input
            .stream(track.stream)
            .expect("the caller checked the number of streams");
        let lost_characters = Arc::new(AtomicBool::new(false));
        let file = create_file(track.path)?;
        let io = match charset {
            Some(charset) if track.muxer.writes_text() => StreamIo::from_write(CharsetWriter {
                out: file,
                encoder: charset.new_encoder(),
                pending: Vec::new(),
                lost_characters: Arc::clone(&lost_characters),
            })?,
            _ => StreamIo::from_write_seek(file)?,
        };
        let mut output = format::output_to_stream(io, None, Some(track.muxer.name))?;

        let mut parameters = stream.parameters().clone();
        let little_endian = little_endian(parameters.id());
        if let Some((id, _)) = little_endian {
            parameters.set_id(id);
        }
        let medium = parameters.medium();
        let mut target = output.add_stream(codec::Id::None)?;
        target.set_parameters(parameters);
        target.set_avg_frame_rate(stream.avg_frame_rate());
        target.set_time_base(stream.time_base());
        if track.muxer.name == "avi" {
            // The codec tag came from an AVI header in the first place. AVI has a fixed frame
            // rate, and frames missing on its raster become empty chunks.
            let rate = stream.avg_frame_rate();
            if rate.numerator() > 0 && rate.denominator() > 0 {
                target.set_time_base(rate.invert());
            }
        } else {
            ffi::reset_codec_tag(&mut target);
        }

        let flags = output.format().flags();
        let timing = match medium {
            media::Type::Subtitle => Timing::Ascending,
            media::Type::Video if flags.contains(format::Flags::NO_TIMESTAMPS) => Timing::Ignored,
            _ => Timing::StrictlyAscending,
        };
        let mut options = Dictionary::new();
        for (key, value) in track.muxer.options {
            options.set(key, value);
        }
        output.write_header_with(options)?;
        let time_base = output
            .stream(0)
            .expect("the stream was just added")
            .time_base();
        Ok(Self {
            output,
            time_bases: (stream.time_base(), time_base),
            timing,
            exact_duration: ExactDuration::of(&ffi::stream_info(&stream)),
            last_dts: None,
            swapped_sample: little_endian.map(|(_, size)| size),
            lost_characters,
        })
    }

    fn write(&mut self, mut packet: Packet) -> Result<(), Error> {
        // The muxers refuse packets without data, which hold nothing to extract.
        if packet.size() == 0 {
            return Ok(());
        }
        if let (Some(size), Some(data)) = (self.swapped_sample, packet.data_mut()) {
            for sample in data.chunks_exact_mut(size) {
                sample.reverse();
            }
        }
        packet.rescale_ts(self.time_bases.0, self.time_bases.1);
        if let Some(exact) = &mut self.exact_duration {
            let tick = 1.max(1.rescale(self.time_bases.0, self.time_bases.1));
            packet.set_duration(exact.of_packet(&packet, tick));
        }
        self.fix_timestamps(&mut packet);
        packet.set_stream(0);
        packet.set_position(-1);
        packet.write(&mut self.output)?;
        Ok(())
    }

    /// Makes the timestamps acceptable for the muxer.
    fn fix_timestamps(&mut self, packet: &mut Packet) {
        let min = self.last_dts.map(|last| match self.timing {
            Timing::Ascending => last,
            Timing::Ignored | Timing::StrictlyAscending => last + 1,
        });
        if self.timing == Timing::Ignored {
            // libavformat checks them nevertheless, and the demuxer cannot always tell them.
            let time = min.or(Some(0));
            packet.set_dts(time);
            packet.set_pts(time);
        } else if let (Some(dts), Some(min)) = (packet.dts(), min)
            && dts < min
        {
            // Matroska rounds timestamps, so short frames may share one.
            packet.set_dts(Some(min));
            packet.set_pts(packet.pts().map(|pts| pts.max(min)));
        }
        self.last_dts = packet.dts().or(self.last_dts);
    }
}

/// What a muxer wants from the decoding times of the packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Timing {
    /// Nothing; the file is a video stream without timestamps.
    Ignored,
    Ascending,
    StrictlyAscending,
}

/// How to get back the length of the packets in samples. Some formats store it, and Matroska only
/// has it in rounded form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExactDuration {
    /// The packets tell it, apart from the samples to leave out at the end.
    Opus,
    /// Every packet has `packet` samples, but the last one has what is `left` of the whole.
    Tta { packet: i64, left: i64 },
}

impl ExactDuration {
    fn of(info: &AvStreamInfo) -> Option<Self> {
        match info.codec {
            codec::Id::OPUS => Some(Self::Opus),
            codec::Id::TTA => {
                // The TTA1 header with the number of samples, which the demuxer makes from the
                // duration of the file.
                let total = info.extradata.get(14..18)?.try_into().ok()?;
                Some(Self::Tta {
                    packet: i64::from(info.sample_rate) * 256 / 245,
                    left: u32::from_le_bytes(total).into(),
                })
            }
            _ => None,
        }
    }

    /// `tick` is the precision of the known duration, in samples like the result.
    fn of_packet(&mut self, packet: &Packet, tick: i64) -> i64 {
        let known = packet.duration();
        match self {
            Self::Opus => {
                let samples = packet.data().and_then(opus_samples);
                samples.map_or(known, i64::from) - discard_padding(packet)
            }
            Self::Tta { packet, left } => {
                let samples = if (known - *packet).abs() <= tick {
                    *packet
                } else {
                    (*left).clamp(0, *packet)
                };
                *left -= samples;
                samples
            }
        }
        .max(0)
    }
}

/// The number of samples to leave out at the end of the packet.
fn discard_padding(packet: &Packet) -> i64 {
    packet
        .side_data()
        .find(|data| data.kind() == side_data::Type::SkipSamples)
        .and_then(|data| data.data().get(4..8)?.try_into().ok())
        .map_or(0, u32::from_le_bytes)
        .into()
}

/// The number of samples at 48 kHz in an Opus packet (RFC 6716, section 3.1).
fn opus_samples(packet: &[u8]) -> Option<u32> {
    let &toc = packet.first()?;
    let config = u32::from(toc >> 3);
    let samples = match config {
        // SILK: 10, 20, 40, 60 ms
        0..12 => [480, 960, 1920, 2880][config as usize % 4],
        // Hybrid: 10, 20 ms
        12..16 => 480 << (config % 2),
        // CELT: 2.5, 5, 10, 20 ms
        _ => 120 << (config % 4),
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(packet.get(1)? & 0x3F),
    };
    Some(samples * frames)
}

/// The little-endian form of a big-endian PCM codec with its bytes per sample.
fn little_endian(id: codec::Id) -> Option<(codec::Id, usize)> {
    match id {
        codec::Id::PCM_S16BE => Some((codec::Id::PCM_S16LE, 2)),
        codec::Id::PCM_S24BE => Some((codec::Id::PCM_S24LE, 3)),
        codec::Id::PCM_S32BE => Some((codec::Id::PCM_S32LE, 4)),
        _ => None,
    }
}

/// Converts UTF-8 to another character set.
struct CharsetWriter<W> {
    out: W,
    encoder: Encoder,
    /// The start of a character whose other bytes were not written yet.
    pending: Vec<u8>,
    lost_characters: Arc<AtomicBool>,
}

impl<W: Write> Write for CharsetWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buf);
        let pending = std::mem::take(&mut self.pending);
        let mut encoded = Vec::with_capacity(pending.len());
        let mut chunks = pending.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            self.encode(chunk.valid(), &mut encoded);
            let invalid = chunk.invalid();
            if chunks.peek().is_none() && is_incomplete(invalid) {
                self.pending = invalid.to_vec();
            } else if !invalid.is_empty() {
                self.replace_character(&mut encoded);
            }
        }
        self.out.write_all(&encoded)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl<W> CharsetWriter<W> {
    fn encode(&mut self, mut text: &str, encoded: &mut Vec<u8>) {
        while !text.is_empty() {
            encoded.reserve(
                self.encoder
                    .max_buffer_length_from_utf8_without_replacement(text.len())
                    .unwrap_or(text.len()),
            );
            let (result, read) = self
                .encoder
                .encode_from_utf8_to_vec_without_replacement(text, encoded, false);
            text = &text[read..];
            if let EncoderResult::Unmappable(_) = result {
                self.replace_character(encoded);
            }
        }
    }

    fn replace_character(&mut self, encoded: &mut Vec<u8>) {
        self.lost_characters.store(true, Ordering::Relaxed);
        encoded.push(b'?');
    }
}

/// Whether the bytes can be the start of a character.
fn is_incomplete(bytes: &[u8]) -> bool {
    !bytes.is_empty() && str::from_utf8(bytes).is_err_and(|err| err.error_len().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(charset: &str, chunks: &[&[u8]]) -> (Vec<u8>, bool) {
        let mut writer = CharsetWriter {
            out: Vec::new(),
            encoder: crate::text::encoding_of(charset).unwrap().new_encoder(),
            pending: Vec::new(),
            lost_characters: Arc::new(AtomicBool::new(false)),
        };
        for chunk in chunks {
            writer.write_all(chunk).unwrap();
        }
        let lost = writer.lost_characters.load(Ordering::Relaxed);
        (writer.out, lost)
    }

    #[test]
    fn characters_may_be_split_between_writes() {
        let text = "Grüße 空".as_bytes();
        let single: Vec<&[u8]> = text.chunks(1).collect();
        let expected = encoding_rs::GB18030.encode("Grüße 空").0.into_owned();
        assert_eq!(converted("gb18030", &single), (expected.clone(), false));
        assert_eq!(converted("gb18030", &[text]), (expected, false));
    }

    #[test]
    fn characters_that_do_not_exist_are_replaced() {
        let text = "é空é".as_bytes();
        assert_eq!(
            converted("iso-8859-1", &[text]),
            (b"\xE9?\xE9".to_vec(), true)
        );
        assert_eq!(
            converted("iso-8859-1", &[b"a\xFFb"]),
            (b"a?b".to_vec(), true)
        );
    }

    #[test]
    fn opus_packets_tell_their_length() {
        let samples = |packet: &[u8]| opus_samples(packet);
        // CELT 20 ms, one frame
        assert_eq!(samples(&[31 << 3]), Some(960));
        // CELT 2.5 ms, two frames
        assert_eq!(samples(&[16 << 3 | 1]), Some(240));
        // SILK 60 ms, two frames
        assert_eq!(samples(&[3 << 3 | 2]), Some(5760));
        // hybrid 10 ms, three frames
        assert_eq!(samples(&[12 << 3 | 3, 0x83]), Some(1440));
        assert_eq!(samples(&[3]), None);
        assert_eq!(samples(&[]), None);
    }

    #[test]
    fn pcm_goes_to_the_container_the_name_asks_for() {
        let name = |path| muxer_for("A_PCM/INT/BIG", Path::new(path)).unwrap().name;
        assert_eq!(name("a.W64"), "w64");
        assert_eq!(name("a.wav"), "wav");
        assert_eq!(
            muxer_for("A_AAC/MPEG4/LC", Path::new("a")).unwrap().name,
            "adts"
        );
        assert_eq!(muxer_for("V_PRORES", Path::new("a")), None);
    }
}
