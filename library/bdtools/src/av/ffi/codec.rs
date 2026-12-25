//! Decoders and encoders: the settings that ffmpeg-next cannot make, and opening.

#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::ptr;

use ffmpeg_next::ffi as sys;
use ffmpeg_next::{Codec, codec};

use super::{c_string, check, layout, text};
use crate::error::Error;

/// Sets the number of threads, 0 to let libavcodec choose. The kind of threading stays the one
/// libavcodec prefers.
pub fn set_threads(context: &mut codec::Context, threads: u32) {
    // SAFETY: the context is valid and borrowed for writing.
    unsafe { (*context.as_mut_ptr()).thread_count = c_int::try_from(threads).unwrap_or(0) };
}

/// The format of the pictures an encoder gets. Numbers of FFmpeg enumerations are kept as in
/// [`AvStreamInfo`](crate::av::stream_info::AvStreamInfo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSettings {
    pub width: u32,
    pub height: u32,
    /// An `AVPixelFormat`.
    pub format: i32,
    pub sar: (i32, i32),
    pub frame_rate: (i32, i32),
    pub time_base: (i32, i32),
    pub color_primaries: i32,
    pub color_trc: i32,
    pub color_space: i32,
    pub color_range: i32,
    pub chroma_location: i32,
}

/// The format of the samples an encoder gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSettings {
    /// An `AVSampleFormat`.
    pub format: i32,
    pub sample_rate: u32,
    /// The name of a channel layout.
    pub layout: String,
    /// How many bits of a sample are used, 0 when unknown.
    pub bits_per_raw_sample: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncoderSettings {
    Video(VideoSettings),
    Audio(AudioSettings),
}

/// Opens an encoder that puts its headers into the extradata. Options are applied after the
/// settings, so they can change them.
pub fn open_encoder(
    codec: Codec,
    settings: &EncoderSettings,
    options: &[(String, String)],
    bit_rate: Option<u64>,
    threads: u32,
) -> Result<codec::Context, Error> {
    let mut context = codec::Context::new_with_codec(codec);
    // SAFETY: the context was just allocated for this codec and is not open yet, which is when its
    // fields may be set. The enumerations are written as numbers, which are in the range FFmpeg
    // knows because they come from FFmpeg.
    unsafe {
        let ctx = context.as_mut_ptr();
        assert!(!ctx.is_null(), "out of memory");
        (*ctx).flags |= sys::AV_CODEC_FLAG_GLOBAL_HEADER as c_int;
        if let Some(bit_rate) = bit_rate {
            (*ctx).bit_rate = i64::try_from(bit_rate).unwrap_or(i64::MAX);
        }
        match settings {
            EncoderSettings::Video(video) => {
                (*ctx).width = c_int::try_from(video.width).unwrap_or(0);
                (*ctx).height = c_int::try_from(video.height).unwrap_or(0);
                set_enum(&raw mut (*ctx).pix_fmt, video.format);
                (*ctx).sample_aspect_ratio = rational(video.sar);
                (*ctx).framerate = rational(video.frame_rate);
                (*ctx).time_base = rational(video.time_base);
                set_enum(&raw mut (*ctx).color_primaries, video.color_primaries);
                set_enum(&raw mut (*ctx).color_trc, video.color_trc);
                set_enum(&raw mut (*ctx).colorspace, video.color_space);
                set_enum(&raw mut (*ctx).color_range, video.color_range);
                set_enum(
                    &raw mut (*ctx).chroma_sample_location,
                    video.chroma_location,
                );
            }
            EncoderSettings::Audio(audio) => {
                let sample_rate = c_int::try_from(audio.sample_rate).unwrap_or(0);
                set_enum(&raw mut (*ctx).sample_fmt, audio.format);
                (*ctx).sample_rate = sample_rate;
                (*ctx).time_base = rational((1, sample_rate));
                (*ctx).bits_per_raw_sample = audio.bits_per_raw_sample;
                let name = c_string(&audio.layout)?;
                // The layout of the new context is empty, so nothing has to be freed.
                check(sys::av_channel_layout_from_string(
                    &raw mut (*ctx).ch_layout,
                    name.as_ptr(),
                ))?;
            }
        }
    }
    set_threads(&mut context, threads);
    open_with(context, codec, options)
}

/// Opens a context and refuses options that nothing understands.
fn open_with(
    mut context: codec::Context,
    codec: Codec,
    options: &[(String, String)],
) -> Result<codec::Context, Error> {
    let options = options
        .iter()
        .map(|(name, value)| Ok((c_string(name)?, c_string(value)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    let mut dictionary = ptr::null_mut();
    // SAFETY: the context and the codec belong together, and the context is opened once.
    // `dictionary` is null or owned by this function: the calls replace it, and it is freed at the
    // end. What is left in it after opening was not used.
    unsafe {
        let mut result = Ok(0);
        for (name, value) in &options {
            if result.is_ok() {
                let (name, value) = (name.as_ptr(), value.as_ptr());
                result = check(sys::av_dict_set(&mut dictionary, name, value, 0));
            }
        }
        if result.is_ok() {
            result = check(sys::avcodec_open2(
                context.as_mut_ptr(),
                codec.as_ptr(),
                &mut dictionary,
            ));
        }
        let unknown = sys::av_dict_iterate(dictionary, ptr::null());
        if result.is_ok() && !unknown.is_null() {
            let name = text((*unknown).key).unwrap_or_default();
            result = Err(Error::Invalid(format!("it has no option '{name}'")));
        }
        sys::av_dict_free(&mut dictionary);
        result?;
    }
    Ok(context)
}

/// The sample formats an encoder takes, in its order of preference; empty when it takes all.
pub fn supported_sample_formats(codec: Codec) -> Vec<i32> {
    supported::<i32>(codec, sys::AVCodecConfig::AV_CODEC_CONFIG_SAMPLE_FORMAT)
}

/// The sample rates an encoder takes; empty when it takes all.
pub fn supported_sample_rates(codec: Codec) -> Vec<u32> {
    let rates = supported::<c_int>(codec, sys::AVCodecConfig::AV_CODEC_CONFIG_SAMPLE_RATE);
    rates
        .into_iter()
        .filter_map(|rate| u32::try_from(rate).ok())
        .collect()
}

/// The pixel formats an encoder takes; empty when it takes all.
pub fn supported_pixel_formats(codec: Codec) -> Vec<i32> {
    supported::<i32>(codec, sys::AVCodecConfig::AV_CODEC_CONFIG_PIX_FORMAT)
}

/// Whether an encoder takes only certain frame rates.
pub fn has_fixed_frame_rates(codec: Codec) -> bool {
    supported_config(codec, sys::AVCodecConfig::AV_CODEC_CONFIG_FRAME_RATE).1 > 0
}

/// The names of the channel layouts an encoder takes; empty when it takes all.
pub fn supported_channel_layouts(codec: Codec) -> Vec<String> {
    let (data, count) = supported_config(codec, sys::AVCodecConfig::AV_CODEC_CONFIG_CHANNEL_LAYOUT);
    // SAFETY: for this kind of configuration, `data` is null with a count of 0 or a static array
    // of `count` channel layouts.
    unsafe {
        let layouts = data.cast::<sys::AVChannelLayout>();
        (0..count).map(|i| layout::name(layouts.add(i))).collect()
    }
}

/// The values of a configuration that consists of 32-bit numbers or enumerations.
fn supported<T: Copy>(codec: Codec, config: sys::AVCodecConfig) -> Vec<T> {
    const { assert!(size_of::<T>() == size_of::<c_int>()) };
    let (data, count) = supported_config(codec, config);
    // SAFETY: `data` is null with a count of 0 or a static array of `count` numbers of this size.
    unsafe { (0..count).map(|i| data.cast::<T>().add(i).read()).collect() }
}

fn supported_config(codec: Codec, config: sys::AVCodecConfig) -> (*const c_void, usize) {
    let mut data = ptr::null();
    let mut count = 0;
    // SAFETY: without a context the call reads only the codec, a static object, and sets both
    // results.
    let result = unsafe {
        sys::avcodec_get_supported_config(
            ptr::null(),
            codec.as_ptr(),
            config,
            0,
            &mut data,
            &mut count,
        )
    };
    match usize::try_from(count) {
        Ok(count) if result >= 0 && !data.is_null() => (data, count),
        _ => (ptr::null(), 0),
    }
}

/// The name of an `AVPixelFormat`; `None` for an unknown one.
pub fn pixel_format_name(format: i32) -> Option<String> {
    let count = sys::AVPixelFormat::AV_PIX_FMT_NB as i32;
    (0..count).contains(&format).then_some(())?;
    // SAFETY: the numbers from 0 to the count are all members of the enumeration, which has the
    // size of a number. The name is a static string or null.
    unsafe {
        let format = (&raw const format).cast::<sys::AVPixelFormat>().read();
        text(sys::av_get_pix_fmt_name(format))
    }
}

/// The name of an `AVSampleFormat`; `None` for an unknown one.
pub fn sample_format_name(format: i32) -> Option<String> {
    let count = sys::AVSampleFormat::AV_SAMPLE_FMT_NB as i32;
    (0..count).contains(&format).then_some(())?;
    // SAFETY: as in `pixel_format_name`.
    unsafe {
        let format = (&raw const format).cast::<sys::AVSampleFormat>().read();
        text(sys::av_get_sample_fmt_name(format))
    }
}

/// The sample format with the same samples in the other arrangement: planar for a packed one and
/// packed for a planar one.
pub fn other_arrangement(format: i32) -> Option<i32> {
    let count = sys::AVSampleFormat::AV_SAMPLE_FMT_NB as i32;
    (0..count).contains(&format).then_some(())?;
    // SAFETY: as in `pixel_format_name`; the calls only look up static tables.
    let other = unsafe {
        let format = (&raw const format).cast::<sys::AVSampleFormat>().read();
        if sys::av_sample_fmt_is_planar(format) == 0 {
            sys::av_get_planar_sample_fmt(format)
        } else {
            sys::av_get_packed_sample_fmt(format)
        }
    };
    (other as i32 >= 0 && other as i32 != format).then_some(other as i32)
}

/// Writes `value` into a field that holds an enumeration of C.
///
/// # Safety
///
/// `field` is valid for writes, and `value` is one of the numbers of the enumeration.
unsafe fn set_enum<T>(field: *mut T, value: i32) {
    const { assert!(size_of::<T>() == size_of::<i32>()) };
    // SAFETY: same size, and the caller guarantees the rest.
    unsafe { field.cast::<i32>().write(value) };
}

fn rational((num, den): (i32, i32)) -> sys::AVRational {
    sys::AVRational { num, den }
}
