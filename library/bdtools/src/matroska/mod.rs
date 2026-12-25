//! The Matroska container format.
//!
//! [`index`] finds the elements directly below the Segment, [`load`] reads one of them as a tree,
//! and [`cluster`] iterates over the blocks. The other modules are pure functions that read
//! values out of such trees.

pub mod block;
pub mod cluster;
pub mod index;
pub mod load;
pub mod schema;
#[cfg(test)]
mod test_segment;
