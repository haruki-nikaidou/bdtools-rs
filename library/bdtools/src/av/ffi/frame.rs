//! Fields of decoded frames.

#![allow(unsafe_code)]

use ffmpeg_next::Frame;
use ffmpeg_next::ffi as sys;

use super::layout;

/// A frame without content.
pub fn empty_frame() -> Frame {
    // SAFETY: the frame is allocated and owned.
    unsafe {
        let frame = Frame::empty();
        assert!(!frame.as_ptr().is_null(), "out of memory");
        frame
    }
}

/// Width, height and `AVPixelFormat` of a picture.
pub fn picture_format(frame: &Frame) -> (u32, u32, i32) {
    // SAFETY: the frame is valid.
    unsafe {
        let frame = frame.as_ptr();
        (
            u32::try_from((*frame).width).unwrap_or(0),
            u32::try_from((*frame).height).unwrap_or(0),
            (*frame).format,
        )
    }
}

/// `AVSampleFormat`, sample rate and channel layout of a frame with samples.
pub fn sample_format(frame: &Frame) -> (i32, u32, String) {
    // SAFETY: the frame is valid, and so is its layout.
    unsafe {
        let frame = frame.as_ptr();
        (
            (*frame).format,
            u32::try_from((*frame).sample_rate).unwrap_or(0),
            layout::name(&raw const (*frame).ch_layout),
        )
    }
}

/// The number of samples per channel.
pub fn sample_count(frame: &Frame) -> u32 {
    // SAFETY: the frame is valid.
    u32::try_from(unsafe { (*frame.as_ptr()).nb_samples }).unwrap_or(0)
}

/// Gives a frame whose layout is only a number of channels the usual layout for that number.
pub fn complete_channel_layout(frame: &mut Frame) {
    // SAFETY: the frame is valid. A layout of this order owns no memory, so it can be overwritten,
    // and the number of channels stays the same.
    unsafe {
        let layout = &raw mut (*frame.as_mut_ptr()).ch_layout;
        if (*layout).order == sys::AVChannelOrder::AV_CHANNEL_ORDER_UNSPEC {
            sys::av_channel_layout_default(layout, (*layout).nb_channels);
        }
    }
}

/// Forgets how the picture was coded, so that an encoder decides anew.
pub fn clear_picture_type(frame: &mut Frame) {
    // SAFETY: the frame is valid and borrowed for writing.
    unsafe { (*frame.as_mut_ptr()).pict_type = sys::AVPictureType::AV_PICTURE_TYPE_NONE };
}

/// The duration in the unit of the timestamp, 0 when unknown.
pub fn frame_duration(frame: &Frame) -> i64 {
    // SAFETY: the frame is valid.
    unsafe { (*frame.as_ptr()).duration }
}

pub fn set_frame_duration(frame: &mut Frame, duration: i64) {
    // SAFETY: the frame is valid and borrowed for writing.
    unsafe { (*frame.as_mut_ptr()).duration = duration };
}
