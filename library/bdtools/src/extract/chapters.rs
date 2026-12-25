//! Extracts the chapters.

use std::path::Path;

use super::{Destination, ParseMode, Source};
use crate::chapters::{simple, xml};
use crate::error::Error;
use crate::lang::Language;
use crate::matroska::schema::ids;

/// How chapters are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChapterFormat {
    /// The XML format, with a byte order mark.
    Xml,
    /// The format of the OGM tools. With a language, only names in that language are used.
    Simple { language: Option<Language> },
}

/// Writes the chapters of the file; nothing when it has none.
pub fn chapters(
    src: &Path,
    format: &ChapterFormat,
    destination: Destination<'_>,
    mode: ParseMode,
) -> Result<(), Error> {
    let mut source = Source::open(src, mode)?;
    destination.check(&source)?;
    let chapters = source.load(ids::CHAPTERS)?;
    let Some(chapters) = chapters.filter(|chapters| chapters.find(ids::EDITION_ENTRY).is_some())
    else {
        return Ok(());
    };
    let text = match format {
        ChapterFormat::Xml => xml::write(&chapters, true),
        ChapterFormat::Simple { language } => simple::write(&chapters, language.as_ref()),
    };
    destination.write(&text)
}
