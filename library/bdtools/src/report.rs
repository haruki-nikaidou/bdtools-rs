//! How the library talks to its front-end while it works.

/// Receives messages and progress; the library itself never prints.
pub trait Reporter {
    fn info(&mut self, msg: &str);
    fn warn(&mut self, msg: &str);
    fn progress(&mut self, done: u64, total: u64);

    /// How many pictures of the first video track that is encoded are done. Called before
    /// [`progress`](Self::progress), but only when a video track is encoded.
    fn encoded_frames(&mut self, _count: u64) {}
}
