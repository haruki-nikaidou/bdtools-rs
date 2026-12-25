//! Results of a disc scan.

pub mod measured;
pub mod metadata;
pub mod progress;
mod shortfall;
mod summary;

pub use crate::playlist::chapters::ChapterSummary;
pub use measured::{MeasuredClip, MeasuredPlaylist, MeasuredSnapshot, MeasuredStream};
pub use shortfall::ShortStreamFile;
#[cfg(test)]
pub(crate) use summary::fixtures;
pub use summary::{
    AngleTotals, ClipStreamTally, ClipSummary, Disc, HIDDEN_STREAMS_NOTE, PlaylistSummary,
    StreamSummary,
};
