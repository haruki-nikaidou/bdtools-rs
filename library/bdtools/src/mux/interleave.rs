//! Takes the frames of all inputs in the order of their time.

use std::collections::HashMap;

use super::append::ParameterSets;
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
    /// An appended track begins where its output track ends, instead of where all tracks of the
    /// input before end.
    pub follows_track: bool,
    /// Goes into the frames, when the TrackEntry has other settings.
    pub settings: Option<ParameterSets>,
    /// A frame in front of the start was dropped.
    dropped: bool,
}

impl Feed {
    pub fn new(track: usize, timeline: Timeline) -> Self {
        Self {
            track,
            timeline,
            follows_track: false,
            settings: None,
            dropped: false,
        }
    }
}

/// An input that is being read.
pub(super) struct Link {
    /// The index of the input in the job.
    pub input: usize,
    /// The input in messages.
    pub name: String,
    pub source: Box<dyn Source>,
    /// By track ID. The source delivers no other tracks.
    pub feeds: HashMap<u64, Feed>,
}

/// An input and those that are appended to it.
#[derive(Default)]
pub(super) struct Chain {
    links: Vec<Link>,
    /// The index of the input that is being read.
    current: usize,
    /// The ends of the output tracks so far, in nanoseconds.
    ends: HashMap<usize, u64>,
}

/// An input that was reached and goes on after another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Appended {
    pub input: usize,
    /// Where the inputs before it end, in nanoseconds.
    end: u64,
    /// Where its tracks begin, if that is not the same, by output track.
    track_starts: HashMap<usize, u64>,
}

impl Appended {
    /// Where the input begins for something that goes with an output track.
    pub fn start(&self, track: usize) -> u64 {
        self.track_starts.get(&track).copied().unwrap_or(self.end)
    }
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
    appended: Vec<Appended>,
}

impl Interleaver {
    pub fn new(chains: Vec<Chain>, reporter: &mut dyn Reporter) -> Result<Self, Error> {
        let mut interleaver = Self {
            pending: Vec::with_capacity(chains.len()),
            chains,
            appended: Vec::new(),
        };
        for chain in &mut interleaver.chains {
            let first = chain.next(&mut interleaver.appended, reporter)?;
            interleaver.pending.push(first);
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
        let next = self.chains[index].next(&mut self.appended, reporter)?;
        Ok(std::mem::replace(&mut self.pending[index], next))
    }

    /// The appended inputs that were reached since the last call. None of their frames was handed
    /// out yet.
    pub fn take_appended(&mut self) -> Vec<Appended> {
        std::mem::take(&mut self.appended)
    }

    /// Whether all frames of a chain were handed out.
    pub fn has_ended(&self, chain: usize) -> bool {
        self.pending[chain].is_none()
    }

    /// The number of pictures that were encoded for the first chain with a video track that is
    /// encoded.
    pub fn encoded_frames(&self) -> Option<u64> {
        self.chains.iter().find_map(|chain| {
            let counts = chain.links.iter().map(|link| link.source.encoded_frames());
            counts.flatten().reduce(|sum, count| sum + count)
        })
    }

    /// The bytes that were read and the size of all inputs.
    pub fn position(&self) -> (u64, u64) {
        let links = self.chains.iter().flat_map(|chain| &chain.links);
        let positions = links.map(|link| link.source.position());
        positions.fold((0, 0), |(done, total), (link_done, link_total)| {
            (done + link_done, total + link_total)
        })
    }
}

impl Chain {
    /// Adds an input after the ones that are there.
    pub fn push(&mut self, link: Link) {
        self.links.push(link);
    }

    /// The next frame. Reports the inputs that begin.
    fn next(
        &mut self,
        appended: &mut Vec<Appended>,
        reporter: &mut dyn Reporter,
    ) -> Result<Option<Timed>, Error> {
        while let Some(link) = self.links.get_mut(self.current) {
            if let Some(next) = link.next(reporter)? {
                let frame = &next.frame;
                // Only frames from the start on are handed out.
                let start = u64::try_from(frame.timestamp).unwrap_or(0);
                let end = self.ends.entry(frame.track).or_default();
                *end = (*end).max(start.saturating_add(frame.duration.unwrap_or(0)));
                return Ok(Some(next));
            }
            self.current += 1;
            appended.extend(self.begin_link());
        }
        Ok(None)
    }

    /// Places the input that has become the current one after those before.
    fn begin_link(&mut self) -> Option<Appended> {
        let (before, rest) = self.links.split_at_mut(self.current);
        let (before, link) = (before.last_mut()?, rest.first_mut()?);
        let end = self.ends.values().copied().max().unwrap_or(0);
        let mut track_starts = HashMap::new();
        for feed in link.feeds.values_mut() {
            let track_end = self.ends.get(&feed.track).copied();
            let start = match track_end.filter(|_| feed.follows_track) {
                Some(track_end) => {
                    track_starts.insert(feed.track, track_end);
                    track_end
                }
                None => end,
            };
            let mut others = before.feeds.values_mut();
            match others.find(|other| other.track == feed.track) {
                Some(other) => feed.timeline.follow(&mut other.timeline, start),
                None => feed.timeline.follow(&mut Timeline::default(), start),
            }
        }
        Some(Appended {
            input: link.input,
            end,
            track_starts,
        })
    }
}

impl Link {
    /// The next frame that is not in front of the start of the output.
    fn next(&mut self, reporter: &mut dyn Reporter) -> Result<Option<Timed>, Error> {
        loop {
            let next = self.source.read();
            if !matches!(next, Ok(Some(_))) {
                for warning in self.source.take_warnings() {
                    reporter.warn(&format!("{}: {warning}", self.name));
                }
            }
            let next = match next {
                Ok(next) => next,
                // Unlike a damaged input, this does not get better by keeping what is there.
                Err(err @ (Error::Cancelled | Error::Encode(_))) => return Err(err),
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
            if let Some(settings) = &feed.settings {
                settings.apply(&mut next.frame)?;
            }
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
        let mut chain = Chain::default();
        chain.push(link(first, frames, sync, error));
        chain
    }

    fn link(first: usize, frames: Vec<(u64, i64)>, sync: &str, error: Option<Error>) -> Link {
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
        Link {
            input: first,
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

    /// Three links with the output tracks 0 and 1. The frames last 0 ns, so a track ends with its
    /// last timestamp.
    fn appended_links(follows_track: bool) -> Chain {
        let mut chain = Chain::default();
        for (input, frames) in [
            vec![(0, 0), (1, 5), (0, 10), (1, 25)],
            vec![],
            vec![(0, 0), (1, 1), (0, 2)],
        ]
        .into_iter()
        .enumerate()
        {
            let mut link = link(0, frames, "0", None);
            link.input = input;
            for feed in link.feeds.values_mut() {
                feed.follows_track = follows_track;
            }
            chain.push(link);
        }
        chain
    }

    #[test]
    fn appended_inputs_begin_where_the_ones_before_end() {
        for (follows_track, expected, starts) in [
            (false, [(0, 25), (1, 26), (0, 27)], [25, 25]),
            (true, [(0, 10), (1, 26), (0, 12)], [10, 25]),
        ] {
            let mut warnings = Warnings::default();
            let chains = vec![appended_links(follows_track)];
            let mut frames = Interleaver::new(chains, &mut warnings).unwrap();
            assert!(frames.take_appended().is_empty());
            let mut order = Vec::new();
            let mut appended = Vec::new();
            while let Some(timed) = frames.next(&mut warnings).unwrap() {
                order.push((timed.frame.track, timed.frame.timestamp));
                appended.extend(frames.take_appended());
            }
            assert_eq!(order[..4], [(0, 0), (1, 5), (0, 10), (1, 25)]);
            assert_eq!(order[4..], expected);
            let inputs: Vec<usize> = appended.iter().map(|appended| appended.input).collect();
            assert_eq!(inputs, [1, 2]);
            assert_eq!([0, 1].map(|track| appended[1].start(track)), starts);
            assert_eq!(appended[1].start(9), 25);
            assert!(frames.has_ended(0));
            assert_eq!(frames.position(), (0, 3));
        }
    }
}
