//! Bitmap and text subtitle streams.

use std::collections::BTreeMap;

use super::TsStreamBase;

/// State of the presentation graphics composition that captions are counted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PgsFrame {
    /// A composition object opened the frame.
    pub started: bool,
    /// That object is shown even when subtitles are off.
    pub forced: bool,
    /// The display set of the frame has ended.
    pub finished: bool,
}

/// A presentation or interactive graphics stream. New ones are variable bit
/// rate.
#[derive(Debug, Clone, PartialEq)]
pub struct TsGraphicsStream {
    /// Members common to all kinds.
    pub base: TsStreamBase,
    /// Width of the video plane in pixels.
    pub width: i32,
    /// Height of the video plane in pixels.
    pub height: i32,
    /// Number of captions that are not forced.
    pub captions: i32,
    /// Number of forced captions.
    pub forced_captions: i32,
    /// The composition seen last. It outlives the access unit because the objects
    /// it shows arrive in later ones.
    pub last_frame: PgsFrame,
    /// First frame of every composition number seen.
    pub caption_ids: BTreeMap<i32, PgsFrame>,
}

impl Default for TsGraphicsStream {
    fn default() -> Self {
        Self {
            base: TsStreamBase {
                is_vbr: true,
                ..TsStreamBase::default()
            },
            width: 0,
            height: 0,
            captions: 0,
            forced_captions: 0,
            last_frame: PgsFrame::default(),
            caption_ids: BTreeMap::new(),
        }
    }
}

impl TsGraphicsStream {
    /// The same stream before any packet was counted; see
    /// [`TsStreamBase::reset_copy`]. The caption state is kept.
    #[must_use]
    pub fn ts_clone(&self) -> Self {
        // All fields are listed so that a new one forces a decision here.
        Self {
            base: self.base.reset_copy(),
            width: self.width,
            height: self.height,
            captions: self.captions,
            forced_captions: self.forced_captions,
            last_frame: self.last_frame,
            caption_ids: self.caption_ids.clone(),
        }
    }
}

/// A text subtitle stream. New ones are variable bit rate and count as
/// initialized, because no scanner reads them.
#[derive(Debug, Clone, PartialEq)]
pub struct TsTextStream {
    /// Members common to all kinds.
    pub base: TsStreamBase,
}

impl Default for TsTextStream {
    fn default() -> Self {
        Self {
            base: TsStreamBase {
                is_vbr: true,
                is_initialized: true,
                ..TsStreamBase::default()
            },
        }
    }
}

impl TsTextStream {
    /// The same stream before any packet was counted; see
    /// [`TsStreamBase::reset_copy`].
    #[must_use]
    pub fn ts_clone(&self) -> Self {
        Self {
            base: self.base.reset_copy(),
        }
    }
}
