//! Chapters from files and generated ones. The model is the tree of the Chapters element.

pub mod cue;
pub mod ffmetadata;
pub mod generate;
pub mod ops;
pub mod potplayer;
pub mod simple;
pub mod xml;

use std::path::Path;

use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::{Language, LanguageRules, Tables, complete_languages};
use crate::matroska::schema::ids;
use crate::rng::UidSource;
use crate::{tags, text};

/// How a chapter file is read.
#[derive(Debug, Clone, Default)]
pub struct ChapterLoad {
    /// The character set of text files that do not tell it themselves; UTF-8 when missing.
    pub charset: Option<String>,
    /// The language of names without one; English when missing.
    pub language: Option<Language>,
    pub languages: LanguageRules,
    /// The names of chapters from a cue sheet, [`cue::DEFAULT_NAME_FORMAT`] when missing.
    pub cue_name_format: Option<String>,
}

/// The content of a chapter file.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    /// A Chapters element.
    pub chapters: Element,
    /// Tag elements that describe the chapters.
    pub tags: Vec<Element>,
}

/// One entry of the formats that know only flat lists of chapters. Times are in nanoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatChapter {
    pub start: u64,
    pub end: Option<u64>,
    pub name: String,
}

/// The text formats, in the order they are tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Simple,
    Cue,
    Ffmetadata,
    PotPlayer,
    Xml,
}

impl Format {
    /// Recognizes a format by the first line that is not empty.
    fn detect(text: &str) -> Option<Self> {
        let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
        if simple::is_first_line(line) {
            Some(Self::Simple)
        } else if cue::is_first_line(line) {
            Some(Self::Cue)
        } else if ffmetadata::is_first_line(line) {
            Some(Self::Ffmetadata)
        } else if potplayer::is_first_line(line) {
            Some(Self::PotPlayer)
        } else if xml::is_first_line(line) {
            Some(Self::Xml)
        } else {
            None
        }
    }
}

/// Reads a chapter file of any supported format.
pub fn load(path: &Path, opts: &ChapterLoad, ctx: &mut Context) -> Result<Loaded, Error> {
    let bytes = text::read_file(path)?;
    let text = text::decode(&bytes, opts.charset.as_deref())?;
    let Some(format) = Format::detect(&text) else {
        return Err(Error::Invalid("unknown chapter file format".to_owned()));
    };
    let mut loaded = match format {
        Format::Simple => without_tags(from_flat(simple::read(&text)?)),
        Format::Cue => {
            let name_format = opts.cue_name_format.as_deref();
            let name_format = name_format.unwrap_or(cue::DEFAULT_NAME_FORMAT);
            cue::read(&text, name_format, &mut ctx.uids)?
        }
        Format::Ffmetadata => without_tags(from_flat(ffmetadata::read(&text)?)),
        Format::PotPlayer => without_tags(from_flat(potplayer::read(&text)?)),
        Format::Xml => without_tags(xml::read(&text, path)?),
    };
    let english = default_language();
    let language = opts.language.as_ref().unwrap_or(&english);
    complete(
        &mut loaded.chapters,
        language,
        opts.languages,
        &mut ctx.uids,
        ctx.langs,
    )?;
    for tag in &mut loaded.tags {
        tags::complete_tag(tag, opts.languages, ctx.langs)?;
    }
    Ok(loaded)
}

fn without_tags(chapters: Element) -> Loaded {
    Loaded {
        chapters,
        tags: Vec::new(),
    }
}

/// The language of chapter names when nothing else is known.
pub fn default_language() -> Language {
    Language {
        ietf: "en".to_owned(),
        iso639_2: "eng".to_owned(),
    }
}

/// Builds a Chapters element with one edition. UIDs and languages are left to [`complete`].
pub fn from_flat(list: Vec<FlatChapter>) -> Element {
    let mut atoms = Vec::with_capacity(list.len());
    for chapter in list {
        let mut children = vec![Element::uint(ids::CHAPTER_TIME_START, chapter.start)];
        if let Some(end) = chapter.end {
            children.push(Element::uint(ids::CHAPTER_TIME_END, end));
        }
        children.push(display(&chapter.name));
        atoms.push(Element::master(ids::CHAPTER_ATOM, children));
    }
    let edition = Element::master(ids::EDITION_ENTRY, atoms);
    Element::master(ids::CHAPTERS, vec![edition])
}

/// A ChapterDisplay without a language.
fn display(name: &str) -> Element {
    let name = Element::text(ids::CHAP_STRING, name);
    Element::master(ids::CHAPTER_DISPLAY, vec![name])
}

/// Checks a Chapters element and adds what a user may leave out: UIDs and languages. Names
/// without a language get `default`.
pub fn complete(
    chapters: &mut Element,
    default: &Language,
    rules: LanguageRules,
    uids: &mut UidSource,
    langs: &Tables,
) -> Result<(), Error> {
    for edition in chapters.children_mut() {
        if edition.id != ids::EDITION_ENTRY {
            continue;
        }
        if edition.uint_of(ids::EDITION_UID).unwrap_or(0) == 0 {
            edition.remove_all(ids::EDITION_UID);
            let uid = Element::uint(ids::EDITION_UID, uids.next_u64());
            edition.children_mut().insert(0, uid);
        }
        complete_atoms(edition, default, rules, uids, langs)?;
    }
    Ok(())
}

fn complete_atoms(
    parent: &mut Element,
    default: &Language,
    rules: LanguageRules,
    uids: &mut UidSource,
    langs: &Tables,
) -> Result<(), Error> {
    for atom in parent.children_mut() {
        if atom.id != ids::CHAPTER_ATOM {
            continue;
        }
        if atom.uint_of(ids::CHAPTER_TIME_START).is_none() {
            return Err(Error::Invalid("a chapter has no start time".to_owned()));
        }
        if atom.uint_of(ids::CHAPTER_UID).unwrap_or(0) == 0 {
            atom.remove_all(ids::CHAPTER_UID);
            let uid = Element::uint(ids::CHAPTER_UID, uids.next_u64());
            atom.children_mut().insert(0, uid);
        }
        for display in atom.children_mut() {
            if display.id != ids::CHAPTER_DISPLAY {
                continue;
            }
            if display.find(ids::CHAP_STRING).is_none() {
                return Err(Error::Invalid(
                    "a chapter display has no chapter string".to_owned(),
                ));
            }
            complete_languages(
                display,
                ids::CHAP_LANGUAGE,
                ids::CHAP_LANGUAGE_BCP47,
                default,
                rules,
                langs,
            )?;
        }
        complete_atoms(atom, default, rules, uids, langs)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
