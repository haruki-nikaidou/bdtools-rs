//! The only place with `unsafe` code. Each function wraps one sequence of FFmpeg calls.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int};
use std::ptr;

use ffmpeg_next::codec as av_codec;
use ffmpeg_next::ffi as sys;

use crate::error::Error;

mod bsf;
mod codec;
mod container;
mod filter;
mod frame;
mod input;
mod layout;
mod output;
mod params;

pub use bsf::Bsf;
pub use codec::{
    AudioSettings, EncoderSettings, VideoSettings, has_fixed_frame_rates, open_encoder,
    other_arrangement, pixel_format_name, sample_format_name, set_threads,
    supported_channel_layouts, supported_pixel_formats, supported_sample_formats,
    supported_sample_rates,
};
pub use container::{AvChapter, attached_picture, chapters, metadata, recognized_format};
pub use filter::{Graph, GraphKind, PictureOutput, SampleOutput};
pub use frame::{
    clear_picture_type, complete_channel_layout, empty_frame, frame_duration, picture_format,
    sample_count, sample_format, set_frame_duration,
};
pub use input::{
    PacketFlags, io_position, io_size, is_ts_discont, open_input_forced, packet_flags, seek_stream,
    set_discard,
};
pub use layout::channel_layout_name;
pub use output::reset_codec_tag;
use params::ratio;
pub use params::{encoder_info, pcm_parameters, stream_info};

/// The names of all demuxers. A demuxer for several formats has one name with commas, such as
/// `matroska,webm`.
pub fn demuxer_names() -> Vec<String> {
    let mut names = Vec::new();
    let mut state = ptr::null_mut();
    loop {
        // SAFETY: `state` starts as null and is only changed by the iteration. A demuxer is a
        // static object with a name.
        unsafe {
            let demuxer = sys::av_demuxer_iterate(&mut state);
            if demuxer.is_null() {
                return names;
            }
            names.extend(text((*demuxer).name));
        }
    }
}

/// The version of the loaded libavformat: major, minor, micro.
pub fn libavformat_version() -> (u32, u32, u32) {
    let version = ffmpeg_next::format::version();
    (version >> 16, version >> 8 & 0xFF, version & 0xFF)
}

/// The descriptive name of a codec, such as `H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10`.
pub fn codec_long_name(id: av_codec::Id) -> String {
    let id = sys::AVCodecID::from(id);
    // SAFETY: the descriptor is a static object or null; both names are static strings or null.
    let name = unsafe {
        let descriptor = sys::avcodec_descriptor_get(id);
        let long_name = if descriptor.is_null() {
            None
        } else {
            text((*descriptor).long_name)
        };
        long_name.or_else(|| text(sys::avcodec_get_name(id)))
    };
    name.unwrap_or_default()
}

/// The name of a codec profile, such as `High`. `None` when FFmpeg has no name for it.
pub fn profile_name(id: av_codec::Id, profile: i32) -> Option<String> {
    // SAFETY: the result is a static string or null.
    unsafe { text(sys::avcodec_profile_name(id.into(), profile)) }
}

/// The fraction, or the closest one whose parts fit.
pub fn reduce(num: i64, den: i64) -> (i32, i32) {
    let mut result = (0, 0);
    // SAFETY: the function only computes and writes both results.
    unsafe {
        sys::av_reduce(&mut result.0, &mut result.1, num, den, i32::MAX.into());
    }
    result
}

/// The error with FFmpeg's text for an error code.
pub(super) fn error(code: c_int) -> Error {
    Error::Av(error_text(code))
}

fn error_text(code: c_int) -> String {
    let mut buffer: [c_char; sys::AV_ERROR_MAX_STRING_SIZE] = [0; _];
    // SAFETY: the call writes at most the given size, with a NUL at the end. It also fills the
    // buffer when it does not know the code.
    unsafe {
        sys::av_strerror(code, buffer.as_mut_ptr(), buffer.len());
        text(buffer.as_ptr()).unwrap_or_default()
    }
}

/// Turns the negative results of FFmpeg calls into errors.
fn check(code: c_int) -> Result<c_int, Error> {
    if code < 0 { Err(error(code)) } else { Ok(code) }
}

fn c_string(value: &str) -> Result<CString, Error> {
    CString::new(value).map_err(|_| Error::Invalid(format!("NUL character in {value:?}")))
}

/// Copies a C string; `None` for a null pointer.
///
/// # Safety
///
/// `value` is null or points to a NUL-terminated string.
unsafe fn text(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: not null, and the caller guarantees the rest.
    let value = unsafe { CStr::from_ptr(value) };
    Some(value.to_string_lossy().into_owned())
}

/// Copies a buffer; empty for a null pointer.
///
/// # Safety
///
/// `data` is null or points to `len` initialized bytes.
unsafe fn bytes(data: *const u8, len: usize) -> Vec<u8> {
    if data.is_null() || len == 0 {
        return Vec::new();
    }
    // SAFETY: not null, and the caller guarantees the rest.
    unsafe { std::slice::from_raw_parts(data, len) }.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_the_text_of_ffmpeg() {
        let message = |err: ffmpeg_next::Error| Error::from(err).to_string();
        assert_eq!(
            message(ffmpeg_next::Error::InvalidData),
            "FFmpeg: Invalid data found when processing input"
        );
        assert_eq!(
            message(ffmpeg_next::Error::Other {
                errno: ffmpeg_next::error::ENOENT
            }),
            "FFmpeg: No such file or directory"
        );
    }

    #[test]
    fn codecs_and_profiles_have_names() {
        assert_eq!(
            codec_long_name(av_codec::Id::H264),
            "H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10"
        );
        assert_eq!(codec_long_name(av_codec::Id::None), "none");
        assert_eq!(
            profile_name(av_codec::Id::H264, 100).as_deref(),
            Some("High")
        );
        assert_eq!(profile_name(av_codec::Id::H264, 12345), None);
        assert_eq!(profile_name(av_codec::Id::SUBRIP, 0), None);
    }

    #[test]
    fn demuxers_are_listed() {
        let names = demuxer_names();
        for name in ["matroska,webm", "mpegts", "mov,mp4,m4a,3gp,3g2,mj2"] {
            assert!(names.iter().any(|known| known == name), "{name}");
        }
    }
}
