//! What an operation needs from its front-end besides the job itself.

use std::sync::atomic::AtomicBool;

use crate::lang::Tables;
use crate::rng::UidSource;

/// The names written as MuxingApp and WritingApp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub muxing_app: String,
    pub writing_app: String,
}

impl Default for AppInfo {
    fn default() -> Self {
        let name = concat!("bdtools v", env!("CARGO_PKG_VERSION"));
        Self {
            muxing_app: name.to_owned(),
            writing_app: name.to_owned(),
        }
    }
}

impl AppInfo {
    /// Records in the muxing application that FFmpeg read an input. Further calls change nothing.
    pub fn add_libavformat(&mut self, (major, minor, micro): (u32, u32, u32)) {
        let suffix = format!(" (libavformat {major}.{minor}.{micro})");
        if !self.muxing_app.ends_with(&suffix) {
            self.muxing_app.push_str(&suffix);
        }
    }
}

/// The environment of one operation.
#[derive(Debug)]
pub struct Context<'a> {
    pub langs: &'a Tables,
    pub uids: UidSource,
    /// Becomes true when the operation should stop early.
    pub cancel: &'a AtomicBool,
    /// The time to write into files; `None` leaves dates out.
    pub now: Option<jiff::Timestamp>,
    pub app: AppInfo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libavformat_is_named_once() {
        let mut app = AppInfo::default();
        let plain = app.writing_app.clone();
        app.add_libavformat((63, 1, 100));
        app.add_libavformat((63, 1, 100));
        assert_eq!(app.muxing_app, format!("{plain} (libavformat 63.1.100)"));
        assert_eq!(app.writing_app, plain);
    }
}
