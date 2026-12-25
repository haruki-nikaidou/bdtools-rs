//! Reading and building codec parameters.

#![allow(unsafe_code)]

use std::ffi::c_int;
use std::ptr;

use ffmpeg_next::Stream;
use ffmpeg_next::codec::{self, packet};
use ffmpeg_next::ffi as sys;
use ffmpeg_next::media;

use super::{bytes, text};
use crate::av::stream_info::AvStreamInfo;

/// Copies everything the library needs to know about a stream.
pub fn stream_info(stream: &Stream<'_>) -> AvStreamInfo {
    // SAFETY: `stream` borrows its input, so the AVStream and its parameters, which libavformat
    // allocates together with it, live and do not change during this function. Fields are read
    // through the raw pointers and copied.
    unsafe {
        let stream = stream.as_ptr();
        let coded = parameters_info((*stream).codecpar);
        AvStreamInfo {
            index: usize::try_from((*stream).index).unwrap_or(0),
            id: (*stream).id,
            time_base: ratio((*stream).time_base),
            start_time: Some((*stream).start_time).filter(|&time| time != sys::AV_NOPTS_VALUE),
            sar: pixel_aspect_ratio(ratio((*stream).sample_aspect_ratio), coded.sar),
            avg_frame_rate: ratio((*stream).avg_frame_rate),
            r_frame_rate: ratio((*stream).r_frame_rate),
            disposition: (*stream).disposition.cast_unsigned(),
            metadata: dictionary((*stream).metadata),
            ..coded
        }
    }
}

/// Describes the stream that an open encoder makes, for packets with the given time base.
pub fn encoder_info(encoder: &codec::Context, time_base: (i32, i32)) -> AvStreamInfo {
    let mut parameters = codec::Parameters::new();
    // SAFETY: the context is valid. The parameters are owned by this function, and the call copies
    // everything into them, extradata included.
    unsafe {
        assert!(!parameters.as_ptr().is_null(), "out of memory");
        let result =
            sys::avcodec_parameters_from_context(parameters.as_mut_ptr(), encoder.as_ptr());
        assert!(result >= 0, "out of memory");
        let coded = parameters_info(parameters.as_ptr());
        AvStreamInfo {
            time_base,
            avg_frame_rate: ratio((*encoder.as_ptr()).framerate),
            ..coded
        }
    }
}

/// What codec parameters say; the fields that belong to the container are empty.
///
/// # Safety
///
/// `par` points to valid parameters.
unsafe fn parameters_info(par: *const sys::AVCodecParameters) -> AvStreamInfo {
    // SAFETY: the caller guarantees valid parameters; `extradata` has `extradata_size` bytes.
    unsafe {
        AvStreamInfo {
            index: 0,
            id: 0,
            medium: (*par).codec_type.into(),
            codec: (*par).codec_id.into(),
            codec_tag: (*par).codec_tag,
            time_base: (0, 1),
            start_time: None,
            extradata: bytes(
                (*par).extradata,
                usize::try_from((*par).extradata_size).unwrap_or(0),
            ),
            profile: (*par).profile,
            level: (*par).level,
            bit_rate: (*par).bit_rate,
            format: (*par).format,
            width: unsigned((*par).width),
            height: unsigned((*par).height),
            sar: pixel_aspect_ratio((0, 1), ratio((*par).sample_aspect_ratio)),
            avg_frame_rate: (0, 1),
            r_frame_rate: (0, 1),
            field_order: enum_value(&raw const (*par).field_order),
            color_range: enum_value(&raw const (*par).color_range),
            color_primaries: enum_value(&raw const (*par).color_primaries),
            color_trc: enum_value(&raw const (*par).color_trc),
            color_space: enum_value(&raw const (*par).color_space),
            chroma_location: enum_value(&raw const (*par).chroma_location),
            bits_per_raw_sample: (*par).bits_per_raw_sample,
            bits_per_coded_sample: (*par).bits_per_coded_sample,
            sample_rate: unsigned((*par).sample_rate),
            channels: unsigned((*par).ch_layout.nb_channels),
            channel_mask: channel_mask(&raw const (*par).ch_layout),
            frame_size: unsigned((*par).frame_size),
            block_align: unsigned((*par).block_align),
            initial_padding: unsigned((*par).initial_padding),
            seek_preroll: unsigned((*par).seek_preroll),
            disposition: 0,
            metadata: Vec::new(),
            side_data: coded_side_data(par),
        }
    }
}

/// The parameters of a PCM stream made from decoded audio.
///
/// Codec, sample format, sample rate, channels and the number of raw bits come from `info`. The
/// sizes and the bit rate follow from them, whatever `info` has there.
pub fn pcm_parameters(info: &AvStreamInfo) -> codec::Parameters {
    let mut parameters = codec::Parameters::new();
    let id = sys::AVCodecID::from(info.codec);
    // SAFETY: the parameters are owned by this function and were just allocated with default
    // values, so there is no channel layout to free. A mask is only used when its bits fit the
    // number of channels, otherwise the layout is only a number of channels.
    unsafe {
        let par = parameters.as_mut_ptr();
        assert!(!par.is_null(), "out of memory");
        let bits = sys::av_get_exact_bits_per_sample(id);
        let channels = signed(info.channels);
        (*par).codec_type = media::Type::Audio.into();
        (*par).codec_id = id;
        (*par).format = info.format;
        (*par).sample_rate = signed(info.sample_rate);
        (*par).bits_per_coded_sample = bits;
        (*par).bits_per_raw_sample = if info.bits_per_raw_sample > 0 {
            info.bits_per_raw_sample
        } else {
            bits
        };
        (*par).block_align = bits.saturating_mul(channels) / 8;
        (*par).bit_rate = i64::from(bits) * i64::from(info.channels) * i64::from(info.sample_rate);
        let layout = &raw mut (*par).ch_layout;
        if info.channel_mask.count_ones() == info.channels {
            sys::av_channel_layout_from_mask(layout, info.channel_mask);
        } else {
            (*layout).order = sys::AVChannelOrder::AV_CHANNEL_ORDER_UNSPEC;
            (*layout).nb_channels = channels;
        }
    }
    parameters
}

/// The number of a C enumeration. FFmpeg may store numbers the bindings have no name for, and
/// those must not be read as a Rust enumeration.
///
/// # Safety
///
/// `field` points to an initialized C enumeration.
unsafe fn enum_value<T>(field: *const T) -> i32 {
    const { assert!(size_of::<T>() == size_of::<i32>()) };
    // SAFETY: same size, and an `i32` has no invalid values.
    unsafe { field.cast::<i32>().read() }
}

/// # Safety
///
/// `layout` points to a valid channel layout.
unsafe fn channel_mask(layout: *const sys::AVChannelLayout) -> u64 {
    // SAFETY: the order tells that the union holds the mask.
    unsafe {
        if (*layout).order == sys::AVChannelOrder::AV_CHANNEL_ORDER_NATIVE {
            (*layout).u.mask
        } else {
            0
        }
    }
}

/// Copies a dictionary. Its texts are not always UTF-8, which the iterator of ffmpeg-next
/// assumes.
///
/// # Safety
///
/// `entries` is null, which is an empty dictionary, or points to a valid one.
pub(super) unsafe fn dictionary(entries: *const sys::AVDictionary) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut entry = ptr::null();
    loop {
        // SAFETY: `entry` is null or the previous result for the same, unchanged dictionary. An
        // entry has two C strings.
        unsafe {
            entry = sys::av_dict_iterate(entries, entry);
            if entry.is_null() {
                return pairs;
            }
            let key = text((*entry).key).unwrap_or_default();
            let value = text((*entry).value).unwrap_or_default();
            pairs.push((key, value));
        }
    }
}

/// # Safety
///
/// `par` points to valid parameters.
unsafe fn coded_side_data(
    par: *const sys::AVCodecParameters,
) -> Vec<(packet::side_data::Type, Vec<u8>)> {
    // SAFETY: the array has `nb_coded_side_data` entries, each with `size` bytes of data.
    unsafe {
        let count = usize::try_from((*par).nb_coded_side_data).unwrap_or(0);
        (0..count)
            .map(|i| {
                let entry = (*par).coded_side_data.add(i);
                ((*entry).type_.into(), bytes((*entry).data, (*entry).size))
            })
            .collect()
    }
}

/// The container's ratio when it states one, else the codec's, else 0/1.
fn pixel_aspect_ratio(container: (i32, i32), codec: (i32, i32)) -> (i32, i32) {
    [container, codec]
        .into_iter()
        .find(|&(num, den)| num > 0 && den > 0)
        .unwrap_or((0, 1))
}

pub(super) fn ratio(value: sys::AVRational) -> (i32, i32) {
    (value.num, value.den)
}

fn unsigned(value: c_int) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

fn signed(value: u32) -> c_int {
    c_int::try_from(value).unwrap_or(c_int::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_ratio_wins_over_the_codec_ratio() {
        assert_eq!(pixel_aspect_ratio((4, 3), (1, 1)), (4, 3));
        assert_eq!(pixel_aspect_ratio((0, 1), (8, 9)), (8, 9));
        assert_eq!(pixel_aspect_ratio((1, 0), (0, 0)), (0, 1));
    }
}
