//! The Matroska container format.
//!
//! [`index`] finds the elements directly below the Segment, [`load`] reads one of them as a tree,
//! and [`cluster`] iterates over the blocks. The other modules are pure functions that read
//! values out of such trees.

pub mod attachments;
pub mod block;
pub mod chapters;
pub mod cluster;
pub mod compression;
pub mod cues;
pub mod index;
pub mod info;
pub mod load;
pub mod schema;
pub mod tags;
#[cfg(test)]
pub(crate) mod test_segment;
pub mod track;
