//! Codec scanners: read from an access unit what the disc metadata does not tell
//! about a stream.
//!
//! [`scan_access_unit`] hands an access unit to the scanner of its coding type. The
//! scanners share one signature, whether they use all of it or not. They never
//! fail: what they cannot read leaves the stream as it is.

pub mod aac;
pub mod ac3;
pub mod avc;
pub mod dts;
pub mod dts_hd;
pub mod hevc;
pub mod lpcm;
pub mod mpa;
pub mod mpeg2;
pub mod mvc;
pub mod pgs;
pub mod truehd;
pub mod vc1;

use crate::bits::BitBuffer;
use crate::stream::{TsAudioStream, TsStream, TsStreamType};

/// Scans the access unit in `buffer`, whose cursor must be at its start.
///
/// - `bitrate` is the measured bit rate in bits per second, or 0. Only the DTS
///   scanners use it.
/// - `is_full_scan` is `false` when only the stream properties are wanted.
///   Presentation graphics are not read then, because their captions have to be
///   counted over the whole file.
/// - `tag` receives the kind of the frame: the picture type `I`, `P`, `B` or `BI`
///   of video, `CORE` or `HD` for TrueHD and DTS-HD, and `F` or `N` for a forced or
///   normal caption. An access unit without such a frame leaves it as it is.
pub fn scan_access_unit(
    stream: &mut TsStream,
    buffer: &mut BitBuffer,
    bitrate: i64,
    is_full_scan: bool,
    tag: &mut Option<String>,
) {
    match stream {
        TsStream::Video(video) => match video.base.stream_type {
            TsStreamType::Mpeg2Video => mpeg2::scan(video, buffer, tag),
            TsStreamType::AvcVideo => avc::scan(video, buffer, tag),
            TsStreamType::MvcVideo => mvc::scan(video, buffer, tag),
            TsStreamType::HevcVideo => hevc::scan(video, buffer, tag),
            TsStreamType::Vc1Video => vc1::scan(video, buffer, tag),
            _ => video.base.is_initialized = true,
        },
        TsStream::Audio(audio) => match audio.base.stream_type {
            TsStreamType::Mpeg1Audio | TsStreamType::Mpeg2Audio => mpa::scan(audio, buffer, tag),
            TsStreamType::Mpeg2AacAudio | TsStreamType::Mpeg4AacAudio => {
                aac::scan(audio, buffer, tag);
            }
            TsStreamType::Ac3Audio
            | TsStreamType::Ac3PlusAudio
            | TsStreamType::Ac3PlusSecondaryAudio => ac3::scan(audio, buffer, tag),
            TsStreamType::Ac3TrueHdAudio => truehd::scan(audio, buffer, tag),
            TsStreamType::LpcmAudio => lpcm::scan(audio, buffer, tag),
            TsStreamType::DtsAudio => dts::scan(audio, buffer, bitrate, tag),
            TsStreamType::DtsHdAudio
            | TsStreamType::DtsHdMasterAudio
            | TsStreamType::DtsHdSecondaryAudio => dts_hd::scan(audio, buffer, bitrate, tag),
            _ => audio.base.is_initialized = true,
        },
        TsStream::Graphics(graphics) => {
            if is_full_scan && graphics.base.stream_type == TsStreamType::PresentationGraphics {
                pgs::scan(graphics, buffer, tag);
            } else {
                graphics.base.is_initialized = true;
            }
        }
        TsStream::Text(text) => text.base.is_initialized = true,
    }
}

/// Scans the access unit from its start as a frame of the stream's core, which is
/// created with `core_type` when there is none. An initialized core is left alone.
pub(crate) fn scan_embedded_core(
    stream: &mut TsAudioStream,
    buffer: &mut BitBuffer,
    core_type: TsStreamType,
    scan_core: impl FnOnce(&mut TsAudioStream, &mut BitBuffer),
) {
    let core = stream.core_stream.get_or_insert_with(|| {
        let mut core = TsAudioStream::default();
        core.base.stream_type = core_type;
        Box::new(core)
    });
    if !core.base.is_initialized {
        buffer.begin_read();
        scan_core(core, buffer);
    }
}

#[cfg(test)]
mod tests;
