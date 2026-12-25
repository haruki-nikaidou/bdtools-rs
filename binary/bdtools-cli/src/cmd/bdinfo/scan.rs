//! Reading the stream files of the selection and writing the report.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use bdinfo::error::BdError;
use bdinfo::playlist::order::selection_order;
use bdinfo::report::{RenderOptions, file_name, render_with};
use bdinfo::scan::{Disc, ScanProgress, ScanReport, ShortStreamFile};

use super::cancel::{CancelWatch, RawMode, observe};
use super::{EXIT_BAD_PATH, EXIT_CANCELLED, fatal, finish};
use crate::term::progress::{ProgressDisplay, StallTicker, locked};

/// Is told how far a scan is.
pub type ProgressFn<'a> = dyn FnMut(ScanProgress<'_>) + 'a;

/// Scans the disc, telling the first argument about the progress, until the second
/// one becomes true.
pub type ScanFn<'a> =
    dyn FnMut(&mut ProgressFn<'_>, &AtomicBool) -> Result<ScanReport, BdError> + 'a;

/// Runs `scan` behind a progress display and writes the report into the folder
/// `dest`, with the playlists in the order of `selection`.
pub fn scan_and_report(
    scan: &mut ScanFn<'_>,
    dest: &Path,
    selection: &[String],
    options: RenderOptions,
) -> Result<u8, u8> {
    let display = Arc::new(Mutex::new(ProgressDisplay::new()));
    let scanned = watch_scan(scan, &display);
    locked(&display).clear();
    let ScanReport { disc, errors } = match scanned {
        Ok(report) => report,
        Err(BdError::ScanCancelled) => {
            eprintln!("Scan cancelled.");
            return Err(EXIT_CANCELLED);
        }
        Err(err) => return Err(fatal(err)),
    };
    if errors.is_empty() {
        println!("Scan completed successfully.");
    } else {
        println!("Scan completed with errors (see report).");
    }
    println!("Please wait while we generate the report...");
    let order = selection_order(&disc.playlists, selection);
    save(dest, &disc, &render_with(&disc, &order, &errors, options))?;
    println!("Report saved to: {}", dest.display());
    for short in disc.short_stream_files() {
        eprintln!("{}", short_stream_line(&short));
    }
    Ok(finish(&errors))
}

/// Runs `scan` while `display` shows its progress and Ctrl+C cancels it.
///
/// Only a styled display catches Ctrl+C, in raw mode. Without one the key keeps
/// its usual effect, and there is no hidden cursor that it could leave behind.
fn watch_scan(
    scan: &mut ScanFn<'_>,
    display: &Arc<Mutex<ProgressDisplay>>,
) -> Result<ScanReport, BdError> {
    let cancel = AtomicBool::new(false);
    let mut watch = CancelWatch::default();
    // Left at the end of this function: in raw mode a line break does not go
    // back to the first column.
    let raw_mode = RawMode::enter(locked(display).is_styled());
    let ticker = StallTicker::start(display);
    let mut progress = |progress: ScanProgress<'_>| {
        observe(
            &mut locked(display),
            &mut watch,
            &cancel,
            &raw_mode,
            &progress,
        );
    };
    let scanned = scan(&mut progress, &cancel);
    ticker.stop();
    scanned
}

fn save(dest: &Path, disc: &Disc, report: &str) -> Result<(), u8> {
    let path = dest.join(file_name(&disc.volume_label));
    std::fs::write(&path, report).map_err(|err| {
        eprintln!("error: cannot write {}: {err}", path.display());
        EXIT_BAD_PATH
    })
}

/// The line about a stream file that ends too early. It is only a notice, because
/// the end of a file is no read error.
pub fn short_stream_line(short: &ShortStreamFile) -> String {
    format!("warning: {}", short.notice())
}
