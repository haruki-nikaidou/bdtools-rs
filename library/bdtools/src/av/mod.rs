//! The FFmpeg libraries: opening inputs, describing their streams and filtering packets.
//!
//! All unsafe calls are in [`ffi`]; everything it exports is safe to call.

use std::sync::Once;

use ffmpeg_next::log::{self, Level};
use ffmpeg_next::{Packet, codec};

use crate::error::Error;
use crate::source::ContainerInfo;
use stream_info::AvStreamInfo;

pub mod decode;
pub mod demux;
pub mod encode;
pub mod ffi;
pub mod filter;
pub mod io;
pub mod matroska;
pub mod stream_info;
pub mod ts_repair;

/// Prepares the FFmpeg libraries and sets how much they write to stderr: errors, with
/// `verbosity` 1 also warnings, from 2 on also information.
///
/// Front-ends call this once at the start. A later call only changes the log level.
pub fn init(verbosity: u8) {
    register();
    log::set_level(match verbosity {
        0 => Level::Error,
        1 => Level::Warning,
        _ => Level::Info,
    });
}

/// Prepares the libraries if that has not happened yet. Until a front-end chooses otherwise with
/// [`init`], FFmpeg writes only errors.
pub(crate) fn register() {
    // The registration fills a global table without a lock.
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        ffmpeg_next::init().expect("the registration has no failing step");
        log::set_level(Level::Error);
    });
}

/// Packets of several streams with a description of the streams: a file, or a playlist that joins
/// several files.
pub trait PacketReader {
    /// The name of the demuxer.
    fn format_name(&self) -> &str;

    /// All streams. The list does not change after opening, and the stream number of a packet is
    /// a position in it.
    fn streams(&self) -> &[AvStreamInfo];

    /// The parameters of a stream for bitstream filters and decoders.
    fn parameters(&self, stream: usize) -> codec::Parameters;

    fn container(&self) -> &ContainerInfo;

    /// The streams of the base layer and the enhancement layer when Dolby Vision has two.
    fn enhancement_pair(&self) -> Option<(usize, usize)> {
        None
    }

    /// The next packet and the number of its stream; `None` at the end. Times are in the time
    /// base of [`streams`](Self::streams).
    fn next(&mut self) -> Result<Option<(usize, Packet)>, Error>;

    /// The bytes that were read and the size of the input.
    fn position(&self) -> (u64, u64);

    /// What went wrong without stopping the reader, since the last call.
    fn take_warnings(&mut self) -> Vec<String> {
        Vec::new()
    }
}

impl From<ffmpeg_next::Error> for Error {
    fn from(err: ffmpeg_next::Error) -> Self {
        ffi::error(err.into())
    }
}
