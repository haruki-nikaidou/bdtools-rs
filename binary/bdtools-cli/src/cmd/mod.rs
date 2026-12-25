//! What the subcommands do.

pub mod info;

use std::process::ExitCode;

use bdtools::error::Error;

use crate::EXIT_ERROR;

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
