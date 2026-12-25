//! Results of a disc scan.

mod summary;

pub use crate::playlist::chapters::ChapterSummary;
#[cfg(test)]
pub(crate) use summary::fixtures;
pub use summary::{
    AngleTotals, ClipStreamTally, ClipSummary, Disc, HIDDEN_STREAMS_NOTE, PlaylistSummary,
    StreamSummary,
};
