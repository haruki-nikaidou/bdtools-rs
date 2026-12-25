//! What an input has besides its streams.

#![allow(unsafe_code)]

use std::ptr;

use ffmpeg_next::Stream;
use ffmpeg_next::ffi as sys;
use ffmpeg_next::format::context::Input;

use super::params::dictionary;
use super::{bytes, c_string, text};
use crate::error::Error;

/// A chapter with its times in units of `time_base` seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvChapter {
    pub start: i64,
    /// `None` when it is unknown.
    pub end: Option<i64>,
    pub time_base: (i32, i32),
    pub metadata: Vec<(String, String)>,
}

pub fn metadata(input: &Input) -> Vec<(String, String)> {
    // SAFETY: the dictionary is null or belongs to the borrowed input.
    unsafe { dictionary((*input.as_ptr()).metadata) }
}

pub fn chapters(input: &Input) -> Vec<AvChapter> {
    // SAFETY: the array of the borrowed input has `nb_chapters` valid pointers.
    unsafe {
        let context = input.as_ptr();
        (0..(*context).nb_chapters as usize)
            .map(|i| {
                let chapter = *(*context).chapters.add(i);
                let time_base = (*chapter).time_base;
                AvChapter {
                    start: (*chapter).start,
                    end: Some((*chapter).end).filter(|&end| end != sys::AV_NOPTS_VALUE),
                    time_base: (time_base.num, time_base.den),
                    metadata: dictionary((*chapter).metadata),
                }
            })
            .collect()
    }
}

/// The file of a stream with an attached picture; empty when there is none.
pub fn attached_picture(stream: &Stream<'_>) -> Vec<u8> {
    // SAFETY: the packet is a part of the borrowed stream and has `size` bytes of data or none.
    unsafe {
        let packet = &raw const (*stream.as_ptr()).attached_pic;
        bytes((*packet).data, usize::try_from((*packet).size).unwrap_or(0))
    }
}

/// The name of the demuxer for a file that starts with `start`. The end of the file name counts,
/// too. `None` when no demuxer knows the format.
pub fn recognized_format(start: &[u8], file_name: &str) -> Result<Option<String>, Error> {
    let file_name = c_string(file_name)?;
    let mut buffer = start.to_vec();
    let size = i32::try_from(buffer.len())
        .map_err(|_| Error::Invalid("too much data to find the format".into()))?;
    buffer.resize(start.len() + sys::AVPROBE_PADDING_SIZE as usize, 0);
    let mut score = 0;
    // SAFETY: the buffer has `buf_size` bytes and the zeros behind them that demuxers may read.
    // Everything lives until the end of the call. The result is null or a static object.
    unsafe {
        let data = sys::AVProbeData {
            filename: file_name.as_ptr(),
            buf: buffer.as_mut_ptr(),
            buf_size: size,
            mime_type: ptr::null(),
        };
        let demuxer = sys::av_probe_input_format3(&data, 1, &mut score);
        if demuxer.is_null() || score == 0 {
            return Ok(None);
        }
        Ok(text((*demuxer).name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_recognized_by_their_start() {
        let recognized = |start: &[u8]| recognized_format(start, "x").unwrap();
        assert_eq!(recognized(b"RIFF\0\0\0\0AVI LIST").as_deref(), Some("avi"));
        assert_eq!(recognized(b""), None);
        assert_eq!(recognized(b"Just text.\n"), None);
        assert!(recognized_format(b"", "a\0").is_err());
    }
}
