//! Values of the Chapters element. Where the schema has a default, a missing element reads as
//! that.

use crate::ebml::Element;
use crate::matroska::schema::ids;

/// The EditionEntry elements.
pub fn editions(chapters: &Element) -> impl Iterator<Item = &Element> {
    chapters.find_all(ids::EDITION_ENTRY)
}

/// The ChapterAtom elements directly below an edition or another atom.
pub fn atoms(parent: &Element) -> impl Iterator<Item = &Element> {
    parent.find_all(ids::CHAPTER_ATOM)
}

/// The number of atoms in all editions, nested ones included.
pub fn atom_count(chapters: &Element) -> usize {
    fn count(parent: &Element) -> usize {
        atoms(parent).map(|atom| 1 + count(atom)).sum()
    }
    editions(chapters).map(count).sum()
}

pub fn edition_uid(edition: &Element) -> Option<u64> {
    edition.uint_of(ids::EDITION_UID)
}

/// The ChapterUID, which tags refer to.
pub fn uid(atom: &Element) -> Option<u64> {
    atom.uint_of(ids::CHAPTER_UID)
}

/// The ChapterTimeStart in nanoseconds.
pub fn time_start(atom: &Element) -> Option<u64> {
    atom.uint_of(ids::CHAPTER_TIME_START)
}

/// The ChapterTimeEnd in nanoseconds.
pub fn time_end(atom: &Element) -> Option<u64> {
    atom.uint_of(ids::CHAPTER_TIME_END)
}

pub fn is_hidden(atom: &Element) -> bool {
    atom.uint_of(ids::CHAPTER_FLAG_HIDDEN)
        .is_some_and(|flag| flag != 0)
}

pub fn is_enabled(atom: &Element) -> bool {
    atom.uint_of(ids::CHAPTER_FLAG_ENABLED)
        .is_none_or(|flag| flag != 0)
}

/// The ChapterDisplay elements: one name in one or more languages each.
pub fn displays(atom: &Element) -> impl Iterator<Item = &Element> {
    atom.find_all(ids::CHAPTER_DISPLAY)
}

/// The ChapString of a ChapterDisplay.
pub fn display_name(display: &Element) -> Option<&str> {
    display.text_of(ids::CHAP_STRING)
}

/// The first ChapLanguage (ISO 639-2) of a ChapterDisplay.
pub fn display_language(display: &Element) -> &str {
    display.text_of(ids::CHAP_LANGUAGE).unwrap_or("eng")
}

/// The first ChapLanguageBCP47 of a ChapterDisplay, which takes precedence over ChapLanguage.
pub fn display_language_ietf(display: &Element) -> Option<&str> {
    display.text_of(ids::CHAP_LANGUAGE_BCP47)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_atoms_of_all_editions_are_counted() {
        let atom = |children| Element::master(ids::CHAPTER_ATOM, children);
        let edition = |children| Element::master(ids::EDITION_ENTRY, children);
        let chapters = Element::master(
            ids::CHAPTERS,
            vec![
                edition(vec![atom(vec![atom(vec![atom(vec![])])]), atom(vec![])]),
                edition(vec![atom(vec![])]),
            ],
        );
        assert_eq!(atom_count(&chapters), 5);
    }
}
