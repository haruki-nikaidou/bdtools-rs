//! The FFmpeg libraries: opening inputs, describing their streams and filtering packets.
//!
//! All unsafe calls are in [`ffi`]; everything it exports is safe to call.

use std::sync::Once;

use ffmpeg_next::log::{self, Level};

use crate::error::Error;

pub mod decode;
pub mod encode;
pub mod ffi;
pub mod filter;
pub mod io;
pub mod matroska;
pub mod stream_info;

/// Prepares the FFmpeg libraries and sets how much they write to stderr: errors, with
/// `verbosity` 1 also warnings, from 2 on also information.
///
/// Front-ends call this once at the start. A later call only changes the log level.
pub fn init(verbosity: u8) {
    // The registration fills a global table without a lock.
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| ffmpeg_next::init().expect("the registration has no failing step"));
    log::set_level(match verbosity {
        0 => Level::Error,
        1 => Level::Warning,
        _ => Level::Info,
    });
}

impl From<ffmpeg_next::Error> for Error {
    fn from(err: ffmpeg_next::Error) -> Self {
        ffi::error(err.into())
    }
}
