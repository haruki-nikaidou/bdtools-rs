//! Codecs whose packets are stored as they are or nearly so.

use super::{AsIs, AvPacket, Codec, Output, Packetizer, PacketizerOptions, boxed, entry, invalid};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;

pub(super) fn video(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
    codec_id: &str,
    private: Vec<u8>,
) -> Result<Box<dyn Packetizer>, Error> {
    with_private(info, entry::video(info, opts, codec_id), private)
}

/// A track whose frames are the packets. An empty `private` is left out.
pub(super) fn with_private(
    info: &AvStreamInfo,
    entry: Element,
    private: Vec<u8>,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::new(info, entry);
    if !private.is_empty() {
        out.set_private(private);
    }
    boxed(out, AsIs)
}

/// Audio whose frames have all that a decoder needs. `patch` changes each frame.
pub(super) fn audio(
    info: &AvStreamInfo,
    codec_id: &str,
    patch: Option<fn(&mut [u8])>,
) -> Result<Box<dyn Packetizer>, Error> {
    let out = Output::new(info, entry::audio(info, codec_id));
    match patch {
        Some(patch) => boxed(out, Patched { patch }),
        None => boxed(out, AsIs),
    }
}

struct Patched {
    patch: fn(&mut [u8]),
}

impl Codec for Patched {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        (self.patch)(&mut packet.data);
        out.push(packet);
        Ok(())
    }
}

/// `bits` is the size of a stored sample, which can be more than the bits that are used.
pub(super) fn pcm(
    info: &AvStreamInfo,
    codec_id: &str,
    bits: u64,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut entry = entry::audio(info, codec_id);
    let depth = Element::uint(ids::BIT_DEPTH, bits);
    entry::set_in(&mut entry, ids::AUDIO, depth);
    boxed(Output::new(info, entry), AsIs)
}

pub(super) fn alac(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    // The extradata is an MP4 box: size, type, version and flags, then the configuration.
    let private = match info.extradata.get(12..) {
        Some(config) if config.len() >= 24 => config.to_vec(),
        _ => return Err(invalid("ALAC extradata")),
    };
    with_private(info, entry::audio(info, "A_ALAC"), private)
}

/// The CodecPrivate is the FourCC of the profile.
pub(super) fn prores(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::new(info, entry::video(info, opts, "V_PRORES"));
    out.set_private(info.codec_tag.to_le_bytes().to_vec());
    boxed(out, ProRes)
}

struct ProRes;

impl Codec for ProRes {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        // Matroska leaves out the header of the frame, its size and `icpf`.
        const HEADER_LEN: usize = 8;
        if packet.data.get(4..HEADER_LEN) != Some(b"icpf") {
            return Err(invalid("ProRes frame"));
        }
        packet.data.drain(..HEADER_LEN);
        out.push(packet);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{audio_info, packet, video_info};
    use ffmpeg_next::codec::Id;

    #[test]
    fn alac_has_the_configuration_without_the_box() {
        let mut info = audio_info(Id::ALAC);
        let config = [7; 24];
        info.extradata = [&[0, 0, 0, 36][..], b"alac", &[0; 4], &config].concat();
        let entry = alac(&info).unwrap().entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(&config[..]));
        info.extradata.pop();
        assert!(alac(&info).is_err());
    }

    #[test]
    fn prores_frames_lose_their_header() {
        let mut info = video_info(Id::PRORES);
        info.codec_tag = u32::from_le_bytes(*b"apch");
        let mut packetizer = prores(&info, &PacketizerOptions::default()).unwrap();
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::codec_private(&entry), Some(&b"apch"[..]));
        packetizer.push(packet(*b"\0\0\0\x0Bicpfabc", 0)).unwrap();
        assert_eq!(packetizer.pop().unwrap().1.data, b"abc");
        assert!(packetizer.push(packet(*b"abc", 0)).is_err());
    }

    #[test]
    fn pcm_states_the_stored_bits() {
        let mut info = audio_info(Id::PCM_S24LE);
        info.bits_per_raw_sample = 20;
        let entry = pcm(&info, "A_PCM/INT/LIT", 24).unwrap().entry().unwrap();
        assert_eq!(track::bit_depth(&entry), Some(24));
        assert_eq!(track::codec_private(&entry), None);
    }

    #[test]
    fn frames_can_be_patched() {
        let info = audio_info(Id::AC3);
        let mut packetizer = audio(&info, "A_AC3", Some(|data| data[0] += 1)).unwrap();
        packetizer.push(packet([1, 2], 0)).unwrap();
        assert_eq!(packetizer.pop().unwrap().1.data, [2, 2]);
    }
}
