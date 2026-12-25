//! Results of a disc scan.

mod summary;

pub use crate::playlist::chapters::ChapterSummary;
pub use summary::{
    AngleTotals, ClipStreamTally, ClipSummary, Disc, HIDDEN_STREAMS_NOTE, PlaylistSummary,
    StreamSummary,
};
