//! A display whose paints can be read.

use std::sync::{Arc, Mutex};

use super::{ProgressDisplay, Style};

/// What was painted, one text per paint.
#[derive(Clone, Default)]
pub struct Painted(Arc<Mutex<Vec<String>>>);

impl Painted {
    pub fn all(&self) -> Vec<String> {
        self.0.lock().expect("the recorder").clone()
    }

    pub fn len(&self) -> usize {
        self.all().len()
    }

    pub fn last(&self) -> String {
        self.all().last().expect("a paint").clone()
    }
}

fn recording(style: Style) -> (ProgressDisplay, Painted) {
    let painted = Painted::default();
    let recorder = painted.clone();
    let ink = move |text: &str| {
        let mut paints = recorder.0.lock().expect("the recorder");
        paints.push(text.to_owned());
    };
    let mut display = ProgressDisplay::with_ink(style, Box::new(ink));
    display.columns = || 120;
    (display, painted)
}

/// A display with a bar, 120 columns wide.
pub fn recording_display() -> (ProgressDisplay, Painted) {
    recording(Style::Bar)
}

pub fn recording_plain_display() -> (ProgressDisplay, Painted) {
    recording(Style::Plain)
}
