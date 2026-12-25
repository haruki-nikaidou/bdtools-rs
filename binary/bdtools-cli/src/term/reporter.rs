//! The console side of [`bdtools::report::Reporter`]: messages, warnings and a
//! progress percentage.

#![cfg_attr(
    not(test),
    expect(dead_code, reason = "used by the subcommands that report warnings")
)]

use std::fs::File;
use std::io::{self, IsTerminal as _, Write as _};
use std::path::Path;

use bdtools::report::Reporter;

/// Where the lines go.
enum Target {
    /// Messages and progress on stdout, warnings and errors on stderr.
    Console {
        /// Whether stdout is a terminal, so progress redraws one line.
        tty: bool,
    },
    /// Everything in one file (`--redirect-output`).
    File(File),
}

/// Prints what a library run reports and counts its warnings.
pub struct ConsoleReporter {
    target: Target,
    quiet: bool,
    warnings: usize,
    percent: Option<u64>,
    line_open: bool,
}

impl ConsoleReporter {
    /// A reporter for the console, or for `redirect` when given. `quiet`
    /// leaves out messages and progress; warnings and errors always appear.
    pub fn new(quiet: bool, redirect: Option<&Path>) -> io::Result<Self> {
        let target = match redirect {
            Some(path) => Target::File(File::create(path)?),
            None => Target::Console {
                tty: io::stdout().is_terminal(),
            },
        };
        Ok(Self {
            target,
            quiet,
            warnings: 0,
            percent: None,
            line_open: false,
        })
    }

    /// How many warnings were reported so far.
    pub const fn warnings(&self) -> usize {
        self.warnings
    }

    /// Prints `Error: {msg}`.
    pub fn error(&mut self, msg: &str) {
        self.important(&format!("Error: {msg}"));
    }

    /// Ends a progress line that is still open on the terminal.
    pub fn finish(&mut self) {
        if self.line_open {
            self.line_open = false;
            let mut out = io::stdout();
            // The line is cosmetic; a closed stdout is not an error here.
            let _ = writeln!(out);
        }
    }

    /// A line of regular output.
    fn regular(&mut self, line: &str) {
        self.finish();
        match &mut self.target {
            Target::Console { .. } => {
                let _ = writeln!(io::stdout(), "{line}");
            }
            Target::File(file) => {
                let _ = writeln!(file, "{line}");
            }
        }
    }

    /// A line that appears even under `--quiet`.
    fn important(&mut self, line: &str) {
        self.finish();
        match &mut self.target {
            Target::Console { .. } => {
                let _ = writeln!(io::stderr(), "{line}");
            }
            Target::File(file) => {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

impl Reporter for ConsoleReporter {
    fn info(&mut self, msg: &str) {
        if !self.quiet {
            self.regular(msg);
        }
    }

    fn warn(&mut self, msg: &str) {
        self.warnings += 1;
        self.important(&format!("Warning: {msg}"));
    }

    fn progress(&mut self, done: u64, total: u64) {
        let now = percent(done, total);
        if self.quiet || self.percent == Some(now) {
            return;
        }
        self.percent = Some(now);
        let line = progress_line(now);
        match &mut self.target {
            Target::Console { tty: true } => {
                let mut out = io::stdout();
                let _ = write!(out, "\r{line}");
                let _ = out.flush();
                self.line_open = true;
            }
            Target::Console { tty: false } => {
                let _ = writeln!(io::stdout(), "{line}");
            }
            Target::File(file) => {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

/// `done` of `total` as a whole percentage, at most 100; 0 when the total is
/// unknown.
fn percent(done: u64, total: u64) -> u64 {
    if total == 0 {
        return 0;
    }
    let ratio = u128::from(done) * 100 / u128::from(total);
    u64::try_from(ratio.min(100)).unwrap_or(100)
}

fn progress_line(percent: u64) -> String {
    format!("Progress: {percent}%")
}

#[cfg(test)]
mod tests {
    use super::{ConsoleReporter, percent, progress_line};
    use bdtools::report::Reporter as _;

    #[test]
    fn percent_is_whole_and_capped() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(5, 0), 0);
        assert_eq!(percent(0, 10), 0);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(2, 3), 66);
        assert_eq!(percent(10, 10), 100);
        assert_eq!(percent(11, 10), 100);
        assert_eq!(percent(u64::MAX, u64::MAX), 100);
        assert_eq!(percent(u64::MAX / 2, u64::MAX), 49);
    }

    #[test]
    fn progress_line_names_the_percentage() {
        assert_eq!(progress_line(0), "Progress: 0%");
        assert_eq!(progress_line(100), "Progress: 100%");
    }

    #[test]
    fn a_redirected_run_writes_every_line_to_the_file() {
        let path = std::env::temp_dir().join(format!(
            "bdtools-reporter-{}-{:?}.txt",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut reporter = ConsoleReporter::new(false, Some(&path)).expect("create the file");
        reporter.info("Using playlist 00000.MPLS");
        reporter.progress(1, 4);
        reporter.progress(1, 4);
        reporter.warn("frame dropped");
        reporter.progress(4, 4);
        reporter.error("cannot write");
        reporter.finish();
        assert_eq!(reporter.warnings(), 1);
        drop(reporter);
        let text = std::fs::read_to_string(&path).expect("read the file");
        std::fs::remove_file(&path).expect("remove the file");
        assert_eq!(
            text,
            "Using playlist 00000.MPLS\nProgress: 25%\nWarning: frame dropped\nProgress: 100%\nError: cannot write\n"
        );
    }

    #[test]
    fn quiet_keeps_warnings_and_errors_only() {
        let path = std::env::temp_dir().join(format!(
            "bdtools-reporter-quiet-{}-{:?}.txt",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut reporter = ConsoleReporter::new(true, Some(&path)).expect("create the file");
        reporter.info("hidden");
        reporter.progress(1, 2);
        reporter.warn("shown");
        reporter.error("shown too");
        assert_eq!(reporter.warnings(), 1);
        drop(reporter);
        let text = std::fs::read_to_string(&path).expect("read the file");
        std::fs::remove_file(&path).expect("remove the file");
        assert_eq!(text, "Warning: shown\nError: shown too\n");
    }
}
