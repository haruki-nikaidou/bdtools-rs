//! Video statistics per chapter.
//!
//! [`walk_chapters`] distributes the frame samples of a playlist's first video
//! stream over its chapters. The sums are floating-point and end up in the
//! report, so the order of the operations here is part of the output.

use std::collections::VecDeque;

use crate::ts::{TsStreamDiagnostics, bytes_to_f64};

/// Video statistics of one chapter, not rounded. Times are seconds on the
/// playlist's timeline, rates are bits per second, sizes are bytes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChapterSummary {
    /// Start of the chapter.
    pub time_in: f64,
    /// Seconds to the next chapter, or to the end of the playlist.
    pub length: f64,
    /// Average rate; 0 for a chapter without length.
    pub avg_rate: f64,
    /// Highest rate over one second.
    pub max_1sec_rate: f64,
    /// Start of the second with the highest rate.
    pub max_1sec_time: f64,
    /// Highest rate over five seconds.
    pub max_5sec_rate: f64,
    /// Start of the five seconds with the highest rate.
    pub max_5sec_time: f64,
    /// Highest rate over ten seconds.
    pub max_10sec_rate: f64,
    /// Start of the ten seconds with the highest rate.
    pub max_10sec_time: f64,
    /// Bytes per frame; 0 when no sample had a picture type.
    pub avg_frame_size: f64,
    /// Bytes of the largest frame.
    pub max_frame_size: f64,
    /// Time of the largest frame.
    pub max_frame_time: f64,
}

/// A clip of a playlist, as [`walk_chapters`] needs it.
#[derive(Debug, Clone, Copy)]
pub struct ChapterClip<'a> {
    /// Camera angle. Only clips of the main angle, 0, are counted.
    pub angle_index: i32,
    /// Where the playlist enters the clip, in seconds of the clip's timeline.
    pub time_in: f64,
    /// Where the clip starts, in seconds of the playlist's timeline.
    pub relative_time_in: f64,
    /// Samples of the first video stream in stream order; `None` when the clip
    /// was not measured or does not have the stream.
    pub diagnostics: Option<&'a [TsStreamDiagnostics]>,
}

/// Seconds as 100 ns ticks, truncated. The report formats times from ticks, so
/// it never rounds them. Out of range values saturate and NaN gives 0.
#[must_use]
pub fn seconds_to_ticks(seconds: f64) -> i64 {
    (seconds * 10_000_000.0) as i64
}

/// Finds the highest rate over a sliding span of time.
struct RateWindow {
    span: f64,
    /// Bits and seconds of the frames in the window, oldest first.
    frames: VecDeque<(f64, f64)>,
    bits: f64,
    seconds: f64,
    peak_rate: f64,
    peak_time: f64,
}

impl RateWindow {
    const fn new(span: f64) -> Self {
        Self {
            span,
            frames: VecDeque::new(),
            bits: 0.0,
            seconds: 0.0,
            peak_rate: 0.0,
            peak_time: 0.0,
        }
    }

    /// Adds a frame that ends at `position`. A window that has grown past its
    /// span is measured and then loses one frame, never more. A window that would
    /// start at or before 0 is not a candidate for the peak.
    fn push(&mut self, bits: f64, seconds: f64, position: f64) {
        self.frames.push_back((bits, seconds));
        self.bits += bits;
        self.seconds += seconds;
        if self.seconds > self.span {
            let rate = self.bits / self.seconds;
            let start = position - self.seconds;
            if rate > self.peak_rate && start > 0.0 {
                self.peak_rate = rate;
                self.peak_time = start;
            }
            if let Some((bits, seconds)) = self.frames.pop_front() {
                self.bits -= bits;
                self.seconds -= seconds;
            }
        }
    }
}

/// What is summed up over one chapter.
struct ChapterTotals {
    window_1sec: RateWindow,
    window_5sec: RateWindow,
    window_10sec: RateWindow,
    bits: f64,
    frame_count: u64,
    max_frame_size: f64,
    max_frame_time: f64,
}

impl ChapterTotals {
    const fn new() -> Self {
        Self {
            window_1sec: RateWindow::new(1.0),
            window_5sec: RateWindow::new(5.0),
            window_10sec: RateWindow::new(10.0),
            bits: 0.0,
            frame_count: 0,
            max_frame_size: 0.0,
            max_frame_time: 0.0,
        }
    }

    fn push(&mut self, sample: &TsStreamDiagnostics, position: f64) {
        let bits = bytes_to_f64(sample.bytes) * 8.0;
        self.bits += bits;
        if sample.tag.is_some() {
            self.frame_count += 1;
        }
        self.window_1sec.push(bits, sample.interval, position);
        self.window_5sec.push(bits, sample.interval, position);
        self.window_10sec.push(bits, sample.interval, position);
        if bits > self.max_frame_size * 8.0 {
            self.max_frame_size = bits / 8.0;
            self.max_frame_time = position;
        }
    }

    fn summary(&self, time_in: f64, length: f64) -> ChapterSummary {
        ChapterSummary {
            time_in,
            length,
            avg_rate: if length > 0.0 {
                self.bits / length
            } else {
                0.0
            },
            max_1sec_rate: self.window_1sec.peak_rate,
            max_1sec_time: self.window_1sec.peak_time,
            max_5sec_rate: self.window_5sec.peak_rate,
            max_5sec_time: self.window_5sec.peak_time,
            max_10sec_rate: self.window_10sec.peak_rate,
            max_10sec_time: self.window_10sec.peak_time,
            avg_frame_size: if self.frame_count > 0 {
                self.bits / bytes_to_f64(self.frame_count) / 8.0
            } else {
                0.0
            },
            max_frame_size: self.max_frame_size,
            max_frame_time: self.max_frame_time,
        }
    }
}

/// Sums up the samples of `clips` for each chapter. `chapters` are the start
/// times in seconds; the last chapter ends at `total_length`.
///
/// A chapter takes samples until one reaches its end, so that sample still
/// counts for it. Samples before a clip's `time_in` are skipped. The result has
/// one entry per chapter, whatever the times are.
#[must_use]
pub fn walk_chapters(
    chapters: &[f64],
    total_length: f64,
    clips: &[ChapterClip<'_>],
) -> Vec<ChapterSummary> {
    let mut samples = clips
        .iter()
        .filter(|clip| clip.angle_index == 0)
        .flat_map(|clip| {
            let samples = clip.diagnostics.unwrap_or_default();
            samples.iter().map(move |sample| (clip, sample))
        });
    // Not reset between chapters: one that starts late may find it past its end.
    let mut position = 0.0;

    let mut summaries = Vec::with_capacity(chapters.len());
    for (index, &start) in chapters.iter().enumerate() {
        let end = chapters.get(index + 1).copied().unwrap_or(total_length);
        let mut totals = ChapterTotals::new();
        while position < end
            && let Some((clip, sample)) = samples.next()
        {
            if sample.marker < clip.time_in {
                continue;
            }
            position = sample.marker - clip.time_in + clip.relative_time_in;
            totals.push(sample, position);
        }
        summaries.push(totals.summary(start, end - start));
    }
    summaries
}

#[cfg(test)]
mod tests;
