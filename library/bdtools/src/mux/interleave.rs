//! Takes the frames of all inputs in the order of their time.

use std::collections::HashMap;

use super::sync::Timeline;
use crate::error::Error;
use crate::matroska::writer::Frame;
use crate::report::Reporter;
use crate::source::Source;

/// What happens to the frames of one track of a source.
pub(super) struct Feed {
    /// The index of the output track.
    pub track: usize,
    pub timeline: Timeline,
    /// A frame in front of the start was dropped.
    pub dropped: bool,
}

impl Feed {
    pub fn new(track: usize, timeline: Timeline) -> Self {
        Self {
            track,
            timeline,
            dropped: false,
        }
    }
}

/// An input that is being read.
pub(super) struct Chain {
    /// The input in messages.
    pub name: String,
    pub source: Box<dyn Source>,
    /// By track ID. The source delivers no other tracks.
    pub feeds: HashMap<u64, Feed>,
}

/// A frame for the output with the time that decides its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Timed {
    pub sort_ts: i64,
    pub frame: Frame,
}

/// Holds one frame per chain and always hands out the earliest one.
pub(super) struct Interleaver {
    chains: Vec<Chain>,
    pending: Vec<Option<Timed>>,
}

impl Interleaver {
    pub fn new(chains: Vec<Chain>, reporter: &mut dyn Reporter) -> Result<Self, Error> {
        let mut interleaver = Self {
            pending: Vec::with_capacity(chains.len()),
            chains,
        };
        for chain in &mut interleaver.chains {
            interleaver.pending.push(chain.next(reporter)?);
        }
        Ok(interleaver)
    }

    /// The next frame; `None` when all chains have ended.
    pub fn next(&mut self, reporter: &mut dyn Reporter) -> Result<Option<Timed>, Error> {
        let pending = self.pending.iter().enumerate();
        let times = pending.filter_map(|(index, timed)| Some((timed.as_ref()?.sort_ts, index)));
        let Some((_, index)) = times.min() else {
            return Ok(None);
        };
        let next = self.chains[index].next(reporter)?;
        Ok(std::mem::replace(&mut self.pending[index], next))
    }

    /// Whether all frames of a chain were handed out.
    pub fn has_ended(&self, chain: usize) -> bool {
        self.pending[chain].is_none()
    }

    /// The bytes that were read and the size of all inputs.
    pub fn position(&self) -> (u64, u64) {
        let positions = self.chains.iter().map(|chain| chain.source.position());
        positions.fold((0, 0), |(done, total), (chain_done, chain_total)| {
            (done + chain_done, total + chain_total)
        })
    }
}

impl Chain {
    /// The next frame that is not in front of the start of the output.
    fn next(&mut self, reporter: &mut dyn Reporter) -> Result<Option<Timed>, Error> {
        loop {
            let next = match self.source.read() {
                Ok(next) => next,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(err) => {
                    reporter.warn(&format!(
                        "{}: the rest of the file is left out: {err}",
                        self.name
                    ));
                    return Ok(None);
                }
            };
            let Some(mut next) = next else {
                return Ok(None);
            };
            let Some(feed) = self.feeds.get_mut(&next.tid) else {
                continue;
            };
            let moved = feed.timeline.apply(&mut next.frame);
            if next.frame.timestamp < 0 {
                if !feed.dropped {
                    feed.dropped = true;
                    reporter.warn(&format!(
                        "{}: frames of track {} would start before 0 and are left out",
                        self.name, next.tid
                    ));
                }
                continue;
            }
            next.frame.track = feed.track;
            return Ok(Some(Timed {
                // Frames that move keep their distance to the frames of other inputs.
                sort_ts: next.sort_ts.saturating_add(moved),
                frame: next.frame,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mux::options::{TrackOptions, parse};
    use crate::source::{ContainerInfo, SourceFrame, SourceTrack};

    /// Delivers frames of two tracks, then an error if there is one.
    struct Script {
        frames: std::vec::IntoIter<(u64, i64)>,
        error: Option<Error>,
        container: ContainerInfo,
    }

    impl Source for Script {
        fn container(&self) -> &ContainerInfo {
            &self.container
        }
        fn tracks(&self) -> &[SourceTrack] {
            &[]
        }
        fn select(&mut self, _: &[u64]) -> Result<(), Error> {
            Ok(())
        }
        fn read(&mut self) -> Result<Option<SourceFrame>, Error> {
            let Some((tid, timestamp)) = self.frames.next() else {
                return self.error.take().map_or(Ok(None), Err);
            };
            Ok(Some(SourceFrame {
                tid,
                sort_ts: timestamp,
                frame: Frame {
                    track: 0,
                    timestamp,
                    duration: None,
                    keyframe: true,
                    discardable: false,
                    data: Vec::new(),
                    additions: Vec::new(),
                    discard_padding: None,
                    codec_state: None,
                },
            }))
        }
        fn position(&self) -> (u64, u64) {
            (0, 1)
        }
    }

    #[derive(Default)]
    struct Warnings(Vec<String>);

    impl Reporter for Warnings {
        fn info(&mut self, _: &str) {}
        fn warn(&mut self, msg: &str) {
            self.0.push(msg.to_owned());
        }
        fn progress(&mut self, _: u64, _: u64) {}
    }

    /// The tracks 0 and 1 of the source become the output tracks `first` and `first + 1`. `sync`
    /// is for track 1.
    fn chain(first: usize, frames: Vec<(u64, i64)>, sync: &str, error: Option<Error>) -> Chain {
        let track = SourceTrack {
            tid: 1,
            kind: crate::matroska::track::TrackKind::Audio,
            supported: true,
            codec_id: String::new(),
            codec_label: String::new(),
            entry: crate::ebml::Element::master(crate::matroska::schema::ids::TRACK_ENTRY, vec![]),
            uid: None,
            language: None,
            name: None,
            flags: Vec::new(),
            properties: Vec::new(),
        };
        let options = TrackOptions {
            sync: Some(parse::sync(sync).unwrap()),
            ..TrackOptions::default()
        };
        let synced = Timeline::load(&track, &options).unwrap();
        Chain {
            name: format!("input {first}"),
            source: Box::new(Script {
                frames: frames.into_iter(),
                error,
                container: ContainerInfo::default(),
            }),
            feeds: HashMap::from([
                (0, Feed::new(first, Timeline::default())),
                (1, Feed::new(first + 1, synced)),
            ]),
        }
    }

    fn drain(chains: Vec<Chain>) -> (Vec<(usize, i64)>, Vec<String>) {
        let mut warnings = Warnings::default();
        let mut frames = Interleaver::new(chains, &mut warnings).unwrap();
        let mut order = Vec::new();
        while let Some(timed) = frames.next(&mut warnings).unwrap() {
            order.push((timed.frame.track, timed.frame.timestamp));
        }
        (order, warnings.0)
    }

    #[test]
    fn the_earliest_frame_comes_first_and_ties_go_to_the_first_input() {
        // Frames of one source keep their order, whatever their times are.
        let first = chain(0, vec![(0, 0), (0, 40), (0, 20), (0, 60)], "0", None);
        let second = chain(2, vec![(0, 0), (0, 30), (0, 60)], "0", None);
        let (order, warnings) = drain(vec![first, second]);
        assert_eq!(
            order,
            [(0, 0), (2, 0), (2, 30), (0, 40), (0, 20), (0, 60), (2, 60)]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn moved_frames_are_placed_by_their_new_time() {
        let ms = 1_000_000;
        let first = chain(0, vec![(0, 0), (0, 2 * ms), (0, 4 * ms)], "0", None);
        let second = chain(2, vec![(1, 0), (1, ms)], "3", None);
        let (order, _) = drain(vec![first, second]);
        assert_eq!(
            order,
            [(0, 0), (0, 2 * ms), (3, 3 * ms), (0, 4 * ms), (3, 4 * ms)]
        );
    }

    #[test]
    fn early_frames_and_unknown_tracks_are_left_out() {
        let ms = 1_000_000;
        let frames = vec![(1, 0), (0, 0), (1, ms), (9, 0), (1, 2 * ms)];
        let (order, warnings) = drain(vec![chain(0, frames, "-2", None)]);
        assert_eq!(order, [(0, 0), (1, 0)]);
        assert_eq!(warnings.len(), 1, "one warning per track: {warnings:?}");
    }

    #[test]
    fn a_damaged_input_ends_with_a_warning_and_the_others_go_on() {
        let error = Error::Matroska("broken".to_owned());
        let first = chain(0, vec![(0, 0)], "0", Some(error));
        let second = chain(2, vec![(0, 0), (0, 5)], "0", None);
        let (order, warnings) = drain(vec![first, second]);
        assert_eq!(order, [(0, 0), (2, 0), (2, 5)]);
        assert!(warnings[0].contains("input 0") && warnings[0].contains("broken"));
        let cancelled = chain(0, vec![], "0", Some(Error::Cancelled));
        let result = Interleaver::new(vec![cancelled], &mut Warnings::default());
        assert!(matches!(result, Err(Error::Cancelled)));
    }
}
