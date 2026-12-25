//! Extracts the cues of tracks as text, one line per CuePoint.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use super::{ParseMode, Source, TrackOutput, entries_of, track_number, write_file};
use crate::error::Error;
use crate::matroska::cues::{Cue, list};
use crate::matroska::index::Scanner;
use crate::matroska::schema::ids;
use crate::report::Reporter;
use crate::time::format_timestamp;

/// Writes the cues of the given tracks. A track without cues gets a warning and no file.
pub fn cues(
    src: &Path,
    outputs: &[TrackOutput],
    mode: ParseMode,
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let mut source = Source::open(src, mode)?;
    let entries = source.track_entries()?;
    let mut numbers = Vec::with_capacity(outputs.len());
    for (output, entry) in outputs.iter().zip(entries_of(&entries, outputs)?) {
        numbers.push(track_number(output.tid, entry)?);
    }
    let paths: Vec<_> = outputs.iter().map(|output| &output.path).collect();
    source.check_outputs(&paths)?;

    let scale = source.timestamp_scale()?;
    let cues = source.load(ids::CUES)?;
    let cues = cues.as_ref().map(list).unwrap_or_default();
    let mut clusters = Clusters {
        data_start: source.index.data_start,
        segment_end: source.index.segment_end(),
        scanner: Scanner::new(&source.file)?,
        header_lens: HashMap::new(),
    };
    for (output, number) in outputs.iter().zip(numbers) {
        let mut text = String::new();
        for cue in cues.iter().filter(|cue| cue.track == number) {
            let line = line(
                cue,
                scale,
                source.index.data_start,
                clusters.header_len(cue)?,
            );
            writeln!(text, "{line}").expect("a string takes everything");
        }
        if text.is_empty() {
            reporter.warn(&format!("there are no cues for track {}", output.tid));
        } else {
            write_file(&output.path, text.as_bytes())?;
        }
    }
    Ok(())
}

/// Looks up the header lengths of the Clusters that cues point to.
struct Clusters<R> {
    data_start: u64,
    segment_end: u64,
    scanner: Scanner<R>,
    /// By position in the Segment; many cues point to the same Cluster.
    header_lens: HashMap<u64, u8>,
}

impl<R: std::io::Read + std::io::Seek> Clusters<R> {
    /// 0 for a cue without a relative position, which has no use for it.
    fn header_len(&mut self, cue: &Cue) -> Result<u8, Error> {
        if cue.relative_position.is_none() {
            return Ok(0);
        }
        if let Some(&len) = self.header_lens.get(&cue.cluster_position) {
            return Ok(len);
        }
        let position = self.data_start.saturating_add(cue.cluster_position);
        let cluster = if position < self.segment_end {
            self.scanner.seek(position)?;
            self.scanner.header(self.segment_end)?
        } else {
            None
        };
        let len = cluster
            .filter(|cluster| cluster.id == ids::CLUSTER)
            .map(|cluster| cluster.header_len)
            .ok_or_else(|| {
                Error::Matroska(format!("a cue points to byte {position}: no Cluster there"))
            })?;
        self.header_lens.insert(cue.cluster_position, len);
        Ok(len)
    }
}

/// Positions are counted from the start of the file and from the start of the Cluster, which are
/// in front of the places Matroska counts from.
fn line(cue: &Cue, timestamp_scale: u64, data_start: u64, cluster_header_len: u8) -> String {
    let time = |ticks: u64| {
        let ns = ticks.saturating_mul(timestamp_scale);
        format_timestamp(i64::try_from(ns).unwrap_or(i64::MAX))
    };
    let duration = cue.duration.map_or_else(|| "-".to_owned(), time);
    let relative_position = cue.relative_position.map_or_else(
        || "-".to_owned(),
        |position| {
            position
                .saturating_add(cluster_header_len.into())
                .to_string()
        },
    );
    format!(
        "timestamp={} duration={duration} cluster_position={} relative_position={relative_position}",
        time(cue.time),
        data_start.saturating_add(cue.cluster_position),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_absolute_positions_and_dashes() {
        let mut cue = Cue {
            time: 13_305,
            track: 1,
            cluster_position: 700,
            relative_position: Some(3),
            duration: Some(1_500),
        };
        assert_eq!(
            line(&cue, 1_000_000, 52, 8),
            "timestamp=00:00:13.305000000 duration=00:00:01.500000000 cluster_position=752 \
             relative_position=11"
        );
        cue.relative_position = None;
        cue.duration = None;
        assert_eq!(
            line(&cue, 1_000, 52, 0),
            "timestamp=00:00:00.013305000 duration=- cluster_position=752 relative_position=-"
        );
    }
}
