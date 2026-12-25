//! Adds and deletes the tags with statistics about the tracks.

use std::io::{Read, Seek};
use std::sync::atomic::Ordering;

use super::Headers;
use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::cluster::{ClusterReader, frame_times};
use crate::matroska::compression::{ContentEncoding, content_encodings, decode_frame};
use crate::matroska::index::SegmentIndex;
use crate::matroska::info::timestamp_scale;
use crate::matroska::schema::ids;
use crate::matroska::{tags, track};
use crate::report::Reporter;
use crate::tags::statistics::TrackStatistics;

/// Lists the names of the tags with statistics.
const STATISTICS_TAGS: &str = "_STATISTICS_TAGS";
/// The tags about the statistics begin with this.
const PREFIX: &str = "_STATISTICS_";

/// What is known about a track while its frames are read.
struct Counter {
    number: Option<u64>,
    default_duration: Option<u64>,
    /// `None` when the frames cannot be decoded, because they are encrypted for example.
    encodings: Option<Vec<ContentEncoding>>,
    statistics: TrackStatistics,
}

/// Reads all frames and returns one Tag per track.
pub(super) fn collect<R: Read + Seek>(
    file: R,
    index: &SegmentIndex,
    headers: &Headers,
    ctx: &Context,
    reporter: &mut dyn Reporter,
) -> Result<Vec<Element>, Error> {
    let mut counters: Vec<Counter> = track::entries(&headers.tracks)
        .map(|entry| Counter {
            number: track::number(entry),
            default_duration: track::default_duration(entry),
            encodings: content_encodings(entry).ok(),
            statistics: TrackStatistics::default(),
        })
        .collect();
    let mut reader = ClusterReader::new(file, index, timestamp_scale(&headers.info))?;
    while let Some(block) = reader.next()? {
        if ctx.cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        reporter.progress(reader.position(), index.file_len);
        let counter = counters
            .iter_mut()
            .find(|counter| counter.number == Some(block.track));
        let Some(counter) = counter else {
            continue;
        };
        let times = frame_times(&block, counter.default_duration);
        for ((timestamp, duration), frame) in times.into_iter().zip(block.frames) {
            let len = match &counter.encodings {
                Some(encodings) if !encodings.is_empty() => decode_frame(encodings, frame)?.len(),
                _ => frame.len(),
            };
            counter.statistics.add(timestamp, duration, len as u64);
        }
    }
    reporter.progress(index.file_len, index.file_len);
    track::entries(&headers.tracks)
        .zip(counters)
        .map(|(entry, counter)| {
            let uid = track::uid(entry)
                .ok_or_else(|| Error::Matroska("a track has no UID".to_owned()))?;
            let writing_app = &ctx.app.writing_app;
            Ok(counter.statistics.to_tag(uid, writing_app, ctx.now))
        })
        .collect()
}

/// Removes the statistics from a Tags element. Other tags that share a Tag with them stay; some
/// programs write everything about a track into one.
pub(super) fn remove(tags: &mut Element) {
    tags.children_mut().retain_mut(|tag| {
        let Some(names) = tags::string_of(tag, STATISTICS_TAGS) else {
            return true;
        };
        let names: Vec<String> = names.split_whitespace().map(str::to_owned).collect();
        tag.children_mut().retain(|child| {
            let name = tags::name(child);
            child.id != ids::SIMPLE_TAG
                || !(name.starts_with(PREFIX) || names.iter().any(|listed| listed == name))
        });
        tags::simple_tags(tag).next().is_some()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::simple_tag;

    #[test]
    fn only_statistics_are_removed() {
        let statistics = TrackStatistics::default().to_tag(7, "app", None);
        let mut mixed = statistics.clone();
        mixed.children_mut().push(simple_tag("ENCODER", "x"));
        let other = Element::master(ids::TAG, vec![simple_tag("BPS", "1")]);
        let mut tags = Element::master(ids::TAGS, vec![statistics, mixed, other.clone()]);
        remove(&mut tags);
        let [kept, last] = tags.children() else {
            panic!("{tags:?}");
        };
        assert_eq!(tags::track_uids(kept).collect::<Vec<_>>(), [7]);
        let names: Vec<_> = tags::simple_tags(kept).map(tags::name).collect();
        assert_eq!(names, ["ENCODER"]);
        assert_eq!(*last, other);
    }
}
