//! Extracts the timestamps of tracks as timestamp files in format v2.

use std::fmt::Write as _;
use std::path::Path;

use super::{ParseMode, Source, TrackOutput, entries_of, track_number, write_file};
use crate::error::Error;
use crate::matroska::cluster::frame_times;
use crate::matroska::track::default_duration;
use crate::report::Reporter;

/// The frames of one track: timestamp and duration in nanoseconds.
struct Track {
    number: u64,
    default_duration: Option<u64>,
    times: Vec<(i64, Option<u64>)>,
}

/// Writes the timestamps of every frame of the given tracks. When the file ends early, the files
/// hold what was read, and the error is returned.
pub fn timestamps_v2(
    src: &Path,
    outputs: &[TrackOutput],
    mode: ParseMode,
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let mut source = Source::open(src, mode)?;
    let entries = source.track_entries()?;
    let mut tracks = Vec::with_capacity(outputs.len());
    for (output, entry) in outputs.iter().zip(entries_of(&entries, outputs)?) {
        tracks.push(Track {
            number: track_number(output.tid, entry)?,
            default_duration: default_duration(entry),
            times: Vec::new(),
        });
    }
    let paths: Vec<_> = outputs.iter().map(|output| &output.path).collect();
    source.check_outputs(&paths)?;

    let read = source.for_each_block(reporter, |block| {
        // Two tracks of a damaged file may share a number.
        for track in &mut tracks {
            if track.number == block.track {
                let times = frame_times(&block, track.default_duration);
                track.times.extend(times);
            }
        }
        Ok(())
    });
    for (output, track) in outputs.iter().zip(tracks) {
        write_file(&output.path, format(track.times).as_bytes())?;
    }
    read
}

/// The timestamps in ascending order, followed by the end of the last frame.
fn format(mut times: Vec<(i64, Option<u64>)>) -> String {
    times.sort_by_key(|&(timestamp, _)| timestamp);
    let mut out = String::from("# timestamp format v2\n");
    for &(timestamp, _) in &times {
        push_milliseconds(timestamp, &mut out);
    }
    if let Some(&(timestamp, duration)) = times.last() {
        let end = timestamp.saturating_add_unsigned(duration.unwrap_or(0));
        push_milliseconds(end, &mut out);
    }
    out
}

/// Appends a line with nanoseconds as milliseconds, with as many decimals as needed.
fn push_milliseconds(ns: i64, out: &mut String) {
    let sign = if ns < 0 { "-" } else { "" };
    let ns = ns.unsigned_abs();
    let number = format!("{sign}{}.{:06}", ns / 1_000_000, ns % 1_000_000);
    let number = number.trim_end_matches('0').trim_end_matches('.');
    writeln!(out, "{number}").expect("a string takes everything");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_sorted_and_end_with_the_last_frame() {
        let times = vec![
            (0, Some(41_708_333)),
            (125_000_000, Some(41_708_333)),
            (41_000_001, None),
            (100_500_000, None),
        ];
        assert_eq!(
            format(times),
            "# timestamp format v2\n0\n41.000001\n100.5\n125\n166.708333\n"
        );
    }

    #[test]
    fn an_unknown_duration_counts_as_zero() {
        assert_eq!(
            format(vec![(-1_500_000, None)]),
            "# timestamp format v2\n-1.5\n-1.5\n"
        );
        assert_eq!(format(Vec::new()), "# timestamp format v2\n");
    }
}
