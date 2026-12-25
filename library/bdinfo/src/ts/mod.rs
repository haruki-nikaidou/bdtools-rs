//! Transport stream measurements.

/// What was counted between two frames of a video stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TsStreamDiagnostics {
    /// Payload bytes.
    pub bytes: u64,
    /// Transport packets.
    pub packets: u64,
    /// Presentation time in seconds, on the clip's own timeline, of the frame
    /// that ended the interval. The last sample of a file has the latest video
    /// time of any stream instead, so in a 3D file a dependent view can end with
    /// the base view's time.
    pub marker: f64,
    /// Length of the interval in seconds.
    pub interval: f64,
    /// Picture type as named by the codec scanner; `None` when it saw no frame.
    pub tag: Option<String>,
}

/// Size in bytes of `packets` source packets: 188 bytes each, behind a 4-byte
/// arrival timestamp.
pub(crate) const fn packet_size(packets: u64) -> u64 {
    packets.wrapping_mul(192)
}

/// A byte count for rate arithmetic; exact below 2^53.
pub(crate) const fn bytes_to_f64(bytes: u64) -> f64 {
    bytes as f64
}

/// Rounds a rate to an integer, ties to even. Values out of range saturate and
/// NaN gives 0.
pub(crate) const fn round_long(value: f64) -> i64 {
    value.round_ties_even() as i64
}
