//! `bdtools identify`: prints what an input consists of.

use std::io::Write as _;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use bdtools::context::{AppInfo, Context};
use bdtools::identify::{Format, Outcome, identify};
use bdtools::lang::Tables;
use bdtools::rng::UidSource;

use crate::cli::identify::IdentifyArgs;
use crate::cmd::{finish, finish_reported};
use crate::term::reporter::ConsoleReporter;

/// The exit code for a file of unknown type when the output is text.
const EXIT_UNKNOWN_TYPE: u8 = 3;

pub fn run(args: IdentifyArgs) -> ExitCode {
    let (input, format) = args.into_input();
    // Quiet, because stdout is for the description alone.
    let mut reporter = match ConsoleReporter::new(true, None) {
        Ok(reporter) => reporter,
        Err(err) => return finish(Err(err.into())),
    };
    let mut ctx = Context {
        langs: &Tables::builtin(),
        uids: UidSource::Os,
        cancel: &AtomicBool::new(false),
        now: None,
        app: AppInfo::default(),
    };
    let mut out = std::io::stdout().lock();
    let result = identify(&input, format, &mut ctx, &mut reporter, &mut out);
    let flushed = out.flush();
    match result.and_then(|outcome| flushed.map(|()| outcome).map_err(Into::into)) {
        Ok(Outcome::Unrecognized) if format == Format::Text => ExitCode::from(EXIT_UNKNOWN_TYPE),
        // A description that came with warnings exits with 1, like every other run.
        result => finish_reported(result.map(|_| ()), &mut reporter),
    }
}
