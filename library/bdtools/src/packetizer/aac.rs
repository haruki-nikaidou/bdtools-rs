//! AAC.

use super::nal::BitReader;
use super::{
    AvPacket, Codec, Output, Packetizer, PacketizerOptions, SideData, boxed, entry, invalid,
};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;

pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::incomplete(info, entry::audio(info, "A_AAC"));
    let codec = Aac {
        is_sbr: opts.aac_is_sbr,
        decoded_rate: info.sample_rate,
    };
    if !info.extradata.is_empty() {
        codec.use_config(&info.extradata, &mut out)?;
    }
    boxed(out, codec)
}

struct Aac {
    is_sbr: Option<bool>,
    /// The sample rate that libavformat has found, which is the one after decoding.
    decoded_rate: u32,
}

impl Codec for Aac {
    fn push(&mut self, packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        // The filter `aac_adtstoasc` finds the configuration in the first packet.
        if !out.ready
            && let Some(config) = packet.side_data(SideData::NewExtraData)
        {
            self.use_config(config, out)?;
        }
        out.push(packet);
        Ok(())
    }
}

impl Aac {
    /// Completes the entry with an `AudioSpecificConfig`.
    fn use_config(&self, data: &[u8], out: &mut Output) -> Result<(), Error> {
        let config = Config::read(data).ok_or_else(|| invalid("AAC configuration"))?;
        // Not every stream says that it has SBR.
        let is_sbr = self.is_sbr.unwrap_or(
            config
                .sbr_rate
                .is_some_and(|rate| rate != config.sample_rate)
                || self.decoded_rate == 2 * config.sample_rate,
        );
        let rate = f64::from(config.sample_rate);
        let element = Element::float(ids::SAMPLING_FREQUENCY, rate);
        entry::set_in(&mut out.entry, ids::AUDIO, element);
        if is_sbr {
            let element = Element::float(ids::OUTPUT_SAMPLING_FREQUENCY, 2.0 * rate);
            entry::set_in(&mut out.entry, ids::AUDIO, element);
        }
        out.set_private(data.to_vec());
        out.ready = true;
        Ok(())
    }
}

/// The part of an `AudioSpecificConfig` (ISO/IEC 14496-3) about sample rates.
#[derive(Debug, PartialEq, Eq)]
struct Config {
    sample_rate: u32,
    /// The rate after spectral band replication, if the configuration mentions that.
    sbr_rate: Option<u32>,
}

impl Config {
    fn read(data: &[u8]) -> Option<Self> {
        const SBR: u8 = 5;
        const PARAMETRIC_STEREO: u8 = 29;
        let mut reader = BitReader::new(data);
        let object_type = read_object_type(&mut reader)?;
        let sample_rate = read_sample_rate(&mut reader)?;
        reader.skip(4)?; // channelConfiguration
        let sbr_rate = if matches!(object_type, SBR | PARAMETRIC_STEREO) {
            Some(read_sample_rate(&mut reader)?)
        } else {
            find_sync_extension(reader)
        };
        Some(Self {
            sample_rate,
            sbr_rate,
        })
    }
}

fn read_object_type(reader: &mut BitReader<'_>) -> Option<u8> {
    match reader.byte(5)? {
        31 => Some(32 + reader.byte(6)?),
        object_type => Some(object_type),
    }
}

fn read_sample_rate(reader: &mut BitReader<'_>) -> Option<u32> {
    const RATES: [u32; 13] = [
        96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
    ];
    let rate = match reader.byte(4)? {
        15 => u32::try_from(reader.bits(24)?).ok()?,
        index => *RATES.get(usize::from(index))?,
    };
    (rate > 0).then_some(rate)
}

/// The SBR rate from the backward compatible extension, which may follow the configuration and
/// starts with 0x2B7. Like FFmpeg, this looks at every position.
fn find_sync_extension(mut reader: BitReader<'_>) -> Option<u32> {
    loop {
        let mut extension = reader.clone();
        if extension.bits(11)? == 0x2B7 {
            let is_sbr = read_object_type(&mut extension)? == 5 && extension.flag()?;
            return if is_sbr {
                read_sample_rate(&mut extension)
            } else {
                None
            };
        }
        reader.skip(1)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{audio_info, packet};
    use ffmpeg_next::codec::Id;

    /// LC, 24 kHz, stereo.
    const LC_24: [u8; 2] = [0x13, 0x10];

    fn rates(config: &[u8], decoded_rate: u32, is_sbr: Option<bool>) -> (f64, Option<f64>) {
        let mut info = audio_info(Id::AAC);
        info.sample_rate = decoded_rate;
        info.extradata = config.to_vec();
        let opts = PacketizerOptions {
            aac_is_sbr: is_sbr,
            ..PacketizerOptions::default()
        };
        let entry = create(&info, &opts).unwrap().entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(config));
        let audio = entry.find(ids::AUDIO).unwrap();
        (
            audio.float_of(ids::SAMPLING_FREQUENCY).unwrap(),
            audio.float_of(ids::OUTPUT_SAMPLING_FREQUENCY),
        )
    }

    #[test]
    fn the_configuration_tells_the_rates() {
        let read = |data: &[u8]| Config::read(data).map(|c| (c.sample_rate, c.sbr_rate));
        assert_eq!(read(&LC_24), Some((24000, None)));
        // From ffmpeg: LC, 48 kHz, stereo, and an extension that says "no SBR".
        assert_eq!(read(&[0x11, 0x90, 0x56, 0xE5, 0]), Some((48000, None)));
        // The same with SBR from 24 to 48 kHz.
        assert_eq!(
            read(&[0x13, 0x10, 0x56, 0xE5, 0x98]),
            Some((24000, Some(48000)))
        );
        // Object type 5 with 24 kHz, stereo, extended to 48 kHz, LC.
        assert_eq!(
            read(&[0b0010_1011, 0b0001_0001, 0b1000_1000]),
            Some((24000, Some(48000)))
        );
        // An explicit rate.
        assert_eq!(
            read(&[
                0b0001_0111,
                0b1000_0000,
                0b0101_1101,
                0b1011_0000,
                0b0001_0000
            ]),
            Some((47_968, None))
        );
        assert_eq!(read(&[0x16, 0x90]), None);
        assert_eq!(read(&[0x13]), None);
    }

    #[test]
    fn sbr_doubles_the_output_rate() {
        assert_eq!(rates(&LC_24, 24000, None), (24000.0, None));
        // Only the decoder noticed it.
        assert_eq!(rates(&LC_24, 48000, None), (24000.0, Some(48000.0)));
        assert_eq!(rates(&LC_24, 48000, Some(false)), (24000.0, None));
        assert_eq!(rates(&LC_24, 24000, Some(true)), (24000.0, Some(48000.0)));
        let explicit = [0x13, 0x10, 0x56, 0xE5, 0x98];
        assert_eq!(rates(&explicit, 24000, None), (24000.0, Some(48000.0)));
    }

    #[test]
    fn the_configuration_may_come_with_the_first_packet() {
        let info = audio_info(Id::AAC);
        let mut packetizer = create(&info, &PacketizerOptions::default()).unwrap();
        assert_eq!(packetizer.entry(), None);
        let mut first = packet([1, 2, 3], 0);
        first.side_data = vec![(SideData::NewExtraData, vec![0x11, 0x90])];
        packetizer.push(first).unwrap();
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(&[0x11, 0x90][..]));
        assert_eq!(packetizer.pop().unwrap().1.data, [1, 2, 3]);
    }
}
