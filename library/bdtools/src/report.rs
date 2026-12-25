//! How the library talks to its front-end while it works.

/// Receives messages and progress; the library itself never prints.
pub trait Reporter {
    fn info(&mut self, msg: &str);
    fn warn(&mut self, msg: &str);
    fn progress(&mut self, done: u64, total: u64);
}
