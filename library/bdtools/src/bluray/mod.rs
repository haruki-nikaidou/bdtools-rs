//! Blu-ray discs and playlists as inputs.

pub mod container;
pub(crate) mod dovi;
mod listing;
mod m2ts;
pub mod plan;
mod reader;

use std::path::{Path, PathBuf};

use bdinfo::disc::DiscStructure;
use bdinfo::mpls::{self, Playlist, normalize_playlist_name};
use bdinfo::scan::is_iso_path;

use crate::context::Context;
use crate::error::Error;
use crate::mux::options::{FileOptions, InputSpec};
use crate::report::Reporter;
use crate::source::{ContainerInfo, OpenPurpose, Source, SourceFrame, SourceTrack, packetized};
use crate::text::read_file;
use plan::{PlaylistPlan, plan};
use reader::PlaylistReader;

/// A playlist that was chosen for reading.
#[derive(Debug)]
pub struct SelectedPlaylist {
    pub disc: DiscStructure,
    pub playlist: Playlist,
    pub plan: PlaylistPlan,
}

/// Opens a disc (a directory in or above `BDMV`, or an `.iso` image), or a playlist of the disc
/// that contains it.
///
/// A disc needs a playlist. Without one in the options, the only one that can be the main title is
/// taken, or for [`OpenPurpose::Identify`] the source lists all of them.
pub(crate) fn open(
    path: &Path,
    input: &InputSpec,
    purpose: OpenPurpose,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Box<dyn Source>, Error> {
    let options = &input.file;
    let selected = if is_disc(path) {
        let root = resolve(path)?;
        let disc = DiscStructure::open(&root)?;
        let name = match (&options.playlist, purpose) {
            (Some(name), _) => normalize_playlist_name(name),
            (None, OpenPurpose::Identify) => {
                let (container, table) = listing::describe(&root, &disc, options, reporter)?;
                report_disc_errors(&disc, reporter);
                return Ok(Box::new(Description {
                    container,
                    listing: table,
                }));
            }
            (None, OpenPurpose::Mux) => {
                let name = listing::main_title(&root, reporter)?;
                reporter.info(&format!("Using playlist {name}"));
                name
            }
        };
        if !disc.playlist_names()?.contains(&name) {
            let path = path.display();
            return Err(Error::Invalid(format!("{path} has no playlist {name}")));
        }
        let playlist = disc.playlist(&name)?;
        select(disc, playlist, options)
    } else {
        if let Some(name) = &options.playlist {
            let path = path.display();
            return Err(Error::Invalid(format!(
                "--playlist {name} needs a disc, and {path} is a playlist"
            )));
        }
        open_playlist_file(path, options)?
    };
    let SelectedPlaylist {
        disc,
        playlist,
        plan,
    } = &selected;
    let container = container::container(disc, playlist, plan, options, ctx.langs, reporter);
    let reader = PlaylistReader::open(selected, container, options, reporter)?;
    report_disc_errors(reader.disc(), reporter);
    packetized(reader, input, ctx, reporter)
}

fn is_disc(path: &Path) -> bool {
    path.is_dir() || is_iso_path(path)
}

/// The path with all its parents, which may be directories of the disc.
fn resolve(path: &Path) -> Result<PathBuf, Error> {
    Ok(path.canonicalize()?)
}

/// Opens the file itself, which may be a backup, and the disc around it.
fn open_playlist_file(path: &Path, options: &FileOptions) -> Result<SelectedPlaylist, Error> {
    let path = resolve(path)?;
    let disc = DiscStructure::open(path.parent().unwrap_or(&path))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let playlist = mpls::parse(&name, &read_file(&path)?)?;
    Ok(select(disc, playlist, options))
}

fn select(disc: DiscStructure, playlist: Playlist, options: &FileOptions) -> SelectedPlaylist {
    let plan = plan(&playlist, options.angle, options.keep_last_chapter);
    SelectedPlaylist {
        disc,
        playlist,
        plan,
    }
}

/// Bad sectors of an image do not stop a read, so they are reported afterwards.
fn report_disc_errors(disc: &DiscStructure, reporter: &mut dyn Reporter) {
    for err in disc.take_errors() {
        reporter.warn(&err.to_string());
    }
}

/// A disc without a chosen playlist.
struct Description {
    container: ContainerInfo,
    /// The playlists to choose from.
    listing: String,
}

impl Source for Description {
    fn container(&self) -> &ContainerInfo {
        &self.container
    }

    fn tracks(&self) -> &[SourceTrack] {
        &[]
    }

    fn select(&mut self, tids: &[u64]) -> Result<(), Error> {
        match tids.first() {
            Some(tid) => Err(Error::Invalid(format!(
                "there is no track with the ID {tid}"
            ))),
            None => Ok(()),
        }
    }

    fn read(&mut self) -> Result<Option<SourceFrame>, Error> {
        Ok(None)
    }

    fn position(&self) -> (u64, u64) {
        (0, 0)
    }

    fn listing(&self) -> Option<&str> {
        Some(&self.listing)
    }
}
