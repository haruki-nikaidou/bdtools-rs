//! Demuxer calls that ffmpeg-next has no safe function for.

#![allow(unsafe_code)]

use std::ffi::c_int;
use std::ptr;

use ffmpeg_next::codec::packet::Ref;
use ffmpeg_next::ffi as sys;
use ffmpeg_next::format::context::{Input, StreamIo};
use ffmpeg_next::{Dictionary, Packet};

use super::{c_string, check, error, error_text};
use crate::error::Error;

/// The flags of a demuxed packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketFlags {
    pub key: bool,
    pub corrupt: bool,
    /// The packet is needed for decoding, but its output is to be thrown away.
    pub discard: bool,
    /// No other packet depends on this one.
    pub disposable: bool,
}

/// Opens `io` with the demuxer called `format`, without probing for the format, and reads the
/// stream parameters. Options that nothing knows are ignored.
pub fn open_input_forced(
    mut io: StreamIo,
    format: &str,
    options: Dictionary<'_>,
) -> Result<Input, Error> {
    if io.is_writable() {
        return Err(Error::Invalid("the stream is not open for reading".into()));
    }
    let name = c_string(format)?;
    // SAFETY: the format is a static object. `context` is null or a context that this function
    // owns until `wrap_with_custom_io` takes it: a failing `avformat_open_input` frees it, and
    // each other way out closes it. The context borrows the AVIOContext of `io` without owning it
    // (AVFMT_FLAG_CUSTOM_IO), and `io` is dropped after the context on every path. `disown` hands
    // the dictionary over to `options`, which goes back into an owner after the call.
    unsafe {
        let demuxer = sys::av_find_input_format(name.as_ptr());
        if demuxer.is_null() {
            let text = error_text(sys::AVERROR_DEMUXER_NOT_FOUND);
            return Err(Error::Av(format!("{text}: {format}")));
        }
        let mut context = sys::avformat_alloc_context();
        if context.is_null() {
            return Err(error(sys::AVERROR(ffmpeg_next::error::ENOMEM)));
        }
        (*context).pb = io.as_mut_ptr();
        (*context).flags |= sys::AVFMT_FLAG_CUSTOM_IO;
        let mut options = options.disown();
        let opened = sys::avformat_open_input(&mut context, ptr::null(), demuxer, &mut options);
        drop(Dictionary::own(options));
        check(opened)?;
        if let Err(err) = check(sys::avformat_find_stream_info(context, ptr::null_mut())) {
            sys::avformat_close_input(&mut context);
            return Err(err);
        }
        Ok(Input::wrap_with_custom_io(context, io))
    }
}

/// Whether the timestamps of the format may jump and have no defined origin, as in MPEG-TS and
/// MPEG-PS.
pub fn is_ts_discont(input: &Input) -> bool {
    // SAFETY: an open input has a demuxer, a static object.
    let flags = unsafe { (*(*input.as_ptr()).iformat).flags };
    flags & sys::AVFMT_TS_DISCONT != 0
}

/// The byte offset up to which the demuxer has read. 0 for a demuxer that does its own IO.
pub fn io_position(input: &Input) -> u64 {
    // SAFETY: `pb` is null or the valid IO context of the input. Moving by 0 bytes only computes
    // the position, it changes and reads nothing.
    let position = unsafe {
        let io = (*input.as_ptr()).pb;
        if io.is_null() {
            return 0;
        }
        sys::avio_seek(io, 0, sys::SEEK_CUR)
    };
    u64::try_from(position).unwrap_or(0)
}

/// The size of the input in bytes, 0 when it is unknown. This asks the file or reader each time.
pub fn io_size(input: &Input) -> u64 {
    let size = input.io_size().unwrap_or(0);
    u64::try_from(size).unwrap_or(0)
}

pub fn packet_flags(packet: &Packet) -> PacketFlags {
    // SAFETY: the pointer is the one of the borrowed packet.
    let flags = unsafe { (*packet.as_ptr()).flags };
    PacketFlags {
        key: flags & sys::AV_PKT_FLAG_KEY != 0,
        corrupt: flags & sys::AV_PKT_FLAG_CORRUPT != 0,
        discard: flags & sys::AV_PKT_FLAG_DISCARD != 0,
        disposable: flags & sys::AV_PKT_FLAG_DISPOSABLE != 0,
    }
}

/// Tells the demuxer to deliver no packets of a stream, or to deliver them again.
///
/// Packets that were already read come nevertheless. Opening an input reads some of each stream;
/// [`seek_stream`] drops them.
///
/// # Panics
///
/// When the input has no stream with this index.
pub fn set_discard(input: &mut Input, stream_index: usize, discard: bool) {
    let mut stream = input
        .stream_mut(stream_index)
        .unwrap_or_else(|| panic!("no stream {stream_index}"));
    // SAFETY: the pointer is the one of the mutably borrowed stream.
    unsafe {
        (*stream.as_mut_ptr()).discard = if discard {
            sys::AVDiscard::AVDISCARD_ALL
        } else {
            sys::AVDiscard::AVDISCARD_DEFAULT
        };
    }
}

/// Moves all streams to a place where the given stream is at `ts`, in its time base. With
/// `backward` the place is not after `ts`, otherwise it is not before.
///
/// Formats with an index go to a keyframe. MPEG-TS has none: there `ts` is compared with the
/// decoding timestamps, and the next packet of the stream can be any frame. A keyframe is decoded
/// before it is shown, so going to its presentation timestamp there leads past it; aim earlier.
pub fn seek_stream(
    input: &mut Input,
    stream_index: usize,
    ts: i64,
    backward: bool,
) -> Result<(), Error> {
    let index = c_int::try_from(stream_index)
        .ok()
        .filter(|_| input.stream(stream_index).is_some())
        .ok_or_else(|| Error::Invalid(format!("no stream {stream_index}")))?;
    let flags = if backward {
        sys::AVSEEK_FLAG_BACKWARD
    } else {
        0
    };
    // SAFETY: the context is the one of the mutably borrowed input and has this stream.
    check(unsafe { sys::av_seek_frame(input.as_mut_ptr(), index, ts, flags) })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use ffmpeg_next::codec::packet::Mut;

    use super::*;

    #[test]
    fn packet_flags_are_told_apart() {
        // ffmpeg-next can set only the first two of these flags.
        for (bit, expected) in [
            (sys::AV_PKT_FLAG_KEY, [true, false, false, false]),
            (sys::AV_PKT_FLAG_CORRUPT, [false, true, false, false]),
            (sys::AV_PKT_FLAG_DISCARD, [false, false, true, false]),
            (sys::AV_PKT_FLAG_DISPOSABLE, [false, false, false, true]),
        ] {
            let mut packet = Packet::empty();
            // SAFETY: the pointer is the one of the mutably borrowed packet.
            unsafe { (*packet.as_mut_ptr()).flags = bit };
            let flags = packet_flags(&packet);
            let flags = [flags.key, flags.corrupt, flags.discard, flags.disposable];
            assert_eq!(flags, expected);
        }
    }
}
