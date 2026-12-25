//! Extracts the tags.

use std::path::Path;

use super::{Destination, ParseMode, Source};
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::tags::track_uids;
use crate::tags::xml;

/// Writes the tags of the file as XML with a byte order mark; nothing when it has none. Without
/// `track_tags`, the tags that belong to tracks are left out.
pub fn tags(
    src: &Path,
    track_tags: bool,
    destination: Destination<'_>,
    mode: ParseMode,
) -> Result<(), Error> {
    let mut source = Source::open(src, mode)?;
    destination.check(&source)?;
    let Some(mut tags) = source.load(ids::TAGS)? else {
        return Ok(());
    };
    if !track_tags {
        tags.children_mut()
            .retain(|tag| track_uids(tag).next().is_none());
    }
    if tags.find(ids::TAG).is_none() {
        return Ok(());
    }
    destination.write(&xml::write(&tags, true))
}
