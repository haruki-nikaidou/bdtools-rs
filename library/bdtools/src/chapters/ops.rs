//! Moving and cutting chapters.

use crate::ebml::{Element, Value};
use crate::matroska::chapters::{time_end, time_start};
use crate::matroska::schema::ids;

/// Maps every time `t` to `t * num / den + offset`. Times that end up in front of the start of the
/// file are moved to it.
///
/// # Panics
///
/// Panics when `den` is 0.
pub fn shift_scale(mut chapters: Element, offset: i64, num: u64, den: u64) -> Element {
    shift_scale_below(&mut chapters, offset, num, den);
    chapters
}

fn shift_scale_below(parent: &mut Element, offset: i64, num: u64, den: u64) {
    for child in parent.children_mut() {
        match &mut child.value {
            Value::Uint(time)
                if matches!(child.id, ids::CHAPTER_TIME_START | ids::CHAPTER_TIME_END) =>
            {
                let scaled = u128::from(*time) * u128::from(num) + u128::from(den) / 2;
                let scaled = u64::try_from(scaled / u128::from(den)).unwrap_or(u64::MAX);
                *time = scaled.saturating_add_signed(offset);
            }
            Value::Master(_) => shift_scale_below(child, offset, num, den),
            _ => {}
        }
    }
}

/// Keeps the chapters that overlap the time from `start` to `end` (`None`: the end of the file)
/// and cuts them to it. A chapter without an end lasts until the next one on its level, or until
/// its parent ends. With `rebase`, `start` becomes 0. Editions without chapters are removed.
pub fn clip(mut chapters: Element, start: u64, end: Option<u64>, rebase: bool) -> Element {
    let range = Range {
        start,
        end: end.unwrap_or(u64::MAX),
        base: if rebase { start } else { 0 },
    };
    chapters.children_mut().retain_mut(|edition| {
        if edition.id != ids::EDITION_ENTRY {
            return true;
        }
        clip_atoms(edition, u64::MAX, &range);
        edition.find(ids::CHAPTER_ATOM).is_some()
    });
    chapters
}

struct Range {
    start: u64,
    end: u64,
    /// Subtracted from every time that is kept.
    base: u64,
}

fn clip_atoms(parent: &mut Element, parent_end: u64, range: &Range) {
    let mut starts: Vec<u64> = parent
        .find_all(ids::CHAPTER_ATOM)
        .filter_map(time_start)
        .collect();
    starts.sort_unstable();
    parent.children_mut().retain_mut(|atom| {
        if atom.id != ids::CHAPTER_ATOM {
            return true;
        }
        let start = time_start(atom).unwrap_or(0);
        let explicit_end = time_end(atom);
        let end = explicit_end.unwrap_or_else(|| {
            let next = starts.partition_point(|&other| other <= start);
            starts.get(next).copied().unwrap_or(parent_end)
        });
        // A chapter may also be a single point in time.
        let is_inside = start < range.end && (end > range.start || start >= range.start);
        if !is_inside {
            return false;
        }
        let place = |time: u64| time.clamp(range.start, range.end) - range.base;
        atom.set(Element::uint(ids::CHAPTER_TIME_START, place(start)));
        if explicit_end.is_some() {
            atom.set(Element::uint(ids::CHAPTER_TIME_END, place(end)));
        }
        clip_atoms(atom, end, range);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::chapters::{atoms, display_name, displays, editions};

    /// An atom with times in seconds.
    fn atom(name: &str, start: u64, end: Option<u64>, nested: Vec<Element>) -> Element {
        let mut children = vec![Element::uint(ids::CHAPTER_TIME_START, start)];
        children.extend(end.map(|end| Element::uint(ids::CHAPTER_TIME_END, end)));
        children.push(super::super::display(name));
        children.extend(nested);
        Element::master(ids::CHAPTER_ATOM, children)
    }

    fn chapters(editions: Vec<Vec<Element>>) -> Element {
        let editions = editions
            .into_iter()
            .map(|atoms| Element::master(ids::EDITION_ENTRY, atoms))
            .collect();
        Element::master(ids::CHAPTERS, editions)
    }

    /// Every atom as `name start-end`, nested ones after their parent.
    fn list(chapters: &Element) -> Vec<String> {
        fn add(parent: &Element, out: &mut Vec<String>) {
            for atom in atoms(parent) {
                let name = displays(atom).find_map(display_name).unwrap();
                let start = time_start(atom).unwrap();
                let end = time_end(atom).map_or_else(String::new, |end| end.to_string());
                out.push(format!("{name} {start}-{end}"));
                add(atom, out);
            }
        }
        let mut out = Vec::new();
        for edition in editions(chapters) {
            add(edition, &mut out);
        }
        out
    }

    fn sample() -> Element {
        chapters(vec![
            vec![
                atom(
                    "A",
                    5,
                    None,
                    vec![atom("A1", 6, None, vec![]), atom("A2", 35, None, vec![])],
                ),
                atom("B", 50, Some(70), vec![]),
                atom("C", 70, None, vec![]),
            ],
            vec![atom("D", 20, Some(20), vec![])],
        ])
    }

    #[test]
    fn times_are_scaled_then_shifted() {
        let moved = shift_scale(sample(), -10, 1001, 1000);
        assert_eq!(
            list(&moved),
            ["A 0-", "A1 0-", "A2 25-", "B 40-60", "C 60-", "D 10-10"]
        );
        let moved = shift_scale(sample(), 1, 3, 2);
        assert_eq!(list(&moved)[..2], ["A 9-", "A1 10-"]);
    }

    #[test]
    fn chapters_are_cut_to_the_range() {
        let cases: [(u64, Option<u64>, &[&str]); 5] = [
            (0, Some(30), &["A 5-", "A1 6-", "D 20-20"]),
            (30, Some(60), &["A 0-", "A1 0-", "A2 5-", "B 20-30"]),
            (40, Some(50), &["A 0-", "A2 0-"]),
            (60, Some(90), &["B 0-10", "C 10-"]),
            (90, None, &["C 0-"]),
        ];
        for (start, end, expected) in cases {
            let clipped = clip(sample(), start, end, true);
            assert_eq!(list(&clipped), expected, "{start}-{end:?}");
            assert!(editions(&clipped).all(|edition| atoms(edition).next().is_some()));
        }
        assert_eq!(list(&clip(sample(), 60, None, false)), ["B 60-70", "C 70-"]);
    }
}
