//! `bdtools info`: prints the elements of a Matroska file.

use std::io::{BufWriter, Write as _};
use std::process::ExitCode;

use crate::cli::info::InfoArgs;
use crate::cmd::finish;

pub fn run(args: InfoArgs) -> ExitCode {
    let (file, options) = args.into_options();
    let mut out = BufWriter::new(std::io::stdout().lock());
    let result = bdtools::info::info(&file, &options, &mut out);
    // What was printed before an error belongs in front of its message.
    let flushed = out.flush();
    finish(result.and_then(|()| Ok(flushed?)))
}
