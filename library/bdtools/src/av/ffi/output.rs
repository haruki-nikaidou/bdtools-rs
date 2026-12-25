//! Muxer calls that ffmpeg-next has no safe function for.

#![allow(unsafe_code)]

use ffmpeg_next::StreamMut;

/// Lets the muxer choose the codec tag. The tag of another container may be one the muxer
/// refuses.
pub fn reset_codec_tag(stream: &mut StreamMut<'_>) {
    // SAFETY: the pointer is the one of the mutably borrowed stream, and libavformat allocates
    // the parameters together with the stream.
    unsafe {
        (*(*stream.as_mut_ptr()).codecpar).codec_tag = 0;
    }
}
