//! `bdtools extract`: writes parts of a Matroska file into other files.

use std::io::StdoutLock;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bdtools::error::Error;
use bdtools::extract::{self, ChapterFormat, Destination, ParseMode, TrackJob};
use bdtools::lang::{self, Normalize, Tables};

use crate::cli::extract::{ExtractArgs, ExtractMode, TracksArgs};
use crate::cmd::{finish, finish_reported};
use crate::term::reporter::ConsoleReporter;

pub fn run(args: ExtractArgs) -> ExitCode {
    let parse_mode = if args.parse_fully {
        ParseMode::Full
    } else {
        ParseMode::Fast
    };
    match args.mode {
        ExtractMode::Tracks(args) => reported(|reporter| tracks(args, parse_mode, reporter)),
        ExtractMode::TimestampsV2(args) => reported(|reporter| {
            extract::timestamps_v2(&args.source, &args.outputs, parse_mode, reporter)
        }),
        ExtractMode::Cues(args) => {
            reported(|reporter| extract::cues(&args.source, &args.outputs, parse_mode, reporter))
        }
        ExtractMode::Attachments { source, outputs } => {
            finish(extract::attachments(&source, &outputs, parse_mode))
        }
        ExtractMode::Chapters {
            source,
            simple,
            simple_language,
            output,
        } => finish(chapter_format(simple, simple_language).and_then(|format| {
            with_destination(output, |destination| {
                extract::chapters(&source, &format, destination, parse_mode)
            })
        })),
        ExtractMode::Tags {
            source,
            no_track_tags,
            output,
        } => finish(with_destination(output, |destination| {
            extract::tags(&source, !no_track_tags, destination, parse_mode)
        })),
        ExtractMode::Cuesheet { source, output } => {
            finish(with_destination(output, |destination| {
                extract::cuesheet(&source, destination, parse_mode)
            }))
        }
    }
}

/// Runs a mode that writes only files, so that stdout is free for its progress.
fn reported(run: impl FnOnce(&mut ConsoleReporter) -> Result<(), Error>) -> ExitCode {
    let mut reporter = match ConsoleReporter::new(false, None) {
        Ok(reporter) => reporter,
        Err(err) => return finish(Err(err.into())),
    };
    let result = run(&mut reporter);
    finish_reported(result, &mut reporter)
}

fn tracks(
    args: TracksArgs,
    parse_mode: ParseMode,
    reporter: &mut ConsoleReporter,
) -> Result<(), Error> {
    bdtools::av::init(0);
    let job = TrackJob {
        mode: args.mode(),
        outputs: args.tracks.outputs,
        charset: args.charset,
        cuesheet: args.cuesheet,
        parse_mode,
    };
    extract::tracks(&args.tracks.source, &job, &Tables::builtin(), reporter)
}

fn chapter_format(simple: bool, language: Option<String>) -> Result<ChapterFormat, Error> {
    if !simple {
        return Ok(ChapterFormat::Xml);
    }
    let language = language
        .map(|language| lang::parse(&language, &Tables::builtin(), Normalize::Canonical))
        .transpose()?;
    Ok(ChapterFormat::Simple { language })
}

/// Calls `write` with the output file, or with stdout when there is none.
fn with_destination(
    output: Option<PathBuf>,
    write: impl FnOnce(Destination<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    match output.filter(|path| path != Path::new("-")) {
        Some(path) => write(Destination::File(&path)),
        None => {
            let mut stdout: StdoutLock<'_> = std::io::stdout().lock();
            write(Destination::Writer(&mut stdout))
        }
    }
}
