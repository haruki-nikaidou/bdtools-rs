//! The progress line of a disc scan, drawn on stderr.

use std::io::{IsTerminal as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bdinfo::scan::ScanProgress;
use bdinfo::scan::progress::{hms, progress_stats, remaining_hms};
use crossterm::style::Stylize as _;

use crate::term::caps::{ansi_supported, terminal_columns};

/// The sizes of the bar in cells. With less room there is no bar.
const BAR_MIN_CELLS: usize = 8;
const BAR_MAX_CELLS: usize = 24;

/// The shortest time between two paints for progress events.
const DRAW_EVERY: Duration = Duration::from_millis(100);
/// The time without a paint after which the clock in the line is brought up to
/// date.
const TICK_EVERY: Duration = Duration::from_secs(1);
/// How often the ticker looks whether that time is over.
const TICK_POLL: Duration = Duration::from_millis(100);
/// The time without a progress event after which a read counts as stuck. A drive
/// can try to read a damaged spot for minutes.
const STALL_AFTER: Duration = Duration::from_secs(5);

const LEAD_SCANNING: &str = "Scanning";
const LEAD_STALLED: &str = "Still scanning";

const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";
/// Goes to the first column and clears the line.
const CLEAR_LINE: &str = "\x1b[1G\x1b[K";

/// Receives what is painted.
type Ink = Box<dyn FnMut(&str) + Send>;

/// How the line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    /// With a bar, for terminals that know ANSI sequences.
    Bar,
    /// Text that is written over with a carriage return.
    Plain,
}

/// The last progress event, for paints without a new one.
struct LastEvent {
    file: String,
    done: u64,
    total: u64,
    at: Instant,
}

/// One line that shows how far a scan is.
pub struct ProgressDisplay {
    style: Style,
    start: Instant,
    /// The time of the last paint; `None` while the line is empty.
    drawn: Option<Instant>,
    /// The longest plain line so far. Shorter ones are padded to hide it.
    width: usize,
    last: Option<LastEvent>,
    /// Whether a notice has replaced the progress.
    holding: bool,
    /// Asked at every paint, because windows change their size.
    columns: fn() -> usize,
    ink: Ink,
}

impl ProgressDisplay {
    /// A display on stderr, with a bar if that is a terminal.
    pub fn new() -> Self {
        let style = if std::io::stderr().is_terminal() && ansi_supported() {
            Style::Bar
        } else {
            Style::Plain
        };
        Self::with_ink(style, Box::new(write_stderr))
    }

    fn with_ink(style: Style, ink: Ink) -> Self {
        Self {
            style,
            start: Instant::now(),
            drawn: None,
            width: 0,
            last: None,
            holding: false,
            columns: terminal_columns,
            ink,
        }
    }

    pub fn is_styled(&self) -> bool {
        self.style == Style::Bar
    }

    /// Shows a progress event, unless the last paint was only just now. The end of
    /// the scan is always shown.
    pub fn observe(&mut self, progress: &ScanProgress<'_>) {
        self.last = Some(LastEvent {
            file: progress.file.to_owned(),
            done: progress.done,
            total: progress.total,
            at: Instant::now(),
        });
        let is_due = self.drawn.is_none_or(|at| at.elapsed() >= DRAW_EVERY);
        if is_due || progress.done == progress.total {
            self.paint(progress, LEAD_SCANNING);
        }
    }

    /// Paints the last event again when the line has not changed for a while, so
    /// that the clock goes on while a read takes long.
    ///
    /// A plain line stays: in a pipe or a log it would only be repeated.
    fn tick(&mut self) {
        let is_due = self.drawn.is_some_and(|at| at.elapsed() >= TICK_EVERY);
        if self.style == Style::Plain || self.holding || !is_due {
            return;
        }
        let Some(last) = self.last.take() else {
            return;
        };
        let progress = ScanProgress {
            file: &last.file,
            done: last.done,
            total: last.total,
        };
        self.paint(&progress, lead_after(last.at.elapsed()));
        self.last = Some(last);
    }

    fn paint(&mut self, progress: &ScanProgress<'_>, lead: &str) {
        let elapsed = self.start.elapsed();
        match self.style {
            Style::Bar => {
                let line = bar_line(progress, elapsed, (self.columns)(), lead);
                self.draw(&format!("{HIDE_CURSOR}{CLEAR_LINE}{line}"));
            }
            Style::Plain => self.draw_plain(&plain_line(progress, elapsed, lead)),
        }
    }

    /// Replaces the progress with a text, until [`clear`](Self::clear).
    pub fn notice(&mut self, text: &str) {
        self.holding = true;
        match self.style {
            Style::Bar => self.draw(&format!("{CLEAR_LINE}{text}")),
            Style::Plain => self.draw_plain(text),
        }
    }

    /// Empties the line, if there is anything on it, and shows the cursor again.
    pub fn clear(&mut self) {
        self.last = None;
        self.holding = false;
        if self.drawn.take().is_none() {
            return;
        }
        match self.style {
            Style::Bar => (self.ink)(&format!("{CLEAR_LINE}{SHOW_CURSOR}")),
            Style::Plain => (self.ink)(&format!("\r{:width$}\r", "", width = self.width)),
        }
    }

    fn draw_plain(&mut self, line: &str) {
        self.width = self.width.max(line.chars().count());
        self.draw(&format!("\r{line:<width$}", width = self.width));
    }

    fn draw(&mut self, text: &str) {
        self.drawn = Some(Instant::now());
        (self.ink)(text);
    }
}

/// A progress line is not worth failing for: a closed stderr is ignored.
fn write_stderr(text: &str) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(text.as_bytes());
    let _ = err.flush();
}

/// How the line begins, by the time since the last progress event.
fn lead_after(silence: Duration) -> &'static str {
    if silence >= STALL_AFTER {
        LEAD_STALLED
    } else {
        LEAD_SCANNING
    }
}

/// Percent, file and times.
fn details(progress: &ScanProgress<'_>, elapsed: Duration) -> String {
    let (percent, elapsed, remaining) = progress_stats(progress.done, progress.total, elapsed);
    format!(
        "{percent:>3}% - {} | Elapsed: {} | Remaining: {}",
        progress.file,
        hms(elapsed),
        remaining_hms(progress.done, remaining)
    )
}

fn plain_line(progress: &ScanProgress<'_>, elapsed: Duration, lead: &str) -> String {
    format!("{lead} {}", details(progress, elapsed))
}

/// The line with a bar that fits into `columns`. One cell stays free, so that the
/// cursor does not wrap. Without room for a bar it is the plain line, cut off.
fn bar_line(progress: &ScanProgress<'_>, elapsed: Duration, columns: usize, lead: &str) -> String {
    let details = details(progress, elapsed);
    let columns = columns.saturating_sub(1);
    let used = lead.chars().count() + " [] ".len() + details.chars().count();
    let cells = columns.saturating_sub(used).min(BAR_MAX_CELLS);
    if cells < BAR_MIN_CELLS {
        let line = format!("{lead} {details}");
        return line.chars().take(columns).collect();
    }
    let (percent, ..) = progress_stats(progress.done, progress.total, elapsed);
    let filled = usize::try_from(percent).map_or(cells, |percent| cells.min(percent * cells / 100));
    format!(
        "{lead} [{}{}] {details}",
        "█".repeat(filled).cyan(),
        "░".repeat(cells - filled).dark_grey()
    )
}

/// The display, also after a panic of the other thread that uses it.
pub fn locked(display: &Mutex<ProgressDisplay>) -> MutexGuard<'_, ProgressDisplay> {
    display.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A thread that keeps the clock of a display with a bar going, even while the
/// thread that scans waits for a read.
pub struct StallTicker {
    stop: Arc<AtomicBool>,
    /// `None` for a plain display, which has no use for it.
    thread: Option<JoinHandle<()>>,
}

impl StallTicker {
    pub fn start(display: &Arc<Mutex<ProgressDisplay>>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = locked(display).is_styled().then(|| {
            let display = Arc::clone(display);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    // Unlike a sleep, this ends at once when `stop` is called.
                    std::thread::park_timeout(TICK_POLL);
                    locked(&display).tick();
                }
            })
        });
        Self { stop, thread }
    }

    /// Ends the thread. After this nothing is painted any more.
    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread {
            thread.thread().unpark();
            // Should it have panicked, the display is still usable.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;
