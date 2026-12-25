//! The Matroska container format.
//!
//! [`index`] finds the elements directly below the Segment, [`load`] reads one of them as a tree,
//! [`cluster`] iterates over the blocks, and [`writer`] writes new files. The other modules are
//! pure functions that read values out of such trees.

pub mod attachments;
pub mod block;
pub mod chapters;
pub mod cluster;
pub mod compression;
pub mod cues;
pub mod index;
pub mod info;
pub mod load;
pub mod rewrite;
pub mod schema;
pub mod tags;
#[cfg(test)]
pub(crate) mod test_segment;
pub mod track;
pub mod writer;
