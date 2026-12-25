//! `bdtools bdinfo`: scans a Blu-ray disc and writes a report about it.
//!
//! What it prints and how it exits is the behavior of bdinfo-rs, down to the
//! byte. Messages about the flow go to stdout; progress, notices and errors go to
//! stderr.

mod cancel;
mod scan;
mod select;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use bdinfo::error::{BdError, ScanError};
use bdinfo::playlist::order::{PlaylistFilter, named_selection, selection_stream_files};
use bdinfo::report::{RenderOptions, counted};
use bdinfo::scan::{
    Disc, ScanMode, ScanObservers, ScanOptions, ScanReport, is_iso_path, open_folder, open_iso,
};

use crate::cli::bdinfo::BdinfoArgs;
use crate::term::banner;
use crate::term::caps::Capabilities;

const EXIT_OK: u8 = 0;
/// There is no disc, no playlist of the given name, or the scan failed.
const EXIT_NO_DISC: u8 = 1;
/// A path cannot be used.
const EXIT_BAD_PATH: u8 = 2;
/// The scan ended, but parts of the disc could not be read.
const EXIT_SCAN_ERRORS: u8 = 3;
/// The disc is encrypted, so there is nothing to measure.
const EXIT_ENCRYPTED: u8 = 4;
/// Ctrl+C, as shells report it.
const EXIT_CANCELLED: u8 = 130;

pub fn run(args: &BdinfoArgs, no_banner: bool) -> ExitCode {
    let code = report_disc(args, no_banner).unwrap_or_else(|code| code);
    ExitCode::from(code)
}

/// The whole flow. A failure prints its message where it happens and ends the
/// flow with its exit code.
fn report_disc(args: &BdinfoArgs, no_banner: bool) -> Result<u8, u8> {
    let dest = report_folder(args)?;

    // After the checks, so that a bad path gives nothing but the error.
    print!(
        "{}",
        banner::session_header(&Capabilities::probe(), no_banner)
    );
    println!("Please wait while we scan the disc...");
    let path = args.bd_path.as_path();
    let options = scan_options(args);
    let mode = ScanMode::Metadata;
    let ScanReport { disc, errors } =
        open_disc(path, mode, options, ScanObservers::none(), None).map_err(fatal)?;
    if disc.is_aacs_encrypted {
        eprintln!(
            "Disc is AACS-encrypted: stream data cannot be analyzed. Playlists can still be \
             listed with --list."
        );
        // The list needs no stream data.
        if !args.list {
            return Err(EXIT_ENCRYPTED);
        }
    }

    let selection = select_playlists(args, &disc)?;
    if args.list {
        return Ok(finish(&errors));
    }
    if selection.is_empty() && !args.whole {
        println!("No playlists selected. Exiting.");
        return Ok(finish(&errors));
    }

    print!("{}", select::preamble(&disc.playlists, &selection));
    let files = selection_stream_files(&disc.playlists, &selection);
    let mut scan = |progress: &mut scan::ProgressFn<'_>, cancel: &AtomicBool| {
        let observers = ScanObservers::new(progress, cancel);
        open_disc(path, ScanMode::Full, options, observers, Some(&files))
    };
    let render = RenderOptions {
        stream_diagnostics: !args.no_stream_diagnostics,
        quick_summary: !args.no_quick_summary,
    };
    scan::scan_and_report(&mut scan, &dest, &selection, render)
}

/// The folder for the report: the given one, else the disc itself.
fn report_folder(args: &BdinfoArgs) -> Result<PathBuf, u8> {
    let path = &args.bd_path;
    if !path.exists() {
        eprintln!("error: {} does not exist", path.display());
        return Err(EXIT_BAD_PATH);
    }
    let dest = match &args.report_dest {
        Some(dest) => dest,
        None if path.is_dir() => path,
        None => {
            eprintln!("error: REPORT_DEST must be given if BD_PATH is an ISO.");
            return Err(EXIT_BAD_PATH);
        }
    };
    if !dest.is_dir() {
        eprintln!(
            "error: {} does not exist or is not a directory",
            dest.display()
        );
        return Err(EXIT_BAD_PATH);
    }
    Ok(dest.clone())
}

fn scan_options(args: &BdinfoArgs) -> ScanOptions {
    let mut options = ScanOptions::default();
    options.keep_partial = !args.drop_partial;
    options
}

/// Scans the image or folder. `files` limits which stream files are read.
fn open_disc(
    path: &Path,
    mode: ScanMode,
    options: ScanOptions,
    observers: ScanObservers<'_>,
    files: Option<&BTreeSet<String>>,
) -> Result<ScanReport, BdError> {
    if is_iso_path(path) {
        open_iso(path, mode, options, files, observers)
    } else {
        open_folder(path, mode, options, files, observers)
    }
}

/// The names of the playlists to scan, in the order of the report. Given names
/// need no table and may be of any playlist; otherwise the table is printed, and
/// without `--whole` and `--list` the user chooses from it.
fn select_playlists(args: &BdinfoArgs, disc: &Disc) -> Result<Vec<String>, u8> {
    let playlists = &disc.playlists;
    if !args.mpls.is_empty() {
        println!("{}", args.mpls.join(","));
        let names = named_selection(playlists, &args.mpls);
        if names.is_empty() {
            eprintln!("error: No matching playlists found on BD");
            return Err(EXIT_NO_DISC);
        }
        return Ok(names);
    }
    let filter = PlaylistFilter {
        filter_short_playlists: !args.show_short_playlists,
        short_playlist_seconds: f64::from(args.short_playlist_seconds),
        filter_looping_playlists: !args.show_looping_playlists,
    };
    let rows = select::print_table(playlists, &filter);
    let picks = if args.whole || args.list {
        (1..=rows.len()).collect()
    } else {
        let mut input = std::io::stdin().lock();
        select::pick_rows(rows.len(), &mut input, &mut std::io::stdout())
    };
    Ok(select::row_names(playlists, &rows, &picks))
}

fn fatal(err: BdError) -> u8 {
    eprintln!("error: {err}");
    EXIT_NO_DISC
}

/// The exit code at the end of the flow, after a summary of what could not be
/// read.
fn finish(errors: &[ScanError]) -> u8 {
    if errors.is_empty() {
        return EXIT_OK;
    }
    eprintln!(
        "warning: scan completed with {}:",
        counted(errors.len(), "error")
    );
    for err in errors {
        eprintln!("warning:   {err}");
    }
    EXIT_SCAN_ERRORS
}

#[cfg(test)]
mod tests;
