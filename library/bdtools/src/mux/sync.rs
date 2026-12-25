//! The way of a timestamp from the source to the output.

use super::options::{Sync, TrackOptions};
use crate::error::Error;
use crate::matroska::track;
use crate::matroska::writer::Frame;
use crate::source::SourceTrack;
use crate::timestamps_file::{self, TimestampMap};

/// Moves the frames of one track in time.
#[derive(Debug, Default)]
pub(super) struct Timeline {
    /// Timestamps by frame number, instead of those of the source.
    map: Option<TimestampMap>,
    sync: Option<Sync>,
    /// The number of the next frame.
    next_frame: u64,
    /// Where the source begins in the output, when it is appended.
    offset: i64,
}

impl Timeline {
    /// Reads the timestamp file if the options name one.
    pub fn load(track: &SourceTrack, options: &TrackOptions) -> Result<Self, Error> {
        let mut map = options
            .timestamps
            .as_deref()
            .map(timestamps_file::load)
            .transpose()?;
        if let Some(map) = map.as_mut().filter(|map| map.needs_frame_duration()) {
            let duration = options
                .default_duration
                .or_else(|| track::default_duration(&track.entry))
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "the timestamp file for track {} needs the duration of a frame, which is \
                         not known",
                        track.tid
                    ))
                })?;
            map.set_frame_duration(duration);
        }
        Ok(Self {
            map,
            sync: options.sync,
            next_frame: 0,
            offset: 0,
        })
    }

    /// Goes on after the timeline of the track before, whose end is `offset`. A timestamp file is
    /// for all sources of a track.
    pub fn follow(&mut self, before: &mut Self, offset: u64) {
        if self.map.is_none() && before.map.is_some() {
            self.map = before.map.take();
            self.next_frame = before.next_frame;
            self.offset = before.offset;
            self.sync = self.sync.or(before.sync);
        } else {
            self.offset = i64::try_from(offset).unwrap_or(i64::MAX);
        }
    }

    /// Changes the times of the next frame and returns by how much it moved.
    pub fn apply(&mut self, frame: &mut Frame) -> i64 {
        let before = frame.timestamp;
        if let Some(map) = &self.map {
            let (timestamp, duration) = map.get(self.next_frame);
            frame.timestamp = timestamp;
            frame.duration = duration.or(frame.duration);
        }
        self.next_frame += 1;
        if let Some(sync) = self.sync {
            frame.timestamp = sync.timestamp(frame.timestamp);
            frame.duration = frame.duration.map(|duration| sync.duration(duration));
        }
        frame.timestamp = frame.timestamp.saturating_add(self.offset);
        frame.timestamp.saturating_sub(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mux::options::parse;

    fn frame(timestamp: i64, duration: Option<u64>) -> Frame {
        Frame {
            track: 0,
            timestamp,
            duration,
            keyframe: true,
            discardable: false,
            data: Vec::new(),
            additions: Vec::new(),
            discard_padding: None,
            codec_state: None,
        }
    }

    fn apply(timeline: &mut Timeline, timestamp: i64) -> (i64, Option<u64>, i64) {
        let mut frame = frame(timestamp, Some(10));
        let moved = timeline.apply(&mut frame);
        (frame.timestamp, frame.duration, moved)
    }

    #[test]
    fn the_file_comes_first_and_the_correction_second() {
        let sync = parse::sync("1,2").unwrap();
        let file = std::env::temp_dir().join(format!("bdtools-sync-{}", std::process::id()));
        std::fs::write(&file, "# timestamp format v2\n0\n3\n").unwrap();
        let map = timestamps_file::load(&file).unwrap();
        std::fs::remove_file(&file).unwrap();

        let mut plain = Timeline::default();
        assert_eq!(apply(&mut plain, 7), (7, Some(10), 0));
        let mut synced = Timeline {
            sync: Some(sync),
            ..Timeline::default()
        };
        assert_eq!(apply(&mut synced, 7), (1_000_014, Some(20), 1_000_007));
        let mut both = Timeline {
            map: Some(map),
            sync: Some(sync),
            ..Timeline::default()
        };
        let duration = Some(6_000_000);
        assert_eq!(apply(&mut both, 7), (1_000_000, duration, 999_993));
        assert_eq!(apply(&mut both, 8), (7_000_000, duration, 6_999_992));

        // An appended source goes on where the one before ends, or in its timestamp file.
        let mut appended = Timeline::default();
        appended.follow(&mut plain, 100);
        assert_eq!(apply(&mut appended, 7), (107, Some(10), 100));
        let mut appended = Timeline::default();
        appended.follow(&mut both, 100);
        assert_eq!(apply(&mut appended, 0).0, 13_000_000);
    }
}
