//! Codec scanners: read from an access unit what the disc metadata does not tell
//! about a stream.
//!
//! The scanners share one signature, whether they use all of it or not. They never
//! fail: what they cannot read leaves the stream as it is.

pub mod aac;
pub mod ac3;
pub mod lpcm;
pub mod mpa;
