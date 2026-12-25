//! Edits the headers of a Matroska file in place.
//!
//! All edits are made in memory first, and every write is planned before the first one happens, so
//! an error in the request leaves the file untouched.

mod attachments;
mod change;
mod chapters;
pub mod properties;
pub mod selector;
mod stats;
mod tags;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use crate::attachment::AttachmentSpec;
use crate::context::Context;
use crate::ebml::{Element, Value};
use crate::error::Error;
use crate::lang::LanguageRules;
use crate::matroska::index::{ParseMode, SegmentIndex, index_segment};
use crate::matroska::load::load_merged;
use crate::matroska::rewrite::{RewritePlan, apply, plan_replace};
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track;
use crate::report::Reporter;
use attachments::AttachmentList;
use properties::{find_info, find_track};
use selector::{AttachmentSelector, EditSelector, TagSelector, TrackSelector};

/// What to do with a file.
#[derive(Debug, Clone)]
pub struct Job {
    pub parse_mode: ParseMode,
    /// Applied in this order. Selectors refer to the file as it was before the first one.
    pub actions: Vec<Action>,
    pub languages: LanguageRules,
    /// The character set of a chapter file that does not tell it itself.
    pub chapter_charset: Option<String>,
    /// Guess the MIME types of fonts that were used before RFC 8081.
    pub legacy_font_mime_types: bool,
}

/// One edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Edit {
        selector: EditSelector,
        changes: Vec<Change>,
    },
    /// Replaces the selected tags by those in the file, or removes them.
    Tags {
        selector: TagSelector,
        file: Option<PathBuf>,
    },
    /// Replaces the chapters by those in the file, or removes them.
    Chapters(Option<PathBuf>),
    AddTrackStatistics,
    DeleteTrackStatistics,
    AddAttachment(AttachmentSpec),
    ReplaceAttachment {
        selector: AttachmentSelector,
        file: PathBuf,
        options: AttachmentOptions,
    },
    UpdateAttachment {
        selector: AttachmentSelector,
        options: AttachmentOptions,
    },
    DeleteAttachment(AttachmentSelector),
}

/// A change of one property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Replaces every occurrence, or adds one.
    Set { name: String, value: String },
    /// Adds an occurrence; an error when there may be no more.
    Add { name: String, value: String },
    /// Removes every occurrence; an error when the property is required.
    Delete { name: String },
}

impl Change {
    fn name(&self) -> &str {
        match self {
            Self::Set { name, .. } | Self::Add { name, .. } | Self::Delete { name } => name,
        }
    }
}

/// New values for an attachment; those that are missing stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachmentOptions {
    pub name: Option<String>,
    pub description: Option<String>,
    pub mime: Option<String>,
    pub uid: Option<u64>,
}

/// Whether [`propedit`] wrote to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Unchanged,
    Changed,
}

/// Edits the file at `path`. Unless the result is `Ok(Outcome::Changed)`, or a write failed, the
/// file is untouched.
pub fn propedit(
    path: &Path,
    job: &Job,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Outcome, Error> {
    reporter.info("Analyzing the file.");
    let mut file = open(path, OpenOptions::new().read(true))?;
    let mut index = index_segment(&mut file, job.parse_mode)?;
    let original = Headers::load(&mut file, &index, job)?;
    let edited = edit(&mut file, &index, &original, job, ctx, reporter)?;
    let plans = plan(&index, &original, &edited)?;
    if plans.is_empty() {
        reporter.info("Nothing to change.");
        return Ok(Outcome::Unchanged);
    }
    // Opened for writing only now, so that a file without changes does not have to be writable.
    let mut file = open(path, OpenOptions::new().read(true).write(true))?;
    reporter.info("Writing the changes.");
    for plan in plans {
        apply(&mut file, &mut index, plan)?;
    }
    reporter.info("Done.");
    Ok(Outcome::Changed)
}

fn open(path: &Path, options: &OpenOptions) -> Result<File, Error> {
    options
        .open(path)
        .map_err(|err| std::io::Error::new(err.kind(), format!("{}: {err}", path.display())).into())
}

/// The elements that can be edited. One that the file does not have is an empty master.
#[derive(Debug, Clone)]
struct Headers {
    info: Element,
    tracks: Element,
    tags: Element,
    chapters: Element,
    /// Empty as well when the job does nothing with attachments, which can be large.
    attachments: Element,
}

impl Headers {
    fn load(file: &mut File, index: &SegmentIndex, job: &Job) -> Result<Self, Error> {
        let mut load = |id| -> Result<Element, Error> {
            let mut element =
                load_merged(file, index, id)?.unwrap_or_else(|| Element::master(id, Vec::new()));
            strip_padding(&mut element);
            Ok(element)
        };
        let with_attachments = job.actions.iter().any(|action| {
            matches!(
                action,
                Action::AddAttachment(_)
                    | Action::ReplaceAttachment { .. }
                    | Action::UpdateAttachment { .. }
                    | Action::DeleteAttachment(_)
            )
        });
        Ok(Self {
            info: load(ids::INFO)?,
            tracks: load(ids::TRACKS)?,
            tags: load(ids::TAGS)?,
            chapters: load(ids::CHAPTERS)?,
            attachments: if with_attachments {
                load(ids::ATTACHMENTS)?
            } else {
                Element::master(ids::ATTACHMENTS, Vec::new())
            },
        })
    }
}

/// Removes Voids and checksums, which mean nothing in an element that is written anew.
fn strip_padding(element: &mut Element) {
    if let Value::Master(children) = &mut element.value {
        children.retain(|child| child.id != ids::VOID && child.id != ids::CRC_32);
        children.iter_mut().for_each(strip_padding);
    }
}

/// Performs the actions on a copy of the headers.
fn edit(
    source: &mut File,
    index: &SegmentIndex,
    original: &Headers,
    job: &Job,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Headers, Error> {
    let mut edited = original.clone();
    let mut attachments = AttachmentList::new(&original.attachments);
    for action in &job.actions {
        match action {
            Action::Edit { selector, changes } => {
                edit_properties(original, &mut edited, selector, changes, job, ctx)?;
            }
            Action::Tags { selector, file } => {
                let new = tags::load(file.as_deref(), *selector, job, ctx, reporter)?;
                let scope = match selector {
                    TagSelector::All => tags::Scope::All,
                    TagSelector::Global => tags::Scope::Global,
                    TagSelector::Track(track) => {
                        tags::Scope::Track(track_uid(&original.tracks, track)?)
                    }
                };
                tags::replace(&mut edited.tags, scope, new);
            }
            Action::Chapters(file) => {
                let (chapters, tags) = chapters::load(file.as_deref(), job, ctx)?;
                edited.chapters = chapters;
                edited.tags.children_mut().extend(tags);
            }
            Action::AddTrackStatistics => {
                let new = stats::collect(&mut *source, index, original, ctx, reporter)?;
                stats::remove(&mut edited.tags);
                edited.tags.children_mut().extend(new);
            }
            Action::DeleteTrackStatistics => stats::remove(&mut edited.tags),
            Action::AddAttachment(spec) => {
                attachments.add(spec.load(job.legacy_font_mime_types, &mut ctx.uids)?);
            }
            Action::ReplaceAttachment {
                selector,
                file,
                options,
            } => attachments.replace(&selector.resolve(&original.attachments)?, file, options)?,
            Action::UpdateAttachment { selector, options } => {
                attachments.update(&selector.resolve(&original.attachments)?, options)?;
            }
            Action::DeleteAttachment(selector) => {
                attachments.delete(&selector.resolve(&original.attachments)?);
            }
        }
    }
    let (list, new_file_uids) = attachments.finish()?;
    edited.attachments = list;
    remap(&mut edited.tags, &[ids::TAG_ATTACHMENT_UID], &new_file_uids);
    update_track_references(original, &mut edited, reporter)?;
    Ok(edited)
}

fn edit_properties(
    original: &Headers,
    edited: &mut Headers,
    selector: &EditSelector,
    changes: &[Change],
    job: &Job,
    ctx: &Context,
) -> Result<(), Error> {
    match selector {
        EditSelector::Info => {
            for change in changes {
                let property = find_info(change.name())?;
                let info = &mut edited.info;
                change::apply(info, &property, change, job.languages, ctx.langs)?;
            }
        }
        EditSelector::Track(track) => {
            // Editing never adds or removes a TrackEntry, so the index stays the same.
            let index = track.resolve(&original.tracks)?;
            let entry = &mut edited.tracks.children_mut()[index];
            let kind = track::kind(entry);
            for change in changes {
                let property = find_track(change.name(), kind)?;
                change::apply(entry, &property, change, job.languages, ctx.langs)?;
            }
        }
    }
    Ok(())
}

fn track_uid(tracks: &Element, selector: &TrackSelector) -> Result<u64, Error> {
    let entry = &tracks.children()[selector.resolve(tracks)?];
    track::uid(entry).ok_or_else(|| Error::Matroska(format!("the track '{selector}' has no UID")))
}

/// Checks the numbers and UIDs of the tracks when they were changed, and corrects what refers to
/// a changed UID. Doing this for all tracks at once allows two of them to swap their UIDs.
fn update_track_references(
    original: &Headers,
    edited: &mut Headers,
    reporter: &mut dyn Reporter,
) -> Result<(), Error> {
    let changed = |value: fn(&Element) -> Option<u64>, name: &str| {
        let old: Vec<_> = track::entries(&original.tracks).map(value).collect();
        let new: Vec<_> = track::entries(&edited.tracks).map(value).collect();
        if old != new {
            require_unique(&new, name)?;
        }
        let pairs = old.into_iter().zip(new);
        Ok::<HashMap<u64, u64>, Error>(
            pairs
                .filter(|(old, new)| old != new)
                .filter_map(|(old, new)| Some((old?, new?)))
                .collect(),
        )
    };
    let uids = changed(track::uid, "track UID")?;
    let numbers = changed(track::number, "track number")?;
    for number in numbers.keys() {
        reporter.warn(&format!(
            "The number of track {number} was changed, but not the number in its frames. Players \
             will not find them any more."
        ));
    }
    remap(&mut edited.tags, &[ids::TAG_TRACK_UID], &uids);
    remap(&mut edited.chapters, &[ids::CHAPTER_TRACK_UID], &uids);
    let in_tracks = [ids::TRACK_PLANE_UID, ids::TRACK_JOIN_UID];
    remap(&mut edited.tracks, &in_tracks, &uids);
    Ok(())
}

/// Numbers that identify something must be there, must not be 0 and must differ.
fn require_unique(values: &[Option<u64>], name: &str) -> Result<(), Error> {
    for (i, value) in values.iter().enumerate() {
        match value {
            None | Some(0) => return Err(Error::Invalid(format!("a {name} must not be 0"))),
            Some(value) if values[..i].contains(&Some(*value)) => {
                return Err(Error::Invalid(format!("the {name} {value} is used twice")));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Replaces the values of the elements `ids` anywhere in a tree.
fn remap(element: &mut Element, ids: &[ElementId], map: &HashMap<u64, u64>) {
    if map.is_empty() {
        return;
    }
    match &mut element.value {
        Value::Master(children) => {
            for child in children {
                remap(child, ids, map);
            }
        }
        Value::Uint(value) if ids.contains(&element.id) => {
            if let Some(new) = map.get(value) {
                *value = *new;
            }
        }
        _ => {}
    }
}

/// Plans the writes for everything that was changed, one after the other.
fn plan(
    index: &SegmentIndex,
    original: &Headers,
    edited: &Headers,
) -> Result<Vec<RewritePlan>, Error> {
    let elements = [
        (&original.info, &edited.info),
        (&original.tracks, &edited.tracks),
        (&original.tags, &edited.tags),
        (&original.chapters, &edited.chapters),
        (&original.attachments, &edited.attachments),
    ];
    let mut plans: Vec<RewritePlan> = Vec::new();
    for (old, new) in elements {
        if old == new {
            continue;
        }
        let index = plans.last().map_or(index, RewritePlan::after);
        // Tags, Chapters and Attachments must not be empty.
        let new = (!new.children().is_empty()).then_some(new);
        plans.push(plan_replace(index, old.id, new)?);
    }
    Ok(plans)
}
