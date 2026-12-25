//! Channel layouts by name.

#![allow(unsafe_code)]

use std::ffi::{c_char, c_int};

use ffmpeg_next::ffi as sys;

use super::text;

/// The name of the layout with these `AV_CH_…` bits, or, when they do not fit the number of
/// channels, of the usual layout with that many channels.
pub fn channel_layout_name(channels: u32, mask: u64) -> String {
    let channels = c_int::try_from(channels).unwrap_or(0);
    // SAFETY: a layout of zeros is a valid empty one. Both kinds of layout that are set here own no
    // memory.
    unsafe {
        let mut layout: sys::AVChannelLayout = std::mem::zeroed();
        if mask.count_ones().cast_signed() == channels && channels > 0 {
            sys::av_channel_layout_from_mask(&mut layout, mask);
        } else {
            sys::av_channel_layout_default(&mut layout, channels);
        }
        describe(&layout)
    }
}

/// The name of a layout. One that has only a number of channels counts as the usual layout.
///
/// # Safety
///
/// `layout` points to a valid channel layout.
pub(super) unsafe fn name(layout: *const sys::AVChannelLayout) -> String {
    // SAFETY: the caller guarantees a valid layout.
    unsafe {
        match (*layout).order {
            sys::AVChannelOrder::AV_CHANNEL_ORDER_UNSPEC => {
                channel_layout_name(u32::try_from((*layout).nb_channels).unwrap_or(0), 0)
            }
            _ => describe(layout),
        }
    }
}

/// # Safety
///
/// `layout` points to a valid channel layout.
unsafe fn describe(layout: *const sys::AVChannelLayout) -> String {
    let mut buffer: [c_char; 256] = [0; _];
    // SAFETY: the call writes at most the given size with a NUL at the end, and nothing when it
    // fails.
    unsafe {
        sys::av_channel_layout_describe(layout, buffer.as_mut_ptr(), buffer.len());
        text(buffer.as_ptr()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_have_names() {
        assert_eq!(channel_layout_name(2, 0x3), "stereo");
        assert_eq!(channel_layout_name(6, 0x60F), "5.1(side)");
        assert_eq!(channel_layout_name(6, 0x3F), "5.1");
        // No mask, or one that does not fit.
        assert_eq!(channel_layout_name(1, 0), "mono");
        assert_eq!(channel_layout_name(2, 0x7), "stereo");
        assert_eq!(channel_layout_name(9, 0), "9 channels");
    }
}
