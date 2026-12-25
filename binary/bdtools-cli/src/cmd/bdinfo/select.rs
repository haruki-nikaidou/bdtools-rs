//! Choosing playlists: the table, the hints below it and the prompt.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};

use bdinfo::playlist::order::{HiddenRule, PlaylistFilter, hidden_by, selection_table, table_rows};
use bdinfo::scan::{HIDDEN_STREAMS_NOTE, PlaylistSummary};

/// How many playlists a hint names before it only counts them.
const HINT_NAMES: usize = 3;

/// Prints the table of the playlists that `filter` keeps, with its notes, and
/// returns the rows: the number of the group and the index into `playlists`.
pub fn print_table(playlists: &[PlaylistSummary], filter: &PlaylistFilter) -> Vec<(usize, usize)> {
    let rows = table_rows(playlists, filter);
    print!("{}", selection_table(playlists, &rows));
    if rows
        .iter()
        .any(|&(_, index)| playlists[index].has_hidden_streams())
    {
        println!("{HIDDEN_STREAMS_NOTE}");
    }
    print!("{}", hidden_hint(playlists, filter));
    rows
}

/// One line for each rule of `filter` that left playlists out. A playlist to
/// which both rules apply is on both lines.
pub fn hidden_hint(playlists: &[PlaylistSummary], filter: &PlaylistFilter) -> String {
    let hidden = hidden_by(playlists, filter);
    let mut hint = String::new();
    for (rule, flag) in [
        (HiddenRule::Looping, "--show-looping-playlists"),
        (HiddenRule::Short, "--show-short-playlists"),
    ] {
        let names: Vec<&str> = hidden
            .iter()
            .filter(|(_, rules)| rules.contains(&rule))
            .map(|(playlist, _)| playlist.name.as_str())
            .collect();
        if names.is_empty() {
            continue;
        }
        let (named, rest) = names.split_at(names.len().min(HINT_NAMES));
        let more = match rest.len() {
            0 => String::new(),
            count => format!(" and {count} more"),
        };
        hint += &format!(
            "Hidden by filters ({}): {}{more} - rerun with {flag}\n",
            rule.label(),
            named.join(", ")
        );
    }
    hint
}

/// Asks for row numbers, counted from 1, until the answer is `q` or the input
/// ends. Rows can be chosen repeatedly and in any order.
///
/// A failure to write is ignored: the answers count, not the prompt.
pub fn pick_rows(max: usize, input: &mut dyn BufRead, output: &mut dyn Write) -> Vec<usize> {
    let mut picks = Vec::new();
    loop {
        let _ = write!(output, "Select (q when finished): ");
        let _ = output.flush();
        let mut line = String::new();
        let answer = match input.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => line.trim(),
        };
        if answer == "q" {
            break;
        }
        let _ = match answer.parse::<usize>() {
            Err(_) => writeln!(output, "Invalid Input!"),
            Ok(row) if row == 0 || row > max => writeln!(output, "Invalid Selection!"),
            Ok(row) => {
                picks.push(row);
                writeln!(output, "\nAdded {row}")
            }
        };
    }
    picks
}

/// The names of the playlists in the rows `picks`, counted from 1.
pub fn row_names(
    playlists: &[PlaylistSummary],
    rows: &[(usize, usize)],
    picks: &[usize],
) -> Vec<String> {
    picks
        .iter()
        .map(|pick| playlists[rows[pick - 1].1].name.clone())
        .collect()
}

/// The stream files that are about to be read, by playlist. A file belongs to the
/// first playlist that uses it.
pub fn preamble(playlists: &[PlaylistSummary], selection: &[String]) -> String {
    let mut text = "Preparing to analyze the following:\n".to_owned();
    let mut claimed = BTreeSet::new();
    for name in selection {
        let Some(playlist) = playlists.iter().find(|playlist| &playlist.name == name) else {
            continue;
        };
        let files: Vec<&str> = playlist
            .clips
            .iter()
            .map(|clip| clip.name.as_str())
            .filter(|file| claimed.insert(*file))
            .collect();
        text += &format!("{name} --> {}\n", files.join(" + "));
    }
    text
}

#[cfg(test)]
mod tests;
