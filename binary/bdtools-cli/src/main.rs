//! `bdtools`: the command-line front-end.

mod cli;
mod cmd;
mod ordered;
mod term;

use std::ffi::OsString;
use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory as _, FromArgMatches as _};

use crate::cli::{Cli, Command};
use crate::term::banner;
use crate::term::caps::Capabilities;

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
            // clap stops at the help flag, before there is a `Cli` to ask.
            let no_banner = args.iter().any(|arg| arg == "--no-banner");
            return write_stdout(help_page(&Capabilities::probe(), no_banner).as_bytes());
        }
        Err(err) => err.exit(),
    };
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    // A subcommand that needs the order of its arguments also takes its own
    // matches, `matches.subcommand_matches("<name>")`, for `ordered::occurrences`.
    match cli.command {
        Command::Bdinfo(args) => cmd::bdinfo::run(&args, cli.no_banner),
        Command::Completions { shell } => completions(shell),
        Command::Encode(args) => {
            let matches = matches.subcommand_matches("encode");
            cmd::encode::run(&args, matches.expect("the matches of the subcommand"))
        }
        Command::Extract(args) => cmd::extract::run(args),
        Command::Identify(args) => cmd::identify::run(args),
        Command::Info(args) => cmd::info::run(args),
        Command::List(args) => cmd::list::run(&args),
        Command::Merge(_) => {
            let matches = matches.subcommand_matches("merge");
            cmd::merge::run(matches.expect("the matches of the subcommand"))
        }
        Command::Propedit(args) => {
            let matches = matches.subcommand_matches("propedit");
            cmd::propedit::run(&args, matches.expect("the matches of the subcommand"))
        }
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

/// The help card printed under the banner: clap's default without its leading
/// `about` line, because the banner already carries the tagline.
const BANNER_HELP_TEMPLATE: &str = "{usage-heading} {usage}\n\n{all-args}";

/// The top-level help as printed: the banner header and a blank line unless
/// declined, then clap's text, styled only where `caps` allows colors. `-h`
/// and `--help` print the same card.
fn help_page(caps: &Capabilities, no_banner: bool) -> String {
    let mut command = Cli::command();
    if !no_banner {
        command = command.help_template(BANNER_HELP_TEMPLATE);
    }
    let help = command.render_help();
    let help = if caps.colors() {
        help.ansi().to_string()
    } else {
        help.to_string()
    };
    if no_banner {
        help
    } else {
        format!("{}\n{help}", banner::header(caps))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;

    use clap::CommandFactory as _;

    use super::{expand_option_files, help_page, is_top_level_help};
    use crate::cli::Cli;
    use crate::term::caps::Capabilities;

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
    #[test]
    fn the_help_is_styled_only_where_colors_are_allowed() {
        let color = Capabilities {
            tty: true,
            ansi: true,
            no_color: false,
            columns: 80,
        };
        let page = help_page(&color, false);
        assert!(page.starts_with('█'), "{page}");
        assert!(help_page(&color, true).contains('\x1b'));
        let colorless = Capabilities {
            no_color: true,
            ..color
        };
        assert!(!help_page(&colorless, false).contains('\x1b'));
    }

    #[test]
    fn the_tagline_is_printed_once() {
        let plain = Capabilities {
            tty: false,
            ansi: false,
            no_color: false,
            columns: 80,
        };
        for no_banner in [false, true] {
            let page = help_page(&plain, no_banner);
            assert_eq!(page.matches(crate::cli::TAGLINE).count(), 1, "{page}");
            assert!(
                page.contains("Usage: bdtools [OPTIONS] <COMMAND>"),
                "{page}"
            );
        }
    }
}
