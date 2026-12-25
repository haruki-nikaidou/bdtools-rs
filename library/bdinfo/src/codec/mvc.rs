//! H.264 multiview: the dependent view of 3D titles.

use crate::bits::BitBuffer;
use crate::stream::TsVideoStream;

/// Marks the stream as initialized; nothing is read from it, and the tag is never
/// set.
pub const fn scan(stream: &mut TsVideoStream, _buffer: &mut BitBuffer, _tag: &mut Option<String>) {
    stream.base.is_vbr = true;
    stream.base.is_initialized = true;
}

#[cfg(test)]
mod tests;
