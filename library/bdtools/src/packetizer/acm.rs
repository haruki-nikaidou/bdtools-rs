//! Audio that is stored like in WAVE files, with a `WAVEFORMATEX`. Written like
//! `ff_put_wav_header` of FFmpeg (`libavformat/riffenc.c`, LGPL-2.1-or-later).

use ffmpeg_next::codec::Id;

use super::{Packetizer, entry, passthrough, unsupported};
use crate::av::stream_info::AvStreamInfo;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;

pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let tag = wave_tag(info.codec).ok_or_else(|| unsupported(info))?;
    let format = wave_format(info, tag).ok_or_else(|| unsupported(info))?;
    let mut entry = entry::audio(info, "A_MS/ACM");
    if let Ok(bits @ 1..) = u64::try_from(info.bits_per_coded_sample) {
        entry::set_in(&mut entry, ids::AUDIO, Element::uint(ids::BIT_DEPTH, bits));
    }
    passthrough::with_private(info, entry, format)
}

/// The format tag of a codec without a mapping of its own. The tag that libavformat gives for a
/// stream is of no use: in other containers than WAVE and AVI it means something else.
fn wave_tag(codec: Id) -> Option<u16> {
    let tag = match codec {
        Id::ADPCM_MS => 0x0002,
        Id::PCM_ALAW => 0x0006,
        Id::PCM_MULAW => 0x0007,
        Id::WMAVOICE => 0x000A,
        Id::ADPCM_IMA_OKI => 0x0010,
        Id::ADPCM_IMA_WAV => 0x0011,
        Id::ADPCM_YAMAHA => 0x0020,
        Id::TRUESPEECH => 0x0022,
        Id::GSM_MS => 0x0031,
        Id::G723_1 => 0x0042,
        Id::ADPCM_G726 => 0x0045,
        Id::AMR_NB => 0x0057,
        Id::AMR_WB => 0x0058,
        Id::ADPCM_IMA_DK4 => 0x0061,
        Id::ADPCM_IMA_DK3 => 0x0062,
        Id::G729 => 0x0083,
        Id::WMAV1 => 0x0160,
        Id::WMAV2 => 0x0161,
        Id::WMAPRO => 0x0162,
        Id::WMALOSSLESS => 0x0163,
        Id::ADPCM_CT => 0x0200,
        Id::DVAUDIO => 0x0215,
        Id::ADPCM_G722 => 0x028F,
        Id::IMC => 0x0401,
        Id::AAC_LATM => 0x1602,
        Id::SPEEX => 0xA109,
        _ => return None,
    };
    Some(tag)
}

/// The format with the extradata behind it.
fn wave_format(info: &AvStreamInfo, tag: u16) -> Option<Vec<u8>> {
    let bits = match info.bits_per_coded_sample {
        // These have no fixed number.
        _ if matches!(info.codec, Id::GSM_MS | Id::G723_1) => 0,
        bits @ 1.. => u16::try_from(bits).ok()?,
        _ => 16,
    };
    let channels = u16::try_from(info.channels).ok()?;
    let block_align = match info.block_align {
        0 => u32::from(bits) * info.channels / 8,
        block_align => block_align,
    };
    let has_fixed_blocks = matches!(info.codec, Id::ADPCM_MS | Id::ADPCM_IMA_WAV);
    let bytes_per_second = if has_fixed_blocks && info.frame_size > 0 {
        let bytes = u64::from(info.sample_rate) * u64::from(block_align);
        bytes / u64::from(info.frame_size)
    } else if info.bit_rate > 0 {
        info.bit_rate.unsigned_abs() / 8
    } else {
        u64::from(info.sample_rate) * u64::from(block_align)
    };
    let mut format = Vec::with_capacity(18 + info.extradata.len());
    format.extend_from_slice(&tag.to_le_bytes());
    format.extend_from_slice(&channels.to_le_bytes());
    format.extend_from_slice(&info.sample_rate.to_le_bytes());
    format.extend_from_slice(&u32::try_from(bytes_per_second).ok()?.to_le_bytes());
    format.extend_from_slice(&u16::try_from(block_align).ok()?.to_le_bytes());
    format.extend_from_slice(&bits.to_le_bytes());
    format.extend_from_slice(&u16::try_from(info.extradata.len()).ok()?.to_le_bytes());
    format.extend_from_slice(&info.extradata);
    Some(format)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::audio_info;

    #[test]
    fn the_private_data_is_a_wave_format() {
        let mut info = audio_info(Id::ADPCM_MS);
        info.bits_per_coded_sample = 4;
        info.block_align = 4096;
        info.frame_size = 4084;
        info.extradata = vec![0xF4, 0x0F, 7];
        let entry = create(&info).unwrap().entry().unwrap();
        #[rustfmt::skip]
        let expected = [
            2, 0,  2, 0,  0x80, 0xBB, 0, 0,  0x0D, 0xBC, 0, 0,  0, 0x10,  4, 0,  3, 0,
            0xF4, 0x0F, 7,
        ];
        assert_eq!(track::codec_private(&entry), Some(&expected[..]));
        assert_eq!(track::codec_id(&entry), "A_MS/ACM");
        assert_eq!(track::bit_depth(&entry), Some(4));
    }

    #[test]
    fn codecs_without_a_tag_are_unsupported() {
        let mut info = audio_info(Id::RA_144);
        info.codec_tag = 0x55;
        assert!(matches!(create(&info), Err(Error::Unsupported(_))));
    }
}
