//! Decides where the output is split. Nothing here does IO.
//!
//! The frames of the inputs are divided into parts. A part begins with a keyframe of the leading
//! track, the first video track or else the first audio track. Frames of other tracks that come
//! before that keyframe in time may still follow it, so the next part is collected for a while
//! before the output changes over to it.

use std::collections::VecDeque;

use super::options::{ChapterSplit, PartRange, SplitSpec};
use crate::ebml::Element;
use crate::matroska::chapters::{atoms, editions, time_start};

/// How far the inputs have to get beyond the start of a part, in nanoseconds, before no more
/// frames of the part before it are expected. All inputs are read in the order of time, but inside
/// one file the tracks are only roughly in step.
const SETTLING_TIME: i64 = 1_000_000_000;

/// What is known about a frame when it has to be placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Position {
    /// The index of the output track.
    pub track: usize,
    pub keyframe: bool,
    /// Nanoseconds.
    pub timestamp: u64,
    pub sort_ts: i64,
}

/// Where a frame goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Route {
    /// The output changes over to this part, the next one so far, before the frame is placed.
    pub switch_before: Option<Part>,
    /// The frame belongs to the next part and waits with it.
    pub to_next: bool,
    /// The output changes over to this part, the next one, after the frame was placed.
    pub switch_after: Option<Part>,
}

/// What happens to the frames of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    /// A new output file.
    NewFile,
    /// The output file of the last part that was kept.
    SameFile,
    /// They are left out.
    Nothing,
}

/// A part that begins at a keyframe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Part {
    /// The timestamp of the keyframe.
    pub start: u64,
    pub target: Target,
}

/// The state of the division.
#[derive(Debug)]
pub(super) struct Splitter {
    rule: Rule,
    /// The track whose keyframes begin parts.
    leader: usize,
    /// The number of output files there may still be.
    files_left: u32,
    /// The frames of the leading track so far.
    leading_frames: u64,
    /// Frames were placed already, so that a new part would not be the first one.
    started: bool,
    /// The start of the current output file.
    file_start: u64,
    next: Option<Part>,
}

#[derive(Debug)]
enum Rule {
    Size(u64),
    Duration(u64),
    /// Times in ascending order. Each one takes the first keyframe that is not in front of it, and
    /// a keyframe is taken once.
    Timestamps(VecDeque<u64>),
    /// Like `Timestamps`, with frame numbers.
    Frames(VecDeque<u64>),
    /// Like `Timestamps`, with the start times of chapters.
    Chapters {
        selection: ChapterSplit,
        /// The number of chapters that are known.
        count: usize,
        starts: VecDeque<u64>,
    },
    Ranges {
        ranges: Vec<PartRange>,
        unit: Unit,
        /// The range that is being kept.
        current: Option<usize>,
        /// The last range that was kept.
        last: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Time,
    Frames,
}

impl Splitter {
    /// `chapters` is the Chapters element that is known so far.
    pub fn new(
        spec: &SplitSpec,
        max_files: Option<u32>,
        leader: usize,
        chapters: &Element,
    ) -> Self {
        let ranges = |ranges: &[PartRange], unit| {
            // Nothing is in front of these positions.
            let first_position = match unit {
                Unit::Time => 0,
                Unit::Frames => 1,
            };
            let first = ranges.first();
            let begins = first.is_some_and(|first| first.start.unwrap_or(0) <= first_position);
            let current = begins.then_some(0);
            Rule::Ranges {
                ranges: ranges.to_vec(),
                unit,
                current,
                last: current,
            }
        };
        let rule = match spec {
            SplitSpec::Size(size) => Rule::Size(*size),
            SplitSpec::Duration(duration) => Rule::Duration(*duration),
            SplitSpec::Timestamps(times) => Rule::Timestamps(times.iter().copied().collect()),
            SplitSpec::Frames(numbers) => Rule::Frames(numbers.iter().copied().collect()),
            SplitSpec::Chapters(selection) => Rule::Chapters {
                selection: selection.clone(),
                count: 0,
                starts: VecDeque::new(),
            },
            SplitSpec::Parts(parts) => ranges(parts, Unit::Time),
            SplitSpec::PartsFrames(parts) => ranges(parts, Unit::Frames),
        };
        let mut splitter = Self {
            rule,
            leader,
            files_left: max_files.unwrap_or(u32::MAX),
            leading_frames: 0,
            started: false,
            file_start: 0,
            next: None,
        };
        if splitter.starts_with_file() {
            splitter.files_left -= 1;
        }
        splitter.add_chapters(chapters);
        splitter
    }

    /// Whether the first frames are kept.
    pub fn starts_with_file(&self) -> bool {
        !matches!(self.rule, Rule::Ranges { current: None, .. })
    }

    /// Adds chapters that became known later. They are behind the ones before.
    pub fn add_chapters(&mut self, chapters: &Element) {
        if let Rule::Chapters {
            selection,
            count,
            starts,
        } = &mut self.rule
        {
            starts.extend(chapter_starts(selection, chapters, *count + 1));
            *count += chapter_count(chapters);
        }
    }

    /// Places the next frame. `file_size` tells the size of the file that the frame would go to if
    /// nothing was split.
    pub fn route(&mut self, frame: &Position, file_size: impl FnOnce() -> u64) -> Route {
        let mut route = Route {
            switch_before: None,
            to_next: false,
            switch_after: None,
        };
        let is_leading = frame.track == self.leader;
        if is_leading {
            self.leading_frames += 1;
            if frame.keyframe
                && let Some(target) = self.target(frame.timestamp, file_size)
            {
                if target == Target::NewFile {
                    self.files_left -= 1;
                    self.file_start = frame.timestamp;
                }
                route.switch_before = self.next.replace(Part {
                    start: frame.timestamp,
                    target,
                });
            }
        }
        if !self.started {
            self.started = true;
            if self.next.is_none() {
                self.file_start = frame.timestamp;
            }
        }
        if let Some(next) = self.next {
            route.to_next = is_leading || frame.timestamp >= next.start;
            let settled = i64::try_from(next.start)
                .unwrap_or(i64::MAX)
                .saturating_add(SETTLING_TIME);
            if frame.sort_ts >= settled {
                route.switch_after = self.next.take();
            }
        }
        route
    }

    /// The part that is still open when the inputs end.
    pub fn take_next(&mut self) -> Option<Part> {
        self.next.take()
    }

    /// What a part would be that begins with a keyframe, or `None` when the current one goes on.
    fn target(&mut self, timestamp: u64, file_size: impl FnOnce() -> u64) -> Option<Target> {
        let number = self.leading_frames;
        // Frames of other tracks may be in front of the first keyframe.
        let may_split = number > 1 && self.files_left > 0;
        let split = match &mut self.rule {
            Rule::Size(size) => may_split && file_size() >= *size,
            Rule::Duration(duration) => timestamp.saturating_sub(self.file_start) >= *duration,
            Rule::Timestamps(times) | Rule::Chapters { starts: times, .. } => {
                // The start is not a place to split.
                while times.front() == Some(&0) {
                    times.pop_front();
                }
                may_split && take_reached(times, timestamp)
            }
            Rule::Frames(numbers) => may_split && take_reached(numbers, number),
            Rule::Ranges {
                ranges,
                unit,
                current,
                last,
            } => {
                let position = match unit {
                    Unit::Time => timestamp,
                    Unit::Frames => number,
                };
                let found = ranges.iter().position(|range| {
                    range.start.unwrap_or(0) <= position
                        && range.end.is_none_or(|end| position < end)
                });
                if found == *current {
                    return None;
                }
                *current = found;
                let Some(found) = found else {
                    return Some(Target::Nothing);
                };
                // Ranges in between may have had no keyframe.
                let joins = last.is_some_and(|last| {
                    let mut since = ranges[last + 1..=found].iter();
                    since.all(|range| range.join_previous) || self.files_left == 0
                });
                *last = Some(found);
                return Some(if joins {
                    Target::SameFile
                } else {
                    Target::NewFile
                });
            }
        };
        (split && may_split).then_some(Target::NewFile)
    }
}

/// Removes the first item when it is reached.
fn take_reached(points: &mut VecDeque<u64>, position: u64) -> bool {
    let reached = points.front().is_some_and(|&point| point <= position);
    if reached {
        points.pop_front();
    }
    reached
}

/// The start times of the chapters that `selection` names, ascending. Only the chapters on the top
/// level of all editions count. The first one of `chapters` has the number `first_number`.
fn chapter_starts(selection: &ChapterSplit, chapters: &Element, first_number: usize) -> Vec<u64> {
    let mut starts: Vec<u64> = editions(chapters)
        .flat_map(atoms)
        .filter_map(time_start)
        .collect();
    starts.sort_unstable();
    let is_selected = |number: usize| match selection {
        ChapterSplit::All => true,
        ChapterSplit::Numbers(numbers) => numbers.iter().any(|&wanted| wanted as usize == number),
    };
    let numbered = (first_number..).zip(starts);
    numbered
        .filter_map(|(number, start)| is_selected(number).then_some(start))
        .collect()
}

/// The number of chapters on the top level of all editions.
pub(super) fn chapter_count(chapters: &Element) -> usize {
    editions(chapters).flat_map(atoms).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::schema::ids;

    const S: u64 = 1_000_000_000;

    /// Feeds one keyframe of track 0 per second with `size` bytes each, and returns the parts.
    fn parts(splitter: &mut Splitter, seconds: u64, size: u64) -> Vec<(u64, Target)> {
        let mut parts = Vec::new();
        let mut file_size = 0;
        for second in 0..seconds {
            let route = splitter.route(&key(0, second * S), || file_size);
            assert_eq!(route.switch_before, None, "the parts are settled");
            if route.to_next {
                file_size = 0;
            }
            file_size += size;
            if let Some(part) = splitter.take_next() {
                parts.push((part.start / S, part.target));
            }
        }
        parts
    }

    fn key(track: usize, timestamp: u64) -> Position {
        Position {
            track,
            keyframe: true,
            timestamp,
            sort_ts: timestamp as i64,
        }
    }

    fn starts(spec: &SplitSpec, max_files: Option<u32>) -> Vec<u64> {
        let mut splitter = Splitter::new(spec, max_files, 0, &chapters(&[&[0, 3 * S, 4 * S]]));
        assert!(splitter.starts_with_file());
        let parts = parts(&mut splitter, 10, 100);
        assert!(parts.iter().all(|&(_, target)| target == Target::NewFile));
        parts.into_iter().map(|(start, _)| start).collect()
    }

    #[test]
    fn files_begin_at_the_first_keyframe_behind_a_limit() {
        assert_eq!(starts(&SplitSpec::Size(250), None), [3, 6, 9]);
        assert_eq!(starts(&SplitSpec::Size(300), None), [3, 6, 9]);
        assert_eq!(starts(&SplitSpec::Size(1), None).len(), 9);
        assert_eq!(starts(&SplitSpec::Duration(4 * S), None), [4, 8]);
        assert_eq!(starts(&SplitSpec::Duration(3 * S + 1), None), [4, 8]);
        // Two points in front of one keyframe use two keyframes.
        let times = vec![0, S + 1, S + 2, 7 * S];
        assert_eq!(starts(&SplitSpec::Timestamps(times), None), [2, 3, 7]);
        // The first frame has the number 1.
        assert_eq!(starts(&SplitSpec::Frames(vec![1, 4]), None), [1, 3]);
        let spec = SplitSpec::Chapters(ChapterSplit::All);
        assert_eq!(starts(&spec, None), [3, 4]);
    }

    #[test]
    fn the_last_file_takes_the_rest() {
        assert_eq!(starts(&SplitSpec::Duration(S), Some(3)), [1, 2]);
        let ranges = vec![range(0, 2, false), range(4, 6, false), range(8, 9, false)];
        let mut splitter = Splitter::new(&SplitSpec::Parts(ranges), Some(2), 0, &chapters(&[]));
        assert_eq!(
            parts(&mut splitter, 10, 1),
            [
                (2, Target::Nothing),
                (4, Target::NewFile),
                (6, Target::Nothing),
                (8, Target::SameFile),
                (9, Target::Nothing),
            ]
        );
    }

    fn range(start: u64, end: u64, join_previous: bool) -> PartRange {
        PartRange {
            start: Some(start * S),
            end: Some(end * S),
            join_previous,
        }
    }

    #[test]
    fn ranges_are_kept_and_joined() {
        let ranges = vec![range(1, 2, false), range(2, 3, false), range(5, 6, true)];
        let mut splitter = Splitter::new(&SplitSpec::Parts(ranges), None, 0, &chapters(&[]));
        assert!(!splitter.starts_with_file());
        assert_eq!(
            parts(&mut splitter, 8, 1),
            [
                (1, Target::NewFile),
                (2, Target::NewFile),
                (3, Target::Nothing),
                (5, Target::SameFile),
                (6, Target::Nothing),
            ]
        );
        // The second range has no keyframe, but it asked for a new file.
        let mut second = range(2, 3, false);
        second.start = Some(2 * S + 1);
        let ranges = vec![range(0, 1, false), second, range(5, 6, true)];
        let mut splitter = Splitter::new(&SplitSpec::Parts(ranges), None, 0, &chapters(&[]));
        assert_eq!(
            parts(&mut splitter, 6, 1),
            [(1, Target::Nothing), (5, Target::NewFile)]
        );
    }

    #[test]
    fn frame_ranges_count_from_one() {
        let ranges = vec![
            PartRange {
                start: Some(1),
                end: Some(3),
                join_previous: false,
            },
            PartRange {
                start: Some(5),
                end: None,
                join_previous: true,
            },
        ];
        let mut splitter = Splitter::new(&SplitSpec::PartsFrames(ranges), None, 0, &chapters(&[]));
        assert!(splitter.starts_with_file());
        assert_eq!(
            parts(&mut splitter, 8, 1),
            [(2, Target::Nothing), (4, Target::SameFile)]
        );
    }

    #[test]
    fn frames_are_divided_by_time_until_the_part_is_settled() {
        let mut splitter = Splitter::new(&SplitSpec::Duration(2 * S), None, 1, &chapters(&[]));
        let mut route = |frame: Position| {
            let route = splitter.route(&frame, || 0);
            let switches = [route.switch_before, route.switch_after];
            let [before, after] = switches.map(|part| part.is_some());
            (before, route.to_next, after)
        };
        let delta = |timestamp| Position {
            keyframe: false,
            ..key(1, timestamp)
        };
        assert_eq!(route(key(0, 0)), (false, false, false));
        assert_eq!(route(key(1, 0)), (false, false, false));
        // Only keyframes of the leading track begin a part.
        assert_eq!(route(key(0, 2 * S)), (false, false, false));
        assert_eq!(route(delta(2 * S)), (false, false, false));
        assert_eq!(route(key(1, 2 * S + 10)), (false, true, false));
        // Frames that are shown before the keyframe but need it.
        assert_eq!(route(delta(2 * S + 5)), (false, true, false));
        assert_eq!(route(key(0, 2 * S + 9)), (false, false, false));
        assert_eq!(route(key(0, 2 * S + 10)), (false, true, false));
        assert_eq!(route(key(0, 3 * S + 10)), (false, true, true));
        assert_eq!(route(key(1, 4 * S + 10)), (false, true, false));
        // Another part begins before that one is settled.
        splitter.file_start = 0;
        let route = splitter.route(&key(1, 4 * S + 20), || 0);
        assert!(route.to_next && route.switch_before.unwrap().start == 4 * S + 10);
        assert_eq!(splitter.take_next().unwrap().start, 4 * S + 20);
    }

    /// Chapters that begin at the given times, by edition. All have a nested one.
    fn chapters(editions: &[&[u64]]) -> Element {
        let atom = |&start: &u64| {
            let start = Element::uint(ids::CHAPTER_TIME_START, start);
            let nested = Element::master(ids::CHAPTER_ATOM, vec![start.clone()]);
            Element::master(ids::CHAPTER_ATOM, vec![start, nested])
        };
        let edition = |starts: &&[u64]| {
            Element::master(ids::EDITION_ENTRY, starts.iter().map(atom).collect())
        };
        Element::master(ids::CHAPTERS, editions.iter().map(edition).collect())
    }

    #[test]
    fn chapters_are_numbered_across_editions_and_inputs() {
        let known = chapters(&[&[0, 5 * S], &[3 * S]]);
        assert_eq!(chapter_count(&known), 3);
        let selected = |numbers: &[u32]| {
            let spec = SplitSpec::Chapters(ChapterSplit::Numbers(numbers.to_vec()));
            let mut splitter = Splitter::new(&spec, None, 0, &known);
            splitter.add_chapters(&chapters(&[&[6 * S, 8 * S]]));
            let parts = parts(&mut splitter, 10, 1);
            parts.into_iter().map(|part| part.0).collect::<Vec<_>>()
        };
        assert_eq!(selected(&[1, 2, 9]), [3]);
        assert_eq!(selected(&[3, 5]), [5, 8]);
        assert_eq!(selected(&[4]), [6]);
    }
}
