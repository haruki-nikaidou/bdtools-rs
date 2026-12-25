//! Statistics about a track, stored as tags.

use crate::ebml::Element;
use crate::matroska::schema::ids;
use crate::matroska::tags;
use crate::time::format_timestamp;

use super::{TARGET_ALBUM, simple_tag};

/// The names of the tags with the statistics themselves, in the order they are written.
const VALUE_NAMES: [&str; 4] = ["BPS", "DURATION", "NUMBER_OF_FRAMES", "NUMBER_OF_BYTES"];
const WRITING_APP: &str = "_STATISTICS_WRITING_APP";
const WRITING_DATE: &str = "_STATISTICS_WRITING_DATE_UTC";
/// Lists the names in [`VALUE_NAMES`]; its presence marks a Tag as a statistics tag.
pub(crate) const STATISTICS_TAGS: &str = "_STATISTICS_TAGS";
/// The names of the tags about the statistics begin with this.
const PREFIX: &str = "_STATISTICS_";

/// The characters of the largest 64-bit number.
const PLACEHOLDER: &str = "00000000000000000000";

/// What was written to one track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrackStatistics {
    pub frames: u64,
    /// Payload bytes of all frames.
    pub bytes: u64,
    /// The end of the frame that ends last, in nanoseconds.
    pub duration: u64,
}

impl TrackStatistics {
    /// Counts one frame. Times are in nanoseconds; an unknown duration counts as 0.
    pub fn add(&mut self, timestamp: i64, duration: Option<u64>, bytes: u64) {
        let end = timestamp.saturating_add_unsigned(duration.unwrap_or(0));
        self.frames += 1;
        self.bytes += bytes;
        self.duration = self.duration.max(u64::try_from(end).unwrap_or(0));
    }

    /// Bits per second, 0 for a track without a duration.
    pub fn bit_rate(&self) -> u64 {
        if self.duration == 0 {
            return 0;
        }
        let duration = u128::from(self.duration);
        let bits = u128::from(self.bytes) * 8 * 1_000_000_000;
        u64::try_from((bits + duration / 2) / duration).unwrap_or(u64::MAX)
    }

    /// The statistics as the Tag of the track with the given UID. Without a date the tag about it
    /// is left out.
    pub fn to_tag(
        &self,
        track_uid: u64,
        writing_app: &str,
        date: Option<jiff::Timestamp>,
    ) -> Element {
        let duration = i64::try_from(self.duration).unwrap_or(i64::MAX);
        let values = [
            self.bit_rate().to_string(),
            format_timestamp(duration),
            self.frames.to_string(),
            self.bytes.to_string(),
        ];
        let date = date.map(|date| date.strftime("%Y-%m-%d %H:%M:%S").to_string());
        tag(track_uid, values, writing_app, date)
    }
}

/// A Tag at least as large as any statistics Tag of the same track, for reserving space before the
/// statistics are known.
pub fn placeholder_tag(
    track_uid: u64,
    writing_app: &str,
    date: Option<jiff::Timestamp>,
) -> Element {
    let values = [PLACEHOLDER; 4].map(str::to_owned);
    tag(
        track_uid,
        values,
        writing_app,
        date.map(|_| PLACEHOLDER.to_owned()),
    )
}

fn tag(track_uid: u64, values: [String; 4], writing_app: &str, date: Option<String>) -> Element {
    let targets = Element::master(
        ids::TARGETS,
        vec![
            Element::uint(ids::TARGET_TYPE_VALUE, TARGET_ALBUM),
            Element::uint(ids::TAG_TRACK_UID, track_uid),
        ],
    );
    let mut children = vec![targets];
    for (name, value) in VALUE_NAMES.into_iter().zip(values) {
        children.push(simple_tag(name, value));
    }
    children.push(simple_tag(WRITING_APP, writing_app));
    if let Some(date) = date {
        children.push(simple_tag(WRITING_DATE, date));
    }
    children.push(simple_tag(STATISTICS_TAGS, VALUE_NAMES.join(" ")));
    Element::master(ids::TAG, children)
}

/// Removes the statistics from a Tag and returns whether anything else is in it. Some programs
/// write everything about a track into one Tag.
pub(crate) fn remove_statistics(tag: &mut Element) -> bool {
    let Some(listed) = tags::string_of(tag, STATISTICS_TAGS).map(str::to_owned) else {
        return true;
    };
    tag.children_mut()
        .retain(|child| child.id != ids::SIMPLE_TAG || !is_statistic(tags::name(child), &listed));
    tags::simple_tags(tag).next().is_some()
}

/// Whether a tag called `name` is part of the statistics when its Tag lists `listed` as
/// [`STATISTICS_TAGS`].
pub(crate) fn is_statistic(name: &str, listed: &str) -> bool {
    name.starts_with(PREFIX) || listed.split_whitespace().any(|other| other == name)
}

/// Whether a Tag holds statistics written by this or another program.
pub fn is_statistics_tag(tag: &Element) -> bool {
    tags::string_of(tag, STATISTICS_TAGS).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ebml::encoded_len;

    fn strings(tag: &Element) -> Vec<(&str, &str)> {
        tags::simple_tags(tag)
            .map(|simple| (tags::name(simple), tags::string(simple).unwrap()))
            .collect()
    }

    #[test]
    fn a_tag_describes_the_frames() {
        let mut statistics = TrackStatistics::default();
        statistics.add(0, Some(40_000_000), 1000);
        // Ends last although it does not come last.
        statistics.add(80_000_000, Some(40_000_000), 500);
        statistics.add(40_000_000, None, 1);
        let date = "2026-12-25T01:02:03.9Z".parse().unwrap();
        let tag = statistics.to_tag(7, "app", Some(date));
        assert_eq!(tags::track_uids(&tag).collect::<Vec<_>>(), [7]);
        assert_eq!(tags::target_type_value(&tag), 50);
        assert_eq!(
            strings(&tag),
            [
                // 1501 * 8 / 0.12 = 100066.67
                ("BPS", "100067"),
                ("DURATION", "00:00:00.120000000"),
                ("NUMBER_OF_FRAMES", "3"),
                ("NUMBER_OF_BYTES", "1501"),
                ("_STATISTICS_WRITING_APP", "app"),
                ("_STATISTICS_WRITING_DATE_UTC", "2026-12-25 01:02:03"),
                (
                    "_STATISTICS_TAGS",
                    "BPS DURATION NUMBER_OF_FRAMES NUMBER_OF_BYTES"
                ),
            ]
        );
        assert!(is_statistics_tag(&tag));
        assert!(!is_statistics_tag(&Element::master(
            ids::TAG,
            vec![simple_tag("BPS", "1")]
        )));
    }

    #[test]
    fn an_empty_track_has_no_bit_rate() {
        let tag = TrackStatistics::default().to_tag(1, "app", None);
        let strings = strings(&tag);
        assert_eq!(strings[0], ("BPS", "0"));
        assert_eq!(strings.len(), 6);
    }

    #[test]
    fn placeholders_are_large_enough() {
        let largest = TrackStatistics {
            frames: u64::MAX,
            bytes: u64::MAX,
            // 9999 hours
            duration: 9999 * 3_600_000_000_000,
        };
        for date in [None, Some("2026-12-25T01:02:03Z".parse().unwrap())] {
            let reserved = encoded_len(&placeholder_tag(u64::MAX, "app", date));
            assert!(reserved >= encoded_len(&largest.to_tag(u64::MAX, "app", date)));
        }
    }
}
