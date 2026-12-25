//! The playlists of a disc, for choosing one.

use std::collections::HashMap;
use std::path::Path;

use bdinfo::disc::DiscStructure;
use bdinfo::playlist::order::{PlaylistFilter, presentation_order, selection_table, table_rows};
use bdinfo::scan::{self, PlaylistSummary, ScanMode, ScanObservers, ScanOptions, is_iso_path};
use serde_json::{Value as Json, json};

use super::plan::{clip_file_name, plan};
use crate::error::Error;
use crate::mux::options::FileOptions;
use crate::report::Reporter;
use crate::source::ContainerInfo;

/// The name of the format in descriptions.
const FORMAT: &str = "Blu-ray disc";

/// The playlists that are likely to be the main title: long, and without repeated clips.
const MAIN_TITLE: PlaylistFilter = PlaylistFilter {
    filter_short_playlists: true,
    short_playlist_seconds: 120.0,
    filter_looping_playlists: true,
};

/// Reads the playlists of the disc at `path`. What cannot be read is a warning.
fn read(path: &Path, reporter: &mut dyn Reporter) -> Result<Vec<PlaylistSummary>, Error> {
    let open = if is_iso_path(path) {
        scan::open_iso
    } else {
        scan::open_folder
    };
    let options = ScanOptions::default();
    let report = open(
        path,
        ScanMode::Metadata,
        options,
        None,
        ScanObservers::none(),
    )?;
    for err in &report.errors {
        reporter.warn(&err.to_string());
    }
    Ok(report.disc.playlists)
}

/// The name of the only playlist that can be the main title. When there are several or none, the
/// error lists the ones to choose from.
pub(super) fn main_title(path: &Path, reporter: &mut dyn Reporter) -> Result<String, Error> {
    let mut playlists = read(path, reporter)?;
    let candidates = presentation_order(&playlists, &MAIN_TITLE);
    if let [index] = candidates[..] {
        return Ok(playlists.swap_remove(index).name);
    }
    // Without a candidate the choice is among all of them.
    let table = if candidates.is_empty() {
        table(&playlists, &PlaylistFilter::everything())
    } else {
        table(&playlists, &MAIN_TITLE)
    };
    Err(Error::Invalid(format!(
        "{} playlists qualify; choose one with --playlist\n{}",
        candidates.len(),
        table.trim_end_matches('\n')
    )))
}

/// Describes a disc by its playlists: the container, and a table for people.
pub(super) fn describe(
    path: &Path,
    disc: &DiscStructure,
    options: &FileOptions,
    reporter: &mut dyn Reporter,
) -> Result<(ContainerInfo, String), Error> {
    let playlists = read(path, reporter)?;
    let mut sizes = HashMap::new();
    for clip in playlists.iter().flat_map(|playlist| &playlist.clips) {
        sizes.insert(clip.name.as_str(), clip.file_size);
    }
    let mut list = Vec::with_capacity(playlists.len());
    for playlist in &playlists {
        match properties(&playlist.name, disc, &sizes, options) {
            Ok(properties) => list.push(properties),
            // The scan can fall back on the backup of a damaged playlist.
            Err(err) => reporter.warn(&format!("{}: {err}", playlist.name)),
        }
    }
    let container = ContainerInfo {
        format: FORMAT.to_owned(),
        properties: vec![("playlists".to_owned(), list.into())],
        ..ContainerInfo::default()
    };
    Ok((container, table(&playlists, &PlaylistFilter::everything())))
}

fn table(playlists: &[PlaylistSummary], filter: &PlaylistFilter) -> String {
    selection_table(playlists, &table_rows(playlists, filter))
}

/// `sizes` are the bytes of the stream files by their name in upper case.
fn properties(
    name: &str,
    disc: &DiscStructure,
    sizes: &HashMap<&str, u64>,
    options: &FileOptions,
) -> Result<Json, Error> {
    let playlist = disc.playlist(name)?;
    let plan = plan(&playlist, options.angle, options.keep_last_chapter);
    let mut files = Vec::with_capacity(plan.items.len());
    let mut size = 0;
    for item in &plan.items {
        let file = clip_file_name(&item.clip);
        size += sizes.get(&*file.to_ascii_uppercase()).copied().unwrap_or(0);
        files.push(file);
    }
    Ok(json!({
        "name": name,
        "duration": plan.duration_ns,
        "size": size,
        "chapters": plan.chapters_ns.len(),
        "files": files,
    }))
}
