//! `bdtools`: the command-line front-end.

mod cli;
mod ordered;

use std::ffi::OsString;
use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory as _, FromArgMatches as _};

use crate::cli::{Cli, Command};

/// The exit code of usage errors and failed runs.
const EXIT_ERROR: u8 = 2;

fn main() -> ExitCode {
    let args = match expand_option_files(std::env::args_os(), |path| std::fs::read(path)) {
        Ok(args) => args,
        Err(message) => return fail(&message),
    };
    let matches = match Cli::command().try_get_matches_from(&args) {
        Ok(matches) => matches,
        Err(err) if is_top_level_help(&err, &args) => {
            return write_stdout(help_page(&err).as_bytes());
        }
        Err(err) => err.exit(),
    };
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    // A subcommand that needs the order of its arguments also takes its own
    // matches, `matches.subcommand_matches("<name>")`, for `ordered::occurrences`.
    match cli.command {
        Command::Completions { shell } => completions(shell),
    }
}

fn completions(shell: clap_complete::Shell) -> ExitCode {
    // Generated in memory because `generate` panics when its writer fails.
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "bdtools", &mut script);
    write_stdout(&script)
}

/// Prints `error: {message}` on stderr and returns the matching exit code.
fn fail(message: &str) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::from(EXIT_ERROR)
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => fail(&format!("cannot write to stdout: {err}")),
    }
}

/// Replaces every `@path` argument with the strings of the JSON array in that
/// file, and `@@x` with the literal `@x`. The program name and the strings that
/// come out of a file are taken as they are.
fn expand_option_files(
    args: impl IntoIterator<Item = OsString>,
    read: impl Fn(&Path) -> std::io::Result<Vec<u8>>,
) -> Result<Vec<OsString>, String> {
    let mut args = args.into_iter();
    let mut expanded: Vec<OsString> = args.next().into_iter().collect();
    for arg in args {
        if !arg.as_encoded_bytes().starts_with(b"@") {
            expanded.push(arg);
            continue;
        }
        let Some(name) = arg.to_str().and_then(|text| text.strip_prefix('@')) else {
            return Err(format!(
                "the argument '{}' is not valid Unicode",
                arg.display()
            ));
        };
        if name.starts_with('@') {
            expanded.push(name.into());
            continue;
        }
        let data = read(Path::new(name))
            .map_err(|err| format!("cannot read the option file '{name}': {err}"))?;
        let options = parse_option_file(&data).map_err(|err| {
            format!("the option file '{name}' is not a JSON array of strings: {err}")
        })?;
        expanded.extend(options.into_iter().map(OsString::from));
    }
    Ok(expanded)
}

fn parse_option_file(data: &[u8]) -> Result<Vec<String>, serde_json::Error> {
    serde_json::from_slice(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data))
}

/// Whether `err` asks for the help of `bdtools` itself rather than that of a
/// subcommand: no subcommand is named before the help flag.
fn is_top_level_help(err: &clap::Error, args: &[OsString]) -> bool {
    let is_help_flag = |arg: &OsString| arg == "-h" || arg == "--help";
    matches!(
        err.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) && args
        .iter()
        .skip(1)
        .find(|arg| is_help_flag(arg) || !arg.as_encoded_bytes().starts_with(b"-"))
        .is_none_or(is_help_flag)
}

fn help_page(err: &clap::Error) -> String {
    err.render().to_string()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;

    use clap::CommandFactory as _;

    use super::{expand_option_files, is_top_level_help};
    use crate::cli::Cli;

    /// Expands `args` with `file` as the content of `opts.json`, the only file
    /// there is.
    fn expand(args: &[&str], file: &[u8]) -> Result<Vec<OsString>, String> {
        expand_option_files(args.iter().map(OsString::from), |path| {
            if path == Path::new("opts.json") {
                Ok(file.to_vec())
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        })
    }

    #[test]
    fn an_option_file_is_replaced_in_place_by_its_strings() {
        let file = br#"["--title", "a \"quoted\" 'name' \\ \u3042", "", "two words", "@@x", "@y"]"#;
        assert_eq!(
            expand(&["bdtools", "merge", "@opts.json", "in.mkv"], file).expect("expand"),
            [
                "bdtools",
                "merge",
                "--title",
                "a \"quoted\" 'name' \\ \u{3042}",
                "",
                "two words",
                "@@x",
                "@y",
                "in.mkv",
            ]
        );
    }

    #[test]
    fn a_byte_order_mark_is_skipped() {
        let file = b"\xEF\xBB\xBF[\"-h\"]";
        assert_eq!(
            expand(&["bdtools", "@opts.json"], file).expect("expand"),
            ["bdtools", "-h"]
        );
    }

    #[test]
    fn a_doubled_at_sign_is_a_literal_one() {
        assert_eq!(
            expand(&["@bdtools", "@@opts.json", "@@", "a@b"], b"[]").expect("expand"),
            ["@bdtools", "@opts.json", "@", "a@b"]
        );
    }

    #[test]
    fn a_missing_option_file_is_named() {
        let err = expand(&["bdtools", "@none.json"], b"[]").expect_err("missing");
        assert!(
            err.starts_with("cannot read the option file 'none.json': "),
            "{err}"
        );
    }

    #[test]
    fn anything_but_an_array_of_strings_is_refused() {
        for file in [r#"{"a": "b"}"#, r#"["a", 1]"#, r#""a""#, r#"["a""#, ""] {
            let err = expand(&["bdtools", "@opts.json"], file.as_bytes()).expect_err(file);
            assert!(
                err.starts_with("the option file 'opts.json' is not a JSON array of strings: "),
                "{err}"
            );
        }
    }

    #[test]
    fn only_help_without_a_subcommand_is_top_level_help() {
        for (args, expected) in [
            (["bdtools"].as_slice(), true),
            (&["bdtools", "-h"], true),
            (&["bdtools", "--no-banner", "--help"], true),
            (&["bdtools", "--help", "completions"], true),
            (&["bdtools", "completions", "--help"], false),
            (&["bdtools", "--no-banner", "completions", "-h"], false),
            (&["bdtools", "--version"], false),
            (&["bdtools", "--nope"], false),
        ] {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            let err = Cli::command()
                .try_get_matches_from(&args)
                .expect_err("none of these run");
            assert_eq!(is_top_level_help(&err, &args), expected, "{args:?}");
        }
    }
}
