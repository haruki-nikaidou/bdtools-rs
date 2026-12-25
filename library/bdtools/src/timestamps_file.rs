//! External timestamp files, formats v1 to v4.

use std::path::Path;

use crate::error::Error;
use crate::text;

const NS_PER_SECOND: f64 = 1e9;
const NS_PER_MILLISECOND: f64 = 1e6;

/// The timestamps a file gives to the frames of a track.
#[derive(Debug, Clone, PartialEq)]
pub struct TimestampMap {
    source: Source,
    /// Where the frame rate changes, by frame number; empty for [`Source::List`].
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, PartialEq)]
enum Source {
    /// Formats v2 and v4: the timestamp and duration of every frame.
    List(Vec<(i64, Option<u64>)>),
    /// Format v1.
    Frames,
    /// Format v3. It is kept because the number of frames in a span may depend on the codec.
    Spans { spans: Vec<Span>, default_fps: f64 },
}

/// Consecutive frames with a constant rate.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Segment {
    first_frame: u64,
    /// In nanoseconds.
    start: f64,
    /// Nanoseconds per frame; `None` when only the codec knows it.
    frame_duration: Option<f64>,
}

/// A part of the timeline in format v3, with its duration in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Span {
    Gap(f64),
    Frames { duration: f64, fps: f64 },
}

/// Reads a timestamp file.
pub fn load(path: &Path) -> Result<TimestampMap, Error> {
    let bytes = text::read_file(path)?;
    parse(&text::decode(&bytes, None)?)
}

impl TimestampMap {
    /// The timestamp and duration of a frame, counted from 0, in nanoseconds.
    ///
    /// Frames behind the end of a v2 or v4 list continue with the last known duration.
    pub fn get(&self, frame_index: u64) -> (i64, Option<u64>) {
        if let Source::List(list) = &self.source {
            return get_from_list(list, frame_index);
        }
        let next = self
            .segments
            .partition_point(|segment| segment.first_frame <= frame_index);
        // The first segment starts at frame 0.
        let segment = &self.segments[next - 1];
        let Some(frame_duration) = segment.frame_duration else {
            return (round(segment.start), None);
        };
        let frame = (frame_index - segment.first_frame) as f64;
        let start = round(segment.start + frame * frame_duration);
        let end = round(segment.start + (frame + 1.0) * frame_duration);
        (start, Some((end - start).unsigned_abs()))
    }

    /// Whether the file leaves the frame rate to the codec somewhere (0 frames per second in v3).
    /// Then [`TimestampMap::set_frame_duration`] has to be called before the first frame.
    pub fn needs_frame_duration(&self) -> bool {
        self.segments
            .iter()
            .any(|segment| segment.frame_duration.is_none())
    }

    /// Sets the nanoseconds per frame where the file leaves them to the codec.
    pub fn set_frame_duration(&mut self, frame_duration: u64) {
        if let Source::Spans { spans, default_fps } = &self.source {
            let codec = Some(frame_duration as f64).filter(|&duration| duration > 0.0);
            self.segments = segments_of(spans, *default_fps, codec);
        }
    }
}

fn get_from_list(list: &[(i64, Option<u64>)], frame_index: u64) -> (i64, Option<u64>) {
    let index = usize::try_from(frame_index).unwrap_or(usize::MAX);
    if let Some(&entry) = list.get(index) {
        return entry;
    }
    // A list is never empty.
    let (last, duration) = list[list.len() - 1];
    let missing = frame_index - (list.len() as u64 - 1);
    let offset = missing.saturating_mul(duration.unwrap_or(0));
    (last.saturating_add_unsigned(offset), duration)
}

fn round(ns: f64) -> i64 {
    ns.round() as i64
}

/// A line that has content, with its number for messages.
#[derive(Clone, Copy)]
struct Line<'a> {
    number: usize,
    content: &'a str,
}

impl Line<'_> {
    fn error(&self, msg: &str) -> Error {
        Error::Invalid(format!("line {}: {msg}", self.number))
    }
}

fn parse(text: &str) -> Result<TimestampMap, Error> {
    let header = text.lines().next().unwrap_or_default();
    let version = parse_header(header)
        .ok_or_else(|| Error::Invalid("this is not a timestamp file".to_owned()))?;
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate().skip(1) {
        let content = line.trim();
        if !content.is_empty() && !content.starts_with('#') {
            lines.push(Line {
                number: index + 1,
                content,
            });
        }
    }
    match version {
        1 => parse_v1(&lines),
        2 => parse_list(&lines, true),
        3 => parse_v3(&lines),
        4 => parse_list(&lines, false),
        _ => Err(Error::Unsupported(format!("timestamp format v{version}"))),
    }
}

/// Returns the version of a line like `# timestamp format v2`. Old files say `timecode`.
fn parse_header(line: &str) -> Option<u32> {
    let line = line.trim().strip_prefix('#')?.to_ascii_lowercase();
    let mut words = line.split_whitespace();
    let is_header = matches!(words.next()?, "timestamp" | "timecode") && words.next()? == "format";
    let version = words.next().filter(|_| is_header)?;
    version.strip_prefix('v')?.parse().ok()
}

fn parse_number(text: &str) -> Option<f64> {
    let number: f64 = text.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

/// Splits off the `assume <fps>` line that v1 and v3 start with.
fn parse_default_fps<'a, 'b>(lines: &'a [Line<'b>]) -> Result<(f64, &'a [Line<'b>]), Error> {
    let missing = || Error::Invalid("the line 'assume <fps>' is missing".to_owned());
    let (first, rest) = lines.split_first().ok_or_else(missing)?;
    let fps = match first.content.split_once(char::is_whitespace) {
        Some((word, fps)) if word.eq_ignore_ascii_case("assume") => parse_number(fps),
        _ => return Err(missing()),
    };
    let fps = fps
        .filter(|&fps| fps >= 0.0)
        .ok_or_else(|| first.error("invalid frame rate"))?;
    Ok((fps, rest))
}

/// Ranges of frame numbers with their own rates; the default rate applies between them.
fn parse_v1(lines: &[Line<'_>]) -> Result<TimestampMap, Error> {
    let (default_fps, lines) = parse_default_fps(lines)?;
    if default_fps == 0.0 {
        return Err(Error::Invalid("the frame rate must not be 0".to_owned()));
    }
    let mut ranges = Vec::with_capacity(lines.len());
    for line in lines {
        let range =
            parse_range(line.content).ok_or_else(|| line.error("expected 'start,end,fps'"))?;
        ranges.push((range, line));
    }
    ranges.sort_by_key(|&((first, _, _), _)| first);

    let mut segments = Vec::new();
    // Where the frames that are not covered yet begin.
    let mut frame = 0;
    let mut start = 0.0;
    let mut add = |frame: &mut u64, end: u64, fps: f64| {
        let frame_duration = NS_PER_SECOND / fps;
        segments.push(Segment {
            first_frame: *frame,
            start,
            frame_duration: Some(frame_duration),
        });
        start += (end - *frame) as f64 * frame_duration;
        *frame = end;
    };
    for ((first, last, fps), line) in ranges {
        if first < frame {
            return Err(line.error("the range overlaps another one"));
        }
        if first > frame {
            add(&mut frame, first, default_fps);
        }
        add(&mut frame, last + 1, fps);
    }
    add(&mut frame, u64::MAX, default_fps);
    Ok(TimestampMap {
        source: Source::Frames,
        segments,
    })
}

/// Parses `start,end,fps`; the end is part of the range.
fn parse_range(line: &str) -> Option<(u64, u64, f64)> {
    let mut fields = line.split(',');
    let first = fields.next()?.trim().parse().ok()?;
    let last = fields.next()?.trim().parse().ok()?;
    let fps = parse_number(fields.next()?)?;
    let is_valid = fields.next().is_none() && first <= last && last < u64::MAX && fps > 0.0;
    is_valid.then_some((first, last, fps))
}

/// One timestamp in milliseconds per line.
fn parse_list(lines: &[Line<'_>], must_be_sorted: bool) -> Result<TimestampMap, Error> {
    let mut timestamps: Vec<i64> = Vec::with_capacity(lines.len());
    for line in lines {
        let timestamp = parse_number(line.content)
            .map(|milliseconds| round(milliseconds * NS_PER_MILLISECOND))
            .ok_or_else(|| line.error("expected a timestamp in milliseconds"))?;
        if must_be_sorted && timestamps.last().is_some_and(|&last| timestamp < last) {
            return Err(line.error("the timestamps are not sorted"));
        }
        timestamps.push(timestamp);
    }
    if timestamps.is_empty() {
        return Err(Error::Invalid(
            "the timestamp file has no timestamps".to_owned(),
        ));
    }
    Ok(TimestampMap {
        source: Source::List(with_durations(&timestamps)),
        segments: Vec::new(),
    })
}

/// A frame lasts until the next later timestamp, wherever that is in the list. The latest frame
/// lasts as long as the one before it.
fn with_durations(timestamps: &[i64]) -> Vec<(i64, Option<u64>)> {
    let mut sorted = timestamps.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let last_duration = match sorted[..] {
        [.., before, last] => Some(last.abs_diff(before)),
        _ => None,
    };
    let mut list = Vec::with_capacity(timestamps.len());
    for &timestamp in timestamps {
        let next = sorted.partition_point(|&other| other <= timestamp);
        let duration = match sorted.get(next) {
            Some(next) => Some(next.abs_diff(timestamp)),
            None => last_duration,
        };
        list.push((timestamp, duration));
    }
    list
}

/// Spans of time with their own rates, and gaps.
fn parse_v3(lines: &[Line<'_>]) -> Result<TimestampMap, Error> {
    let (default_fps, lines) = parse_default_fps(lines)?;
    let mut spans = Vec::with_capacity(lines.len());
    for line in lines {
        let span = parse_span(line.content, default_fps)
            .ok_or_else(|| line.error("expected 'duration[,fps]' or 'gap,duration'"))?;
        spans.push(span);
    }
    Ok(TimestampMap {
        segments: segments_of(&spans, default_fps, None),
        source: Source::Spans { spans, default_fps },
    })
}

fn parse_span(line: &str, default_fps: f64) -> Option<Span> {
    let seconds = |text| {
        let seconds = parse_number(text).filter(|&seconds| seconds >= 0.0);
        seconds.map(|seconds| seconds * NS_PER_SECOND)
    };
    let (first, second) = match line.split_once(',') {
        Some((first, second)) => (first.trim(), Some(second)),
        None => (line, None),
    };
    if first.eq_ignore_ascii_case("gap") {
        return seconds(second?).map(Span::Gap);
    }
    let fps = match second {
        Some(fps) => parse_number(fps).filter(|&fps| fps >= 0.0)?,
        None => default_fps,
    };
    Some(Span::Frames {
        duration: seconds(first)?,
        fps,
    })
}

/// Counts the frames in every span. `codec` is the duration of a frame where the rate is 0;
/// without it, the frames of such a span cannot be counted and it never ends.
fn segments_of(spans: &[Span], default_fps: f64, codec: Option<f64>) -> Vec<Segment> {
    let frame_duration = |fps: f64| {
        if fps > 0.0 {
            Some(NS_PER_SECOND / fps)
        } else {
            codec
        }
    };
    let mut segments = Vec::with_capacity(spans.len() + 1);
    let mut first_frame = 0u64;
    let mut start = 0.0;
    for span in spans {
        let (duration, fps) = match *span {
            Span::Gap(duration) => {
                start += duration;
                continue;
            }
            Span::Frames { duration, fps } => (duration, fps),
        };
        let frame_duration = frame_duration(fps);
        // Decimal rates are not exact, so a frame must begin clearly in front of the end.
        let frames = frame_duration.map(|frame| (duration / frame - 1e-6).ceil().max(0.0) as u64);
        if frames != Some(0) {
            segments.push(Segment {
                first_frame,
                start,
                frame_duration,
            });
        }
        let Some(frames) = frames else {
            return segments;
        };
        first_frame += frames;
        start += duration;
    }
    segments.push(Segment {
        first_frame,
        start,
        frame_duration: frame_duration(default_fps),
    });
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    fn timestamps(map: &TimestampMap, frames: std::ops::Range<u64>) -> Vec<i64> {
        frames.map(|frame| map.get(frame).0).collect()
    }

    #[test]
    fn v1_ranges_change_the_rate() {
        let map = parse(
            "# timestamp format v1\nassume 27.930\n# comment\n\n800,1000,25\n1500, 1700, 30\n",
        )
        .unwrap();
        // Nanoseconds from the frame counts of each part.
        let at = |parts: &[(f64, f64)]| {
            let seconds: f64 = parts.iter().map(|(frames, fps)| frames / fps).sum();
            (seconds * 1e9).round() as i64
        };
        assert_eq!(map.get(0), (0, Some(35_803_795)));
        let cases = [
            (799, at(&[(799.0, 27.93)])),
            (800, at(&[(800.0, 27.93)])),
            (1000, at(&[(800.0, 27.93), (200.0, 25.0)])),
            (1001, at(&[(800.0, 27.93), (201.0, 25.0)])),
            (1002, at(&[(801.0, 27.93), (201.0, 25.0)])),
            (1701, at(&[(1299.0, 27.93), (201.0, 25.0), (201.0, 30.0)])),
            (1703, at(&[(1301.0, 27.93), (201.0, 25.0), (201.0, 30.0)])),
        ];
        for (frame, expected) in cases {
            assert!((map.get(frame).0 - expected).abs() <= 1, "{frame}");
        }
        assert_eq!(map.get(1000).1, Some(40_000_000));
        assert!(!map.needs_frame_duration());
    }

    #[test]
    fn v2_lists_every_frame() {
        let map = parse("# timecode format v2\r\n0\r\n40\r\n80.5\r\n").unwrap();
        assert_eq!(map.get(0), (0, Some(40_000_000)));
        assert_eq!(map.get(1), (40 * MS, Some(40_500_000)));
        assert_eq!(map.get(2), (80_500_000, Some(40_500_000)));
        assert_eq!(map.get(4), (161_500_000, Some(40_500_000)));
        assert_eq!(
            parse("# timestamp format v2\n5").unwrap().get(1),
            (5 * MS, None)
        );
    }

    #[test]
    fn v4_may_be_unsorted() {
        let list = "0\n80\n40\n120";
        let map = parse(&format!("# timestamp format v4\n{list}")).unwrap();
        assert_eq!(timestamps(&map, 0..4), [0, 80 * MS, 40 * MS, 120 * MS]);
        assert!((0..4).all(|frame| map.get(frame).1 == Some(40_000_000)));
        assert!(parse(&format!("# timestamp format v2\n{list}")).is_err());
    }

    #[test]
    fn v3_spans_start_where_the_last_one_ends() {
        let map =
            parse("# timestamp format v3\nassume 25\n0.25,10\ngap, 1\n0.1,20\n0.08\n").unwrap();
        // Three frames of 100 ms do not fit into 250 ms, but the third one starts in time.
        let expected = [0, 100, 200, 1250, 1300, 1350, 1390, 1430, 1470];
        assert_eq!(timestamps(&map, 0..9), expected.map(|ms| ms * MS));
        assert_eq!(map.get(8).1, Some(40_000_000));
    }

    #[test]
    fn v3_can_leave_the_rate_to_the_codec() {
        // The example of the mkvmerge manual.
        let text =
            "# timestamp format v3\nassume 0.0\n25.325\n7.530,38.236\ngap, 10.050\n2.000,38.236\n";
        let mut map = parse(text).unwrap();
        assert!(map.needs_frame_duration());
        assert_eq!(map.get(5), (0, None));
        map.set_frame_duration(32 * MS as u64);
        assert!(!map.needs_frame_duration());
        // 25.325 s / 32 ms = 791.4 frames, 7.53 s * 38.236 = 287.9 frames,
        // 2 s * 38.236 = 76.5 frames.
        assert_eq!(map.get(791), (25_312 * MS, Some(32_000_000)));
        assert_eq!(map.get(792).0, 25_325 * MS);
        assert_eq!(map.get(792 + 288).0, 42_905 * MS);
        assert_eq!(map.get(792 + 288 + 77), (44_905 * MS, Some(32_000_000)));
    }

    #[test]
    fn malformed_files_are_rejected() {
        for text in [
            "",
            "0\n40",
            "# timestamp format v5\n0",
            "\n# timestamp format v2\n0",
            "# timestamp format v1",
            "# timestamp format v1\n0,1,25",
            "# timestamp format v1\nassume 0",
            "# timestamp format v1\nassume 25\n5,4,25",
            "# timestamp format v1\nassume 25\n0,4,0",
            "# timestamp format v1\nassume 25\n0,4",
            "# timestamp format v1\nassume 25\n0,4,25\n4,8,30",
            "# timestamp format v2",
            "# timestamp format v2\nx",
            "# timestamp format v2\nNaN",
            "# timestamp format v3\nassume -1",
            "# timestamp format v3\nassume 25\ngap",
            "# timestamp format v3\nassume 25\n-1",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
