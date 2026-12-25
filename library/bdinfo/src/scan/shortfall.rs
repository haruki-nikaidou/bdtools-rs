//! Stream files that hold less than the disc declares.
//!
//! A truncated file ends like a complete one, without an IO error. Only the
//! measured length shows that something is missing. The report has no text for
//! this, so it is up to the front-end to print [`ShortStreamFile::notice`].

use std::collections::BTreeMap;

use super::{ClipSummary, PlaylistSummary};

/// Share of the declared length that may be missing.
const TOLERATED_FRACTION: f64 = 0.02;

/// Seconds that may be missing even if they are a larger share. Intact files miss
/// up to 0.083 s.
const TOLERATED_SECONDS: f64 = 1.0;

/// A stream file with less content than a playlist declares for it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ShortStreamFile {
    file: String,
    declared_seconds: f64,
    measured_seconds: f64,
}

impl ShortStreamFile {
    /// Name in upper case, such as `00011.M2TS`.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Declared length of the clip in which the shortfall was found.
    #[must_use]
    pub const fn declared_seconds(&self) -> f64 {
        self.declared_seconds
    }

    /// Measured length of that clip.
    #[must_use]
    pub const fn measured_seconds(&self) -> f64 {
        self.measured_seconds
    }

    /// What is missing of the declared length.
    #[must_use]
    pub const fn missing_seconds(&self) -> f64 {
        self.declared_seconds - self.measured_seconds
    }

    /// A sentence for the user.
    #[must_use]
    pub fn notice(&self) -> String {
        format!(
            "{} is shorter than declared: measured {:.1} s of {:.1} s ({:.1} s missing)",
            self.file,
            self.measured_seconds,
            self.declared_seconds,
            self.missing_seconds()
        )
    }
}

/// The short stream files of `playlists`, sorted by name. A file that several
/// clips play is reported once, with the clip that misses the most; the first of
/// them if there are several.
pub(super) fn short_stream_files(playlists: &[PlaylistSummary]) -> Vec<ShortStreamFile> {
    let mut worst: BTreeMap<&str, ShortStreamFile> = BTreeMap::new();
    for clip in playlists.iter().flat_map(|playlist| &playlist.clips) {
        let Some(short) = shortfall(clip) else {
            continue;
        };
        let is_worst = worst
            .get(clip.name.as_str())
            .is_none_or(|other| short.missing_seconds() > other.missing_seconds());
        if is_worst {
            worst.insert(&clip.name, short);
        }
    }
    worst.into_values().collect()
}

/// What is missing of `clip`, if it was measured and more is missing than is
/// tolerated. Lengths that are not finite never count as short.
fn shortfall(clip: &ClipSummary) -> Option<ShortStreamFile> {
    let missing = clip.length - clip.packet_seconds;
    let tolerated = TOLERATED_SECONDS.max(clip.length * TOLERATED_FRACTION);
    (clip.measured && missing > tolerated).then(|| ShortStreamFile {
        file: clip.name.clone(),
        declared_seconds: clip.length,
        measured_seconds: clip.packet_seconds,
    })
}

#[cfg(test)]
mod tests;
