//! Codec scanners: read from an access unit what the disc metadata does not tell
//! about a stream.
//!
//! The scanners share one signature, whether they use all of it or not. They never
//! fail: what they cannot read leaves the stream as it is.

pub mod aac;
pub mod ac3;
pub mod avc;
pub mod dts;
pub mod dts_hd;
pub mod hevc;
pub mod lpcm;
pub mod mpa;
pub mod mpeg2;
pub mod mvc;
pub mod truehd;
pub mod vc1;

use crate::bits::BitBuffer;
use crate::stream::{TsAudioStream, TsStreamType};

/// Scans the access unit from its start as a frame of the stream's core, which is
/// created with `core_type` when there is none. An initialized core is left alone.
pub(crate) fn scan_embedded_core(
    stream: &mut TsAudioStream,
    buffer: &mut BitBuffer,
    core_type: TsStreamType,
    scan_core: impl FnOnce(&mut TsAudioStream, &mut BitBuffer),
) {
    let core = stream.core_stream.get_or_insert_with(|| {
        let mut core = TsAudioStream::default();
        core.base.stream_type = core_type;
        Box::new(core)
    });
    if !core.base.is_initialized {
        buffer.begin_read();
        scan_core(core, buffer);
    }
}
