//! The console side of [`bdtools::report::Reporter`]: messages, warnings and a
//! progress percentage.

use std::fs::File;
use std::io::{self, IsTerminal as _, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use bdtools::report::Reporter;

/// How often the progress line is drawn again when only the speed changes.
const SPEED_INTERVAL: Duration = Duration::from_secs(1);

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
    speed: Speed,
    /// When the progress line was drawn last.
    drawn: Option<Instant>,
    /// The number of characters in the progress line on the terminal.
    width: usize,
    line_open: bool,
}

/// Measures how fast pictures are encoded.
#[derive(Default)]
struct Speed {
    /// When the first pictures were done, and how many.
    start: Option<(Instant, u64)>,
    /// Pictures per second.
    fps: Option<f64>,
}

impl Speed {
    fn update(&mut self, count: u64, now: Instant) {
        let &mut (start, first) = self.start.get_or_insert((now, count));
        let seconds = now.duration_since(start).as_secs_f64();
        if count > first && seconds > 0.0 {
            self.fps = Some((count - first) as f64 / seconds);
        }
    }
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
            speed: Speed::default(),
            drawn: None,
            width: 0,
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
            self.width = 0;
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
        if self.quiet {
            return;
        }
        let now = percent(done, total);
        let tty = matches!(self.target, Target::Console { tty: true });
        let is_old = |drawn: Instant| drawn.elapsed() >= SPEED_INTERVAL;
        let has_new_speed = tty && self.speed.fps.is_some() && self.drawn.is_none_or(is_old);
        if self.percent == Some(now) && !has_new_speed {
            return;
        }
        self.percent = Some(now);
        self.drawn = Some(Instant::now());
        let line = progress_line(now, self.speed.fps);
        match &mut self.target {
            Target::Console { tty: true } => {
                let mut out = io::stdout();
                // Spaces cover the rest of a longer line.
                let _ = write!(out, "\r{line:<width$}", width = self.width);
                let _ = out.flush();
                self.width = line.len();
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

    fn encoded_frames(&mut self, count: u64) {
        self.speed.update(count, Instant::now());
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

fn progress_line(percent: u64, fps: Option<f64>) -> String {
    match fps {
        Some(fps) => format!("Progress: {percent}% ({fps:.1} fps)"),
        None => format!("Progress: {percent}%"),
    }
}

#[cfg(test)]
mod tests {
    use super::{ConsoleReporter, Duration, Instant, Speed, percent, progress_line};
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
        assert_eq!(progress_line(0, None), "Progress: 0%");
        assert_eq!(progress_line(100, None), "Progress: 100%");
        assert_eq!(progress_line(7, Some(23.96)), "Progress: 7% (24.0 fps)");
    }

    #[test]
    fn the_speed_counts_from_the_first_pictures() {
        let start = Instant::now();
        let mut speed = Speed::default();
        speed.update(10, start);
        assert_eq!(speed.fps, None);
        speed.update(10, start + Duration::from_secs(1));
        assert_eq!(speed.fps, None);
        speed.update(110, start + Duration::from_secs(4));
        assert_eq!(speed.fps, Some(25.0));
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
