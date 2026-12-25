//! Frames that wait to be read.

use std::collections::VecDeque;

use super::super::SourceFrame;

/// How far the other frames may be ahead of a track that is encoded, in nanoseconds. Encoders keep
/// up to a few seconds back; a track that is behind by more has a gap or has ended.
const MAX_WAIT: i64 = 20_000_000_000;

/// Hands out frames in the order of the file. Encoded frames come later than the others that were
/// read with them, so they are put back into their place by time.
#[derive(Default)]
pub(super) struct FrameQueue {
    /// All copied tracks together: they are in order.
    copied: VecDeque<SourceFrame>,
    /// By track ID.
    encoded: Vec<(u64, VecDeque<SourceFrame>)>,
    finished: bool,
}

impl FrameQueue {
    /// A queue in which the tracks with these IDs are encoded.
    pub fn new(encoded: impl Iterator<Item = u64>) -> Self {
        Self {
            encoded: encoded.map(|tid| (tid, VecDeque::new())).collect(),
            ..Self::default()
        }
    }

    pub fn push(&mut self, frame: SourceFrame) {
        let mut encoded = self.encoded.iter_mut();
        match encoded.find(|(tid, _)| *tid == frame.tid) {
            Some((_, frames)) => frames.push_back(frame),
            None => self.copied.push_back(frame),
        }
    }

    /// Notes that no more frames come.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    /// Forgets the other tracks.
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.copied.retain(|frame| keep(frame.tid));
        self.encoded.retain(|&(tid, _)| keep(tid));
    }

    /// The next frame; `None` when more must be pushed first, or at the end.
    pub fn pop(&mut self) -> Option<SourceFrame> {
        let encoded = self.encoded.iter().map(|(_, frames)| frames);
        let queues = || std::iter::once(&self.copied).chain(encoded.clone());
        let heads = queues().enumerate();
        let heads = heads.filter_map(|(index, frames)| Some((frames.front()?.sort_ts, index)));
        let (time, index) = heads.min()?;
        if !self.finished && encoded.clone().any(VecDeque::is_empty) {
            let newest = queues().filter_map(|frames| Some(frames.back()?.sort_ts));
            if newest.max()?.saturating_sub(time) < MAX_WAIT {
                return None;
            }
        }
        match index.checked_sub(1) {
            None => self.copied.pop_front(),
            Some(index) => self.encoded[index].1.pop_front(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::writer::Frame;

    fn frame(tid: u64, sort_ts: i64) -> SourceFrame {
        SourceFrame {
            tid,
            sort_ts,
            frame: Frame {
                track: 0,
                timestamp: sort_ts,
                duration: None,
                keyframe: true,
                discardable: false,
                data: Vec::new(),
                additions: Vec::new(),
                discard_padding: None,
                codec_state: None,
            },
        }
    }

    fn drain(queue: &mut FrameQueue) -> Vec<(u64, i64)> {
        std::iter::from_fn(|| queue.pop())
            .map(|frame| (frame.tid, frame.sort_ts))
            .collect()
    }

    #[test]
    fn copied_frames_stay_in_the_order_of_the_file() {
        let mut queue = FrameQueue::new(std::iter::empty());
        let frames = [(0, 5), (1, 3), (0, 9), (1, 4)];
        for (tid, time) in frames {
            queue.push(frame(tid, time));
        }
        assert_eq!(drain(&mut queue), frames);
    }

    #[test]
    fn late_encoded_frames_get_their_place() {
        let mut queue = FrameQueue::new([1, 2].into_iter());
        for (tid, time) in [(0, 0), (2, 1), (0, 10), (2, 11), (0, 20)] {
            queue.push(frame(tid, time));
        }
        assert_eq!(drain(&mut queue), []);
        queue.push(frame(1, 0));
        queue.push(frame(1, 10));
        // Whether track 1 goes on at 15 or 30 is not known yet.
        let expected = [(0, 0), (1, 0), (2, 1), (0, 10), (1, 10)];
        assert_eq!(drain(&mut queue), expected);
        queue.finish();
        assert_eq!(drain(&mut queue), [(2, 11), (0, 20)]);
    }

    #[test]
    fn an_encoded_track_with_a_gap_does_not_stop_the_others() {
        let mut queue = FrameQueue::new([1].into_iter());
        queue.push(frame(0, 0));
        queue.push(frame(0, 5));
        queue.push(frame(0, MAX_WAIT + 4));
        assert_eq!(drain(&mut queue), [(0, 0)]);
        // A track that is not read is not waited for.
        queue.retain(|tid| tid == 0);
        assert_eq!(drain(&mut queue), [(0, 5), (0, MAX_WAIT + 4)]);
    }
}
