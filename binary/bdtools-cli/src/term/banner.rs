//! The header above the top-level help and at the start of a `bdinfo` session,
//! in the widest form the terminal can render: a framed wordmark, a one-line
//! color chip, or a plain line.

use std::fmt::Write as _;

use crate::cli::TAGLINE;
use crate::term::caps::Capabilities;

const VERSION: &str = env!("CARGO_PKG_VERSION");

// Written as SGR escapes because crossterm's own styling drops colors by
// itself under `NO_COLOR`, which would override the form chosen here.

/// The accent color, `rgb(242, 166, 90)`, as the text color.
const ACCENT_FG: &str = "\x1b[38;2;242;166;90m";
/// The accent color as the background.
const ACCENT_BG: &str = "\x1b[48;2;242;166;90m";
/// The text color on an accent background, `rgb(20, 17, 12)`.
const ON_ACCENT_FG: &str = "\x1b[38;2;20;17;12m";
const RESET: &str = "\x1b[0m";

/// "bdtools", one string per row, each [`WORDMARK_CELLS`] wide.
const WORDMARK: [&str; 5] = [
    "▄▄       ▄▄  ▄▄              ▄▄       ",
    "██       ██  ██              ██       ",
    "████▄ ▄████ ▀██▀ ▄███▄ ▄███▄ ██  ▄█▀▀▀",
    "██ ██ ██ ██  ██  ██ ██ ██ ██ ██  ▀███▄",
    "████▀ ▀████  ▀██ ▀███▀ ▀███▀ ██▄ ▄▄▄█▀",
];

const WORDMARK_CELLS: usize = 38;

/// The width of a framed row: the wordmark, a space and a rail on either side.
/// Narrower terminals get the chip.
const BANNER_CELLS: usize = WORDMARK_CELLS + 4;

/// The header for `caps`, ending in a newline.
pub fn header(caps: &Capabilities) -> String {
    if !caps.colors() {
        plain()
    } else if caps.columns < BANNER_CELLS {
        chip()
    } else {
        banner()
    }
}

/// What a session prints first: the header and a blank line, or nothing when
/// the banner is declined or stdout is not a terminal.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called by the bdinfo subcommand")
)]
pub fn session_header(caps: &Capabilities, no_banner: bool) -> String {
    if no_banner || !caps.tty {
        String::new()
    } else {
        format!("{}\n", header(caps))
    }
}

fn banner() -> String {
    let inner = BANNER_CELLS - 2;
    let mut out = format!("█{}█\n", "▀".repeat(inner));
    for row in WORDMARK {
        // Writing to a `String` cannot fail.
        let _ = writeln!(out, "█ {ACCENT_FG}{row}{RESET} █");
    }
    let _ = writeln!(out, "█{}█", "▄".repeat(inner));
    out.push_str(&plain());
    out
}

fn chip() -> String {
    format!("{ACCENT_BG}{ON_ACCENT_FG} bdtools {VERSION} {RESET}  {TAGLINE}\n")
}

fn plain() -> String {
    format!("bdtools {VERSION} - {TAGLINE}\n")
}

#[cfg(test)]
mod tests {
    use super::{TAGLINE, VERSION, WORDMARK, header, session_header};
    use crate::term::caps::Capabilities;

    const WIDE: Capabilities = Capabilities {
        tty: true,
        ansi: true,
        no_color: false,
        columns: 120,
    };

    fn plain_line() -> String {
        format!("bdtools {VERSION} - {TAGLINE}\n")
    }

    #[test]
    fn every_wordmark_row_is_38_cells() {
        for row in WORDMARK {
            assert_eq!(row.chars().count(), 38, "{row:?}");
        }
    }

    #[test]
    fn a_color_terminal_gets_the_framed_wordmark() {
        let mut expected = format!("█{}█\n", "▀".repeat(40));
        for row in WORDMARK {
            expected += &format!("█ \x1b[38;2;242;166;90m{row}\x1b[0m █\n");
        }
        expected += &format!("█{}█\n", "▄".repeat(40));
        expected += &plain_line();
        assert_eq!(header(&WIDE), expected);
        assert_eq!(
            header(&Capabilities {
                columns: 42,
                ..WIDE
            }),
            expected
        );
    }

    #[test]
    fn a_narrow_color_terminal_gets_the_chip() {
        assert_eq!(
            header(&Capabilities {
                columns: 41,
                ..WIDE
            }),
            format!(
                "\x1b[48;2;242;166;90m\x1b[38;2;20;17;12m bdtools {VERSION} \x1b[0m  {TAGLINE}\n"
            )
        );
    }

    #[test]
    fn without_color_the_header_is_the_plain_line() {
        for caps in [
            Capabilities { tty: false, ..WIDE },
            Capabilities {
                ansi: false,
                ..WIDE
            },
            Capabilities {
                no_color: true,
                ..WIDE
            },
            Capabilities {
                no_color: true,
                columns: 20,
                ..WIDE
            },
        ] {
            assert_eq!(header(&caps), plain_line(), "{caps:?}");
        }
    }

    #[test]
    fn a_session_opens_with_the_header_only_on_a_terminal() {
        let piped = Capabilities { tty: false, ..WIDE };
        let colorless = Capabilities {
            no_color: true,
            ..WIDE
        };
        assert_eq!(session_header(&WIDE, false), format!("{}\n", header(&WIDE)));
        assert_eq!(
            session_header(&colorless, false),
            format!("{}\n", plain_line())
        );
        assert_eq!(session_header(&WIDE, true), "");
        assert_eq!(session_header(&piped, false), "");
    }
}
