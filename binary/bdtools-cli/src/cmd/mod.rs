//! What the subcommands do.

pub mod bdinfo;
pub mod encode;
pub mod extract;
pub mod identify;
pub mod info;
pub mod list;
pub mod merge;
pub mod propedit;

use std::process::ExitCode;

use bdtools::error::Error;

use crate::EXIT_ERROR;
use crate::term::reporter::ConsoleReporter;

/// The exit code of a run that finished but reported warnings.
const EXIT_WARNINGS: u8 = 1;

/// Prints an error as `Error: …` on stderr and returns the exit code.
fn finish(result: Result<(), Error>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

/// Closes a reported run: an error is printed through the reporter and exits
/// with 2, a run with warnings exits with 1, a clean one with 0.
fn finish_reported(result: Result<(), Error>, reporter: &mut ConsoleReporter) -> ExitCode {
    reporter.finish();
    match result {
        Err(err) => {
            reporter.error(&err.to_string());
            ExitCode::from(EXIT_ERROR)
        }
        Ok(()) if reporter.warnings() > 0 => ExitCode::from(EXIT_WARNINGS),
        Ok(()) => ExitCode::SUCCESS,
    }
}
