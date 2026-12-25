//! Filtering, grouping and selection of playlists.
//!
//! Playlists are presented longest first, but those that share a clip stay
//! together: a playlist joins the first group in which any member has a clip in
//! common with it. Functions return indices, so the scanned list keeps its order
//! by name.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::chapters::seconds_to_ticks;
use crate::scan::PlaylistSummary;

/// Upper limit for [`PlaylistFilter::short_playlist_seconds`] as user input: one
/// day. The filter itself does not enforce it.
pub const MAX_SHORT_PLAYLIST_SECONDS: u32 = 86_400;

/// Why a playlist is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenRule {
    /// It is shorter than the threshold.
    Short,
    /// It [repeats a clip](PlaylistSummary::has_loops).
    Looping,
}

impl HiddenRule {
    /// The rule's name in messages.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Looping => "looping",
        }
    }
}

/// Which playlists to leave out. By default these are the looping ones and those
/// shorter than 20 seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistFilter {
    /// Leave out short playlists.
    pub filter_short_playlists: bool,
    /// Playlists below this length are short; one of exactly this length is not.
    pub short_playlist_seconds: f64,
    /// Leave out looping playlists.
    pub filter_looping_playlists: bool,
}

impl Default for PlaylistFilter {
    fn default() -> Self {
        Self {
            filter_short_playlists: true,
            short_playlist_seconds: 20.0,
            filter_looping_playlists: true,
        }
    }
}

impl PlaylistFilter {
    /// A filter that leaves nothing out.
    #[must_use]
    pub const fn everything() -> Self {
        Self {
            filter_short_playlists: false,
            short_playlist_seconds: 0.0,
            filter_looping_playlists: false,
        }
    }

    /// The rules that apply to `playlist`, whether or not they are switched on.
    #[must_use]
    pub fn classify(&self, playlist: &PlaylistSummary) -> Vec<HiddenRule> {
        let mut rules = Vec::new();
        if playlist.total_length < self.short_playlist_seconds {
            rules.push(HiddenRule::Short);
        }
        if playlist.has_loops {
            rules.push(HiddenRule::Looping);
        }
        rules
    }

    /// Whether `playlist` stays in.
    #[must_use]
    pub fn keeps(&self, playlist: &PlaylistSummary) -> bool {
        self.dropped_by(playlist).is_empty()
    }

    /// The rules that apply to `playlist` and are switched on.
    fn dropped_by(&self, playlist: &PlaylistSummary) -> Vec<HiddenRule> {
        let mut rules = self.classify(playlist);
        rules.retain(|rule| match rule {
            HiddenRule::Short => self.filter_short_playlists,
            HiddenRule::Looping => self.filter_looping_playlists,
        });
        rules
    }
}

/// The playlists that `filter` leaves out, each with the reasons, in
/// presentation order.
#[must_use]
pub fn hidden_by<'a>(
    playlists: &'a [PlaylistSummary],
    filter: &PlaylistFilter,
) -> Vec<(&'a PlaylistSummary, Vec<HiddenRule>)> {
    let mut hidden: Vec<_> = playlists
        .iter()
        .map(|playlist| (playlist, filter.dropped_by(playlist)))
        .filter(|(_, rules)| !rules.is_empty())
        .collect();
    hidden.sort_by(|(a, _), (b, _)| presentation_cmp(a, b));
    hidden
}

/// Presentation order without regard to groups: the longer playlist first, then
/// by name. Lengths that do not compare count as equal.
#[must_use]
pub fn presentation_cmp(a: &PlaylistSummary, b: &PlaylistSummary) -> Ordering {
    b.total_length
        .partial_cmp(&a.total_length)
        .unwrap_or(Ordering::Equal)
        .then_with(|| a.name.cmp(&b.name))
}

/// The groups of playlists that share clips, as indices into `playlists`. The
/// group with the longest playlist comes first, and so does the longest playlist
/// of each group.
#[must_use]
pub fn presentation_groups(
    playlists: &[PlaylistSummary],
    filter: &PlaylistFilter,
) -> Vec<Vec<usize>> {
    let mut sorted: Vec<(usize, &PlaylistSummary)> = playlists.iter().enumerate().collect();
    sorted.sort_by(|(_, a), (_, b)| presentation_cmp(a, b));

    // Sharing a clip with any member is sharing one with the union of them.
    let mut groups: Vec<(BTreeSet<&str>, Vec<usize>)> = Vec::new();
    for (index, playlist) in sorted {
        if !filter.keeps(playlist) {
            continue;
        }
        let clips = playlist.clips.iter().map(|clip| clip.name.as_str());
        let shared = groups
            .iter_mut()
            .find(|(group_clips, _)| clips.clone().any(|clip| group_clips.contains(clip)));
        match shared {
            Some((group_clips, members)) => {
                group_clips.extend(clips);
                members.push(index);
            }
            None => groups.push((clips.collect(), vec![index])),
        }
    }
    groups.into_iter().map(|(_, members)| members).collect()
}

/// The [groups](presentation_groups) one after the other.
#[must_use]
pub fn presentation_order(playlists: &[PlaylistSummary], filter: &PlaylistFilter) -> Vec<usize> {
    presentation_groups(playlists, filter).concat()
}

/// The rows of the playlist table: the number of the group, counted from 1, and
/// the index into `playlists`.
#[must_use]
pub fn table_rows(playlists: &[PlaylistSummary], filter: &PlaylistFilter) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    for (group, members) in presentation_groups(playlists, filter)
        .into_iter()
        .enumerate()
    {
        rows.extend(members.into_iter().map(|index| (group + 1, index)));
    }
    rows
}

/// The table from which the user chooses playlists, with the rows of
/// [`table_rows`]. Unknown sizes are shown as `-`; a measured size of 0 counts as
/// unknown.
#[must_use]
pub fn selection_table(playlists: &[PlaylistSummary], rows: &[(usize, usize)]) -> String {
    let mut table = format!(
        "{:<4}{:<7}{:<15}{:<10}{:<16}{:<16}\n\n",
        "#", "Group", "Playlist File", "Length", "Estimated Bytes", "Measured Bytes"
    );
    for (position, &(group, index)) in rows.iter().enumerate() {
        let Some(playlist) = playlists.get(index) else {
            continue;
        };
        let measured = playlist.total_packet_size();
        let _ = writeln!(
            table,
            "{:<4}{:<7}{:<15}{:<10}{:<16}{:<16}",
            position + 1,
            group,
            playlist.name,
            clock_time(playlist.total_length),
            size_cell(playlist.estimated_bytes()),
            size_cell((measured > 0).then_some(measured)),
        );
    }
    table
}

fn size_cell(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "-".to_owned(), grouped)
}

/// `value` with a comma between groups of three digits.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Seconds as `hh:mm:ss`. Like all times of the report it drops whole days, and a
/// negative time is shown as 0.
fn clock_time(seconds: f64) -> String {
    let seconds = seconds_to_ticks(seconds).max(0) / 10_000_000;
    let (hours, minutes) = (seconds / 3600 % 24, seconds / 60 % 60);
    format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
}

/// The stream files of the playlists named in `selection`. Unknown names are
/// ignored.
#[must_use]
pub fn selection_stream_files(
    playlists: &[PlaylistSummary],
    selection: &[String],
) -> BTreeSet<String> {
    selection_order(playlists, selection)
        .into_iter()
        .flat_map(|index| &playlists[index].clips)
        .map(|clip| clip.name.clone())
        .collect()
}

/// The indices of the playlists named in `selection`. Unknown names are ignored,
/// repeated ones are not.
#[must_use]
pub fn selection_order(playlists: &[PlaylistSummary], selection: &[String]) -> Vec<usize> {
    selection
        .iter()
        .filter_map(|name| playlists.iter().position(|playlist| &playlist.name == name))
        .collect()
}

/// The names of the playlists that the user asked for, in that order and without
/// repetition. Names are normalized first, unknown ones are ignored, and no
/// filter applies.
#[must_use]
pub fn named_selection(playlists: &[PlaylistSummary], requested: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    for name in requested {
        let name = normalize_playlist_name(name);
        let exists = playlists.iter().any(|playlist| playlist.name == name);
        if exists && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Upper case, with `.MPLS` appended when there is no `.` in the name. This copy
/// is replaced by a re-export of the function in the `mpls` module once that is
/// in the crate.
fn normalize_playlist_name(name: &str) -> String {
    let mut name = name.to_ascii_uppercase();
    if !name.contains('.') {
        name.push_str(".MPLS");
    }
    name
}

#[cfg(test)]
mod tests;
