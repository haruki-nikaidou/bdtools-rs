//! `bdtools encode`: merges like `bdtools merge` and encodes some of the tracks.

use std::process::ExitCode;

use bdtools::mux::options::parse;
use clap::ArgMatches;

use crate::cli::encode::{ENCODE_FLAGS, EncodeArgs};
use crate::cli::merge::TRACK_FLAGS;
use crate::cmd::merge;
use crate::fail;

/// `matches` are those of the subcommand.
pub fn run(args: &EncodeArgs, matches: &ArgMatches) -> ExitCode {
    let threads = match args.threads.as_deref().map(parse::threads).transpose() {
        Ok(threads) => threads,
        Err(err) => return fail(&format!("--threads: {err}")),
    };
    let flags = TRACK_FLAGS.iter().chain(&ENCODE_FLAGS);
    let flags: Vec<&str> = flags.map(|flag| flag.name).collect();
    merge::run_with(matches, &flags, threads)
}

#[cfg(test)]
mod tests {
    use bdtools::lang::{Normalize, Tables};
    use bdtools::matroska::track::TrackKind;
    use bdtools::mux::options::EncodeSpec;
    use clap::CommandFactory as _;

    use super::*;
    use crate::cli::Cli;

    #[test]
    fn every_encode_flag_is_known_to_the_library() {
        let tables = Tables::builtin();
        for flag in ENCODE_FLAGS {
            // The value is wrong for some, but the name must not be.
            let result = parse::track_option(flag.name, "0:1", &tables, Normalize::Canonical);
            let message = result.map_or_else(|err| err.to_string(), |_| String::new());
            assert!(!message.contains("is not a track option"), "{message}");
        }
    }

    #[test]
    fn encode_options_apply_to_the_next_input_only() {
        #[rustfmt::skip]
        let args = [
            "bdtools", "encode", "-o", "out.mkv", "--video-codec", "-1:libx264", "--crf", "0:30",
            "--track-name", "0:Film", "a.mkv", "--audio-codec", "1:flac", "b.mkv",
        ];
        let matches = Cli::command().try_get_matches_from(args).expect("parse");
        let matches = matches.subcommand_matches("encode").expect("matches");
        let flags = TRACK_FLAGS.iter().chain(&ENCODE_FLAGS);
        let flags: Vec<&str> = flags.map(|flag| flag.name).collect();
        let job = merge::job(matches, &flags, Some(2), &Tables::builtin()).expect("a job");
        assert_eq!(job.global.threads, Some(2));
        let [a, b] = &job.inputs[..] else {
            panic!("{} inputs", job.inputs.len());
        };
        let spec = |input: &bdtools::mux::options::InputSpec, tid, kind| {
            input.encode_spec(tid, kind).expect("options that fit")
        };
        let video = EncodeSpec {
            encoder: "libx264".to_owned(),
            options: vec![("crf".to_owned(), "30".to_owned())],
            ..EncodeSpec::default()
        };
        assert_eq!(spec(a, 0, TrackKind::Video), Some(video));
        assert_eq!(a.track_options(0).track_name.as_deref(), Some("Film"));
        assert_eq!(spec(a, 1, TrackKind::Audio), None);
        let audio = EncodeSpec {
            encoder: "flac".to_owned(),
            ..EncodeSpec::default()
        };
        assert_eq!(spec(b, 0, TrackKind::Video), None);
        assert_eq!(spec(b, 1, TrackKind::Audio), Some(audio));
    }
}
