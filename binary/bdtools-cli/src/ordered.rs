//! Command-line order of options.
//!
//! clap groups values by option. Subcommands whose options apply to the next
//! input (or the next action) need the order in which they were typed.
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the subcommands whose options depend on their order"
    )
)]

use clap::ArgMatches;
use clap::parser::ValueSource;

/// One value of one option, as typed on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occurrence<'a> {
    /// The clap index: ordered like the command line, but not an argv position.
    pub index: usize,
    /// The clap argument ID.
    pub id: &'a str,
    /// The position within the values `ArgMatches::get_many` yields for `id`.
    pub value: usize,
}

/// Every value given on the command line for the arguments `ids`, in
/// command-line order. Values that come from a default are left out.
///
/// `matches` must be the matches of the subcommand that defines `ids`.
pub fn occurrences<'a>(matches: &ArgMatches, ids: &[&'a str]) -> Vec<Occurrence<'a>> {
    let mut found = Vec::new();
    for &id in ids {
        // clap assigns indices to default values as well.
        if matches.value_source(id) != Some(ValueSource::CommandLine) {
            continue;
        }
        let indices = matches.indices_of(id).into_iter().flatten();
        found.extend(
            indices
                .enumerate()
                .map(|(value, index)| Occurrence { index, id, value }),
        );
    }
    found.sort_unstable_by_key(|occurrence| occurrence.index);
    found
}

#[cfg(test)]
mod tests {
    use clap::{ArgAction, CommandFactory as _, FromArgMatches as _, Parser};

    use super::occurrences;

    #[derive(Debug, Parser)]
    struct Sample {
        #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true")]
        no_audio: Vec<bool>,
        #[arg(short = 'y', long, allow_hyphen_values = true)]
        sync: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        order: Vec<String>,
        #[arg(long, default_value = "und")]
        language: String,
        inputs: Vec<String>,
    }

    const IDS: [&str; 5] = ["inputs", "language", "order", "sync", "no_audio"];

    /// The occurrences of `args` as `(id, value index)`, plus the parsed values.
    fn order_of(args: &[&str]) -> (Vec<(&'static str, usize)>, Sample) {
        let argv = std::iter::once(&"sample").chain(args);
        let matches = Sample::command().try_get_matches_from(argv).expect("parse");
        let found = occurrences(&matches, &IDS);
        assert!(
            found.is_sorted_by(|a, b| a.index < b.index),
            "indices are distinct: {found:?}"
        );
        let order = found.iter().map(|o| (o.id, o.value)).collect();
        (order, Sample::from_arg_matches(&matches).expect("typed"))
    }

    #[test]
    fn interleaved_options_come_back_in_command_line_order() {
        let (order, parsed) = order_of(&[
            "--sync",
            "0:5",
            "--no-audio",
            "a.mkv",
            "--no-audio",
            "-y",
            "-1:-7",
            "b.mkv",
            "c.mkv",
            "--sync=1:2",
            "--no-audio",
            "d.mkv",
        ]);
        assert_eq!(
            order,
            [
                ("sync", 0),
                ("no_audio", 0),
                ("inputs", 0),
                ("no_audio", 1),
                ("sync", 1),
                ("inputs", 1),
                ("inputs", 2),
                ("sync", 2),
                ("no_audio", 2),
                ("inputs", 3),
            ]
        );
        assert_eq!(parsed.sync, ["0:5", "-1:-7", "1:2"]);
        assert_eq!(parsed.no_audio, [true; 3]);
        assert_eq!(parsed.inputs, ["a.mkv", "b.mkv", "c.mkv", "d.mkv"]);
    }

    #[test]
    fn delimited_values_are_separate_occurrences() {
        let (order, parsed) = order_of(&["--order", "a,b", "x", "--order", "c"]);
        assert_eq!(
            order,
            [("order", 0), ("order", 1), ("inputs", 0), ("order", 2)]
        );
        assert_eq!(parsed.order, ["a", "b", "c"]);
    }

    #[test]
    fn defaults_are_not_occurrences() {
        let (order, parsed) = order_of(&["x"]);
        assert_eq!(order, [("inputs", 0)]);
        assert_eq!(parsed.language, "und");
        let (order, _) = order_of(&["x", "--language", "ja"]);
        assert_eq!(order, [("inputs", 0), ("language", 0)]);
    }
}
