//! Ctrl+C during a scan: the first press ends the scan in an orderly way, the
//! second one the program.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bdinfo::scan::ScanProgress;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;

use super::EXIT_CANCELLED;
use crate::term::progress::ProgressDisplay;

/// Whether the scan has already been asked to end.
#[derive(Debug, Default)]
pub struct CancelWatch {
    cancelling: bool,
}

/// What follows from a look at the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// Leave the program without waiting for the scan.
    Exit,
}

/// Updates `display` and reacts to Ctrl+C. Called at every progress event.
pub fn observe(
    display: &mut ProgressDisplay,
    watch: &mut CancelWatch,
    cancel: &AtomicBool,
    raw_mode: &RawMode,
    progress: &ScanProgress<'_>,
) {
    let pressed = raw_mode.ctrl_c_pressed();
    if tick(display, watch, cancel, pressed, progress) == Step::Exit {
        // `exit` runs no destructors.
        raw_mode.leave();
        std::process::exit(i32::from(EXIT_CANCELLED));
    }
}

/// The part of [`observe`] without the terminal.
pub fn tick(
    display: &mut ProgressDisplay,
    watch: &mut CancelWatch,
    cancel: &AtomicBool,
    pressed: bool,
    progress: &ScanProgress<'_>,
) -> Step {
    match (watch.cancelling, pressed) {
        (false, false) => display.observe(progress),
        (false, true) => {
            watch.cancelling = true;
            cancel.store(true, Ordering::Relaxed);
            display.notice("Cancelling...");
        }
        // The notice stays.
        (true, false) => {}
        (true, true) => {
            display.clear();
            return Step::Exit;
        }
    }
    Step::Continue
}

/// The raw mode of the terminal, in which Ctrl+C is a key like any other. Dropping
/// this leaves it.
#[derive(Debug)]
pub struct RawMode {
    active: bool,
}

impl RawMode {
    /// Enters raw mode if `wanted`. When that fails, Ctrl+C keeps its usual effect.
    pub fn enter(wanted: bool) -> Self {
        Self {
            active: wanted && terminal::enable_raw_mode().is_ok(),
        }
    }

    fn leave(&self) {
        if self.active {
            // There is nothing left to try when this fails.
            let _ = terminal::disable_raw_mode();
        }
    }

    /// Takes all waiting events and tells whether Ctrl+C was among them.
    fn ctrl_c_pressed(&self) -> bool {
        let mut pressed = false;
        while self.active && crossterm::event::poll(Duration::ZERO).unwrap_or(false) {
            let Ok(event) = crossterm::event::read() else {
                break;
            };
            pressed |= is_ctrl_c(&event);
        }
        pressed
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Windows also reports the release of a key, which does not count.
fn is_ctrl_c(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind == KeyEventKind::Press
        && key.code == KeyCode::Char('c')
        && key.modifiers.contains(KeyModifiers::CONTROL))
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyEvent, KeyEventState};

    use super::*;
    use crate::term::progress::testing::recording_display;

    #[test]
    fn the_first_press_cancels_and_the_second_exits() {
        // The end of a scan is always painted, so no throttle hides a paint.
        let progress = ScanProgress {
            file: "00000.M2TS",
            done: 100,
            total: 100,
        };
        let (mut display, painted) = recording_display();
        let mut watch = CancelWatch::default();
        let cancel = AtomicBool::new(false);
        let mut tick = |pressed| tick(&mut display, &mut watch, &cancel, pressed, &progress);

        assert_eq!(tick(false), Step::Continue);
        assert!(painted.last().contains("Scanning ["));
        assert!(!cancel.load(Ordering::Relaxed));

        assert_eq!(tick(true), Step::Continue);
        assert_eq!(painted.last(), "\x1b[1G\x1b[KCancelling...");
        assert!(cancel.load(Ordering::Relaxed));

        assert_eq!(tick(false), Step::Continue);
        assert_eq!(painted.len(), 2, "the notice stays");

        assert_eq!(tick(true), Step::Exit);
        assert_eq!(painted.last(), "\x1b[1G\x1b[K\x1b[?25h");
    }

    #[test]
    fn only_the_press_of_ctrl_c_counts() {
        let key = |code, modifiers, kind| {
            Event::Key(KeyEvent {
                code,
                modifiers,
                kind,
                state: KeyEventState::NONE,
            })
        };
        let (c, control) = (KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(is_ctrl_c(&key(c, control, KeyEventKind::Press)));
        assert!(!is_ctrl_c(&key(c, control, KeyEventKind::Release)));
        assert!(!is_ctrl_c(&key(c, KeyModifiers::NONE, KeyEventKind::Press)));
        assert!(!is_ctrl_c(&key(
            KeyCode::Char('x'),
            control,
            KeyEventKind::Press
        )));
    }

    #[test]
    fn unwanted_raw_mode_is_not_entered() {
        let raw_mode = RawMode::enter(false);
        assert!(!raw_mode.active);
        assert!(!raw_mode.ctrl_c_pressed());
    }
}
