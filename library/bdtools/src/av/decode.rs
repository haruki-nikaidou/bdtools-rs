//! Decoding of video and audio.

use ffmpeg_next::codec::{self, Id, decoder};
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{Error as AvError, Frame, Packet, frame};

use super::ffi;
use super::stream_info::AvStreamInfo;
use crate::error::Error;

/// A decoder: packets go in with [`send`](Self::send), frames come out of
/// [`receive`](Self::receive).
///
/// Damaged packets are skipped, as every player does, and counted.
pub struct Decoder {
    decoder: decoder::Opened,
    damaged: u64,
}

impl Decoder {
    /// Opens the default decoder for a stream whose packets have times in `time_base`. With 0
    /// threads libavcodec chooses their number.
    pub fn new(
        parameters: codec::Parameters,
        time_base: (i32, i32),
        threads: u32,
    ) -> Result<Self, Error> {
        let id = parameters.id();
        let codec = decoder::find(id).ok_or_else(|| {
            Error::Unsupported(format!("no decoder for {}", ffi::codec_long_name(id)))
        })?;
        let mut context = codec::Context::from_parameters(parameters)?;
        ffi::set_threads(&mut context, threads);
        let mut decoder = context.decoder();
        // Needed to cut the samples that a container marks as not to be played.
        decoder.set_packet_time_base(time_base);
        Ok(Self {
            decoder: decoder.open_as(codec)?,
            damaged: 0,
        })
    }

    /// Gives the decoder a packet, or `None` at the end of the stream. After each call,
    /// [`receive`](Self::receive) must be called until it returns `None`.
    pub fn send(&mut self, packet: Option<&Packet>) -> Result<(), Error> {
        let result = match packet {
            Some(packet) => self.decoder.send_packet(packet),
            None => self.decoder.send_eof(),
        };
        match result {
            Ok(()) => Ok(()),
            Err(err @ AvError::Eof) => Err(err.into()),
            Err(_) => {
                self.damaged += 1;
                Ok(())
            }
        }
    }

    /// The next frame; `None` when the decoder needs another packet or has delivered everything.
    pub fn receive(&mut self) -> Result<Option<Frame>, Error> {
        loop {
            let mut frame = ffi::empty_frame();
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => return Ok(Some(frame)),
                Err(AvError::Eof) => return Ok(None),
                Err(AvError::Other { errno }) if errno == ffmpeg_next::error::EAGAIN => {
                    return Ok(None);
                }
                // The packet is used up. Decoders have many codes for data they cannot read.
                Err(_) => self.damaged += 1,
            }
        }
    }

    /// Forgets what was sent, after a jump in the input.
    pub fn reset(&mut self) {
        self.decoder.flush();
    }

    /// How many errors in the stream were skipped.
    pub fn damaged(&self) -> u64 {
        self.damaged
    }
}

/// Turns a stream of uncompressed audio in an unusual form into one that every container can
/// store: packed little-endian samples of 16, 24 or 32 bits.
pub struct PcmDecoder {
    decoder: Decoder,
    /// Only for decoders that do not already give packed samples of the wanted size.
    resampler: Option<resampling::Context>,
    form: Form,
    time_base: (i32, i32),
    /// The end of the previous packet in units of the time base.
    next: Option<i64>,
}

/// The form of the stored samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    S16,
    S24,
    S32,
}

impl Form {
    /// The smallest one that keeps all bits.
    fn for_bits(bits: i32) -> Self {
        match bits {
            1..=16 => Self::S16,
            17..=24 => Self::S24,
            _ => Self::S32,
        }
    }

    fn codec(self) -> Id {
        match self {
            Self::S16 => Id::PCM_S16LE,
            Self::S24 => Id::PCM_S24LE,
            Self::S32 => Id::PCM_S32LE,
        }
    }

    /// The form in which the samples come from the decoder or the resampler. There is none with
    /// 24 bits; the 8 lowest bits of 32 are not used then.
    fn decoded(self) -> Sample {
        match self {
            Self::S16 => Sample::I16(Type::Packed),
            Self::S24 | Self::S32 => Sample::I32(Type::Packed),
        }
    }

    /// Appends samples that are in the order of the machine.
    fn store(self, decoded: &[u8], out: &mut Vec<u8>) {
        match self {
            Self::S16 => {
                let (samples, _) = decoded.as_chunks();
                out.extend(
                    samples
                        .iter()
                        .flat_map(|&sample| i16::from_ne_bytes(sample).to_le_bytes()),
                );
            }
            Self::S24 | Self::S32 => {
                let unused = usize::from(self == Self::S24);
                let (samples, _) = decoded.as_chunks();
                for &sample in samples {
                    out.extend_from_slice(&i32::from_ne_bytes(sample).to_le_bytes()[unused..]);
                }
            }
        }
    }
}

impl PcmDecoder {
    /// Opens the decoder and describes the stream it makes.
    pub fn new(
        parameters: codec::Parameters,
        info: &AvStreamInfo,
    ) -> Result<(Self, AvStreamInfo), Error> {
        let decoder = Decoder::new(parameters, info.time_base, 1)?;
        let bits = match info.bits_per_raw_sample {
            bits @ 1.. => bits,
            _ => info.bits_per_coded_sample,
        };
        let form = Form::for_bits(bits);
        let bytes = match form {
            Form::S16 => 2,
            Form::S24 => 3,
            Form::S32 => 4,
        };
        let decoded = AvStreamInfo {
            codec: form.codec(),
            codec_tag: 0,
            extradata: Vec::new(),
            format: ffmpeg_next::ffi::AVSampleFormat::from(form.decoded()) as i32,
            bits_per_raw_sample: bits,
            bits_per_coded_sample: bytes * 8,
            bit_rate: i64::from(bytes) * 8 * i64::from(info.channels) * i64::from(info.sample_rate),
            block_align: bytes as u32 * info.channels,
            frame_size: 0,
            side_data: Vec::new(),
            ..info.clone()
        };
        let decoder = Self {
            decoder,
            resampler: None,
            form,
            time_base: info.time_base,
            next: None,
        };
        Ok((decoder, decoded))
    }

    /// Decodes a packet, or with `None` what is left at the end, and hands the new packets to
    /// `out`.
    pub fn decode(
        &mut self,
        packet: Option<&Packet>,
        mut out: impl FnMut(Packet),
    ) -> Result<(), Error> {
        self.decoder.send(packet)?;
        while let Some(frame) = self.decoder.receive()? {
            let packet = self.packet(&frame.into())?;
            out(packet);
        }
        Ok(())
    }

    /// How many errors in the stream were skipped.
    pub fn damaged(&self) -> u64 {
        self.decoder.damaged()
    }

    /// Forgets what was decoded, after a jump in the input.
    pub fn reset(&mut self) {
        self.decoder.reset();
        self.next = None;
    }

    fn packet(&mut self, frame: &frame::Audio) -> Result<Packet, Error> {
        let wanted = self.form.decoded();
        let mut converted = frame::Audio::empty();
        let samples = if frame.format() == wanted {
            frame
        } else {
            if self.resampler.is_none() {
                let layout = frame.channel_layout();
                let rate = frame.rate();
                let input = (frame.format(), layout, rate);
                let resampler =
                    resampling::Context::get(input.0, input.1, input.2, wanted, layout, rate)?;
                self.resampler = Some(resampler);
            }
            if let Some(resampler) = &mut self.resampler {
                resampler.run(frame, &mut converted)?;
            }
            &converted
        };
        // The buffer of a frame can be longer than its samples.
        let len = samples.samples() * usize::from(samples.channels()) * wanted.bytes();
        let mut data = Vec::with_capacity(len);
        self.form.store(&samples.data(0)[..len], &mut data);

        let mut packet = Packet::copy(&data);
        let duration = self.duration(samples.samples(), samples.rate());
        let pts = frame.timestamp().or(self.next);
        self.next = pts.map(|pts| pts + duration);
        packet.set_pts(pts);
        packet.set_dts(pts);
        packet.set_duration(duration);
        packet.set_flags(codec::packet::Flags::KEY);
        Ok(packet)
    }

    /// The time of a number of samples, rounded to the time base.
    fn duration(&self, samples: usize, rate: u32) -> i64 {
        let (num, den) = self.time_base;
        let unit = i128::from(num) * i128::from(rate);
        if unit <= 0 {
            return 0;
        }
        let duration = (samples as i128 * i128::from(den) + unit / 2) / unit;
        i64::try_from(duration).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_stored_with_the_low_byte_first() {
        let stored = |form: Form, decoded: &[u8]| {
            let mut out = Vec::new();
            form.store(decoded, &mut out);
            out
        };
        let decoded = [0x0102_i16, -2].map(i16::to_ne_bytes).concat();
        assert_eq!(stored(Form::S16, &decoded), [2, 1, 0xFE, 0xFF]);
        let decoded = [0x0102_0300_i32, -0x100].map(i32::to_ne_bytes).concat();
        assert_eq!(
            stored(Form::S24, &decoded),
            [3, 2, 1, 0xFF, 0xFF, 0xFF],
            "the lowest byte is not used"
        );
        assert_eq!(
            stored(Form::S32, &decoded),
            [0, 3, 2, 1, 0, 0xFF, 0xFF, 0xFF]
        );
    }

    #[test]
    fn the_form_keeps_all_bits() {
        let codecs = [8, 16, 20, 24, 32].map(|bits| Form::for_bits(bits).codec());
        let expected = [
            Id::PCM_S16LE,
            Id::PCM_S16LE,
            Id::PCM_S24LE,
            Id::PCM_S24LE,
            Id::PCM_S32LE,
        ];
        assert_eq!(codecs, expected);
    }
}
