//! What the terminal behind stdout can render.

use std::io::IsTerminal as _;

/// The width assumed when the terminal does not tell its own.
const FALLBACK_COLUMNS: usize = 80;

/// Probed once per run and passed down, so that rendering depends on nothing
/// but its arguments.
#[derive(Debug, Clone, Copy)]
pub struct Capabilities {
    /// Whether stdout is a terminal rather than a pipe or a file.
    pub tty: bool,
    /// Whether that terminal renders ANSI escape sequences.
    pub ansi: bool,
    /// Whether `NO_COLOR` is set to any value (<https://no-color.org>).
    pub no_color: bool,
    /// The terminal's width in cells.
    pub columns: usize,
}

impl Capabilities {
    /// Probes the stdout of this process.
    pub fn probe() -> Self {
        Self {
            tty: std::io::stdout().is_terminal(),
            ansi: ansi_supported(),
            no_color: std::env::var_os("NO_COLOR").is_some(),
            columns: terminal_columns(),
        }
    }

    /// Whether colors may be written.
    pub fn colors(&self) -> bool {
        self.tty && self.ansi && !self.no_color
    }
}

/// Whether the console renders ANSI sequences. The first call on Windows also
/// switches the console's virtual-terminal mode on.
#[cfg(windows)]
pub fn ansi_supported() -> bool {
    crossterm::ansi_support::supports_ansi()
}

/// Whether the console renders ANSI sequences: always, outside Windows.
#[cfg(not(windows))]
pub fn ansi_supported() -> bool {
    true
}

/// The terminal's width in cells.
pub fn terminal_columns() -> usize {
    crossterm::terminal::size().map_or(FALLBACK_COLUMNS, |(columns, _)| usize::from(columns))
}
