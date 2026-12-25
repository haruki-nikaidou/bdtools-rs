//! Replaces the chapters.

use std::path::Path;

use super::Job;
use crate::chapters::{self, ChapterLoad};
use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;

/// Reads a chapter file into a Chapters element and the Tag elements that describe the chapters
/// (from a cue sheet). Without a file there are none.
pub(super) fn load(
    file: Option<&Path>,
    job: &Job,
    ctx: &mut Context,
) -> Result<(Element, Vec<Element>), Error> {
    let Some(file) = file else {
        return Ok((Element::master(ids::CHAPTERS, Vec::new()), Vec::new()));
    };
    let options = ChapterLoad {
        charset: job.chapter_charset.clone(),
        languages: job.languages,
        ..ChapterLoad::default()
    };
    let loaded = chapters::load(file, &options, ctx)?;
    Ok((loaded.chapters, loaded.tags))
}
