//! Everything in the output that is not a track: segment info, chapters, tags and attachments.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::options::{
    AttachmentScope, GlobalOptions, InputSpec, LinkOptions, MergeJob, TimestampScale,
};
use super::tracks::UsedUids;
use crate::attachment::legacy_font_mime;
use crate::chapters::generate::{ChapterPoint, DEFAULT_NAME_TEMPLATE, generate, interval_starts};
use crate::chapters::{self, generate::GenerateMode, ops::shift_scale};
use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::Language;
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::{self, TrackKind};
use crate::matroska::writer::OutTrack;
use crate::matroska::{attachments, info};
use crate::report::Reporter;
use crate::segmentinfo;
use crate::source::{Attachment, ContainerInfo};
use crate::tags;
use crate::tags::statistics::remove_statistics;

const DEFAULT_TIMESTAMP_SCALE: u64 = 1_000_000;

/// An input whose metadata is copied.
pub(super) struct MetadataSource<'a> {
    pub name: &'a str,
    pub spec: &'a InputSpec,
    pub container: &'a ContainerInfo,
    /// The tracks that are copied.
    pub tracks: Vec<CopiedTrack>,
}

/// A track of an input that is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CopiedTrack {
    pub tid: u64,
    pub source_uid: Option<u64>,
    /// The TrackUID in the output.
    pub uid: u64,
    /// Its tags are copied, too.
    pub with_tags: bool,
}

impl CopiedTrack {
    /// The TrackUIDs in the output by those in the source.
    pub fn changes(tracks: &[Self]) -> HashMap<u64, u64> {
        let uids = tracks
            .iter()
            .filter_map(|track| Some((track.source_uid?, track.uid)));
        uids.collect()
    }
}

/// The metadata of the output.
#[derive(Debug)]
pub(super) struct Metadata {
    /// A Chapters element, maybe without children.
    pub chapters: Element,
    /// The chapters of appended inputs by the index of the input. Their times are those of the
    /// input, because nobody knows yet where it begins.
    pub appended_chapters: BTreeMap<usize, Element>,
    /// Tag elements, without the statistics that are made at the end.
    pub tags: Vec<Element>,
    /// AttachedFile elements.
    pub attachments: Vec<(Element, AttachmentScope)>,
}

/// Collects the metadata from the options and the inputs. UIDs that are used twice are replaced,
/// with the references to them in the same input.
pub(super) fn collect(
    job: &MergeJob,
    inputs: &[MetadataSource<'_>],
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Result<Metadata, Error> {
    let global = &job.global;
    let rules = global.language_rules();
    let mut out = Metadata {
        chapters: Element::master(ids::CHAPTERS, vec![]),
        appended_chapters: BTreeMap::new(),
        tags: Vec::new(),
        attachments: Vec::new(),
    };
    let mut used_files = UsedUids::default();
    for spec in &job.attachments {
        let mut file = spec.load(global.enable_legacy_font_mime_types, &mut ctx.uids)?;
        let uid = used_files.take(attachments::uid(&file), &mut ctx.uids);
        file.set(Element::uint(ids::FILE_UID, uid));
        let scope = if spec.first_file_only {
            AttachmentScope::First
        } else {
            AttachmentScope::All
        };
        out.attachments.push((file, scope));
    }

    let mut used = ChapterUids::default();
    if let Some(path) = &global.chapters {
        let loaded = chapters::load(path, &global.chapter_load(), ctx)?;
        let mut chapters = out.with_unique_uids(loaded.chapters, loaded.tags, &mut used, ctx);
        out.chapters.children_mut().append(chapters.children_mut());
    }
    if let Some(path) = &global.global_tags {
        let mut loaded = tags::load(path, rules, ctx.langs)?;
        out.tags.append(loaded.children_mut());
    }

    for (index, input) in inputs.iter().enumerate() {
        let file_uids = out.add_attachments(input, global, &mut used_files, ctx);
        let mut own_tags = input_tags(input, global, ctx);
        let track_uids = CopiedTrack::changes(&input.tracks);
        for tag in &mut own_tags {
            tag.remap(&[ids::TAG_ATTACHMENT_UID], &file_uids);
        }
        let chapters = input_chapters(input, global, &track_uids, ctx, reporter);
        let empty = || Element::master(ids::CHAPTERS, vec![]);
        let chapters = chapters.unwrap_or_else(empty);
        let mut chapters = out.with_unique_uids(chapters, own_tags, &mut used, ctx);
        if !input.spec.append {
            out.chapters.children_mut().append(chapters.children_mut());
        } else if !chapters.children().is_empty() {
            out.appended_chapters.insert(index, chapters);
        }
        for &CopiedTrack { tid, uid, .. } in &input.tracks {
            let Some(path) = input.spec.track_options(tid).tags else {
                continue;
            };
            let mut loaded = tags::load(&path, rules, ctx.langs)?;
            for mut tag in loaded.children_mut().drain(..) {
                tags::assign_to_track(&mut tag, uid);
                out.tags.push(tag);
            }
        }
    }
    Ok(out)
}

/// The UIDs of editions and chapters in the output.
#[derive(Default)]
struct ChapterUids {
    editions: UsedUids,
    chapters: UsedUids,
}

impl Metadata {
    /// Replaces the UIDs in a Chapters element that are in use, and adds the tags that come with
    /// it.
    fn with_unique_uids(
        &mut self,
        mut chapters: Element,
        mut tags: Vec<Element>,
        used: &mut ChapterUids,
        ctx: &mut Context,
    ) -> Element {
        let mut editions = HashMap::new();
        let mut atoms = HashMap::new();
        for edition in chapters.children_mut() {
            if edition.id == ids::EDITION_ENTRY {
                let uid = edition.uint_of(ids::EDITION_UID);
                let new = used.editions.take(uid, &mut ctx.uids);
                edition.set(Element::uint(ids::EDITION_UID, new));
                editions.extend(uid.filter(|&uid| uid != new).map(|uid| (uid, new)));
                replace_chapter_uids(edition, &mut used.chapters, &mut atoms, ctx);
            }
        }
        for tag in &mut tags {
            tag.remap(&[ids::TAG_EDITION_UID], &editions);
            tag.remap(&[ids::TAG_CHAPTER_UID], &atoms);
        }
        self.tags.append(&mut tags);
        chapters
    }

    /// Adds the attachments of an input and returns the UIDs that changed.
    fn add_attachments(
        &mut self,
        input: &MetadataSource<'_>,
        global: &GlobalOptions,
        used: &mut UsedUids,
        ctx: &mut Context,
    ) -> HashMap<u64, u64> {
        let mut changed = HashMap::new();
        for (id, attachment) in (1..).zip(&input.container.attachments) {
            let Some(scope) = input.spec.file.attachment_scope(id) else {
                continue;
            };
            let uid = used.take(attachment.uid, &mut ctx.uids);
            changed.extend(attachment.uid.map(|old| (old, uid)));
            let file = attached_file(attachment, uid, global.enable_legacy_font_mime_types);
            self.attachments.push((file, scope));
        }
        changed
    }
}

fn replace_chapter_uids(
    parent: &mut Element,
    used: &mut UsedUids,
    changed: &mut HashMap<u64, u64>,
    ctx: &mut Context,
) {
    for atom in parent.children_mut() {
        if atom.id == ids::CHAPTER_ATOM {
            let uid = atom.uint_of(ids::CHAPTER_UID);
            let new = used.take(uid, &mut ctx.uids);
            atom.set(Element::uint(ids::CHAPTER_UID, new));
            changed.extend(uid.filter(|&uid| uid != new).map(|uid| (uid, new)));
            replace_chapter_uids(atom, used, changed, ctx);
        }
    }
}

fn attached_file(attachment: &Attachment, uid: u64, legacy_fonts: bool) -> Element {
    let mime = if legacy_fonts {
        legacy_font_mime(&attachment.mime)
    } else {
        &attachment.mime
    };
    let mut children = Vec::new();
    if let Some(description) = &attachment.description {
        children.push(Element::text(ids::FILE_DESCRIPTION, description));
    }
    children.push(Element::text(ids::FILE_NAME, &attachment.name));
    children.push(Element::text(ids::FILE_MEDIA_TYPE, mime));
    let data = attachment.data.as_slice();
    children.push(Element::binary(ids::FILE_DATA, data));
    children.push(Element::uint(ids::FILE_UID, uid));
    Element::master(ids::ATTACHED_FILE, children)
}

/// The tags to copy from an input. Tags of tracks belong to the output track. Statistics are left
/// out when new ones are made.
fn input_tags(input: &MetadataSource<'_>, global: &GlobalOptions, ctx: &Context) -> Vec<Element> {
    let file = &input.spec.file;
    let mut tags = Vec::new();
    if !file.no_global_tags {
        tags.extend(input.container.global_tags.iter().cloned());
    }
    for (tid, tag) in &input.container.track_tags {
        let mut tracks = input.tracks.iter();
        if let Some(CopiedTrack { uid, .. }) =
            tracks.find(|track| track.tid == *tid && track.with_tags)
        {
            let mut tag = tag.clone();
            tags::assign_to_track(&mut tag, *uid);
            tags.push(tag);
        }
    }
    if !global.disable_track_statistics_tags {
        tags.retain_mut(remove_statistics);
    }
    for tag in &mut tags {
        // A tag that is not quite valid is copied as it is.
        let mut complete = tag.clone();
        if tags::complete_tag(&mut complete, global.language_rules(), ctx.langs).is_ok() {
            *tag = complete;
        }
    }
    tags
}

/// The chapters of an input, moved in time. Unusable ones are left out with a warning.
fn input_chapters(
    input: &MetadataSource<'_>,
    global: &GlobalOptions,
    track_uids: &HashMap<u64, u64>,
    ctx: &mut Context,
    reporter: &mut dyn Reporter,
) -> Option<Element> {
    if input.spec.file.no_chapters {
        return None;
    }
    let mut chapters = input.container.chapters.clone()?;
    chapters.remap(&[ids::CHAPTER_TRACK_UID], track_uids);
    if let Err(err) = complete_chapters(&mut chapters, global, ctx) {
        reporter.warn(&format!("{}: the chapters are left out: {err}", input.name));
        return None;
    }
    Some(match input.spec.file.chapter_sync {
        Some(sync) => shift_scale(chapters, sync.offset, sync.ratio.num(), sync.ratio.den()),
        None => chapters,
    })
}

fn complete_chapters(
    chapters: &mut Element,
    global: &GlobalOptions,
    ctx: &mut Context,
) -> Result<(), Error> {
    let language = chapter_language(global);
    let rules = global.language_rules();
    chapters::complete(chapters, &language, rules, &mut ctx.uids, ctx.langs)
}

fn chapter_language(global: &GlobalOptions) -> Language {
    let language = global.chapter_language.clone();
    language.unwrap_or_else(chapters::default_language)
}

/// Where an input begins in the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InputStart {
    /// Nanoseconds.
    pub start: u64,
    pub file: PathBuf,
    pub title: Option<String>,
}

/// The chapters that `--generate-chapters` asks for, as a Chapters element. `duration` is that of
/// the output, and `inputs` are the first input and those appended to it.
pub(super) fn generated_chapters(
    mode: GenerateMode,
    duration: u64,
    inputs: &[InputStart],
    global: &GlobalOptions,
    ctx: &mut Context,
) -> Result<Element, Error> {
    let points: Vec<ChapterPoint> = match mode {
        GenerateMode::WhenAppending => inputs
            .iter()
            .map(|input| ChapterPoint {
                start: input.start,
                file: Some(&input.file),
                title: input.title.as_deref(),
            })
            .collect(),
        GenerateMode::Interval(interval) => interval_starts(interval, duration)
            .into_iter()
            .map(|start| ChapterPoint {
                start,
                ..ChapterPoint::default()
            })
            .collect(),
    };
    let template = global.generate_chapters_name_template.as_deref();
    let template = template.unwrap_or(DEFAULT_NAME_TEMPLATE);
    let mut chapters = chapters::from_flat(generate(&points, template, 1));
    complete_chapters(&mut chapters, global, ctx)?;
    Ok(chapters)
}

/// The TimestampScale of the output.
pub(super) fn timestamp_scale(global: &GlobalOptions, tracks: &[OutTrack]) -> u64 {
    match global.timestamp_scale {
        None => DEFAULT_TIMESTAMP_SCALE,
        Some(TimestampScale::Nanoseconds(scale)) => scale,
        Some(TimestampScale::AudioSample) => {
            let audio = tracks.iter().find(|track| track.kind == TrackKind::Audio);
            audio
                .and_then(|audio| track::sampling_frequency(&audio.entry))
                .filter(|&frequency| frequency > 0.0)
                .map_or(DEFAULT_TIMESTAMP_SCALE, |frequency| {
                    ((1e9 / frequency).round() as u64).max(1)
                })
        }
    }
}

/// What all output files have in their Info, and where their SegmentUUIDs come from.
#[derive(Debug)]
pub(super) struct InfoTemplate {
    info: Element,
    /// From `--segment-uid`, or from the segment info file for the first output file. The rest are
    /// drawn when they are needed.
    segment_uids: Vec<[u8; 16]>,
    link: LinkOptions,
}

impl InfoTemplate {
    /// `title` is the one of the first input.
    pub fn new(
        job: &MergeJob,
        title: Option<&str>,
        timestamp_scale: u64,
        ctx: &Context,
    ) -> Result<Self, Error> {
        let global = &job.global;
        let mut link = job.link;
        let mut children = vec![
            Element::uint(ids::TIMESTAMP_SCALE, timestamp_scale),
            Element::text(ids::MUXING_APP, &ctx.app.muxing_app),
            Element::text(ids::WRITING_APP, &ctx.app.writing_app),
        ];
        if !global.no_date && global.deterministic.is_none() {
            let date = global.date.or(ctx.now);
            let date = date.and_then(info::date_from_timestamp);
            children.extend(date.map(|date| Element::date(ids::DATE_UTC, date)));
        }
        let title = global.title.as_deref().or(title);
        if let Some(title) = title.filter(|title| !title.is_empty()) {
            children.push(Element::text(ids::TITLE, title));
        }
        let mut segment_uids = global.segment_uid.clone();
        if let Some(path) = &global.segmentinfo {
            let mut loaded = segmentinfo::load(path)?;
            if segment_uids.is_empty() {
                segment_uids.extend(info::segment_uuid(&loaded));
            }
            loaded.remove_all(ids::SEGMENT_UUID);
            // These belong to the first and the last output file.
            link.previous = link.previous.or(uuid_of(&loaded, ids::PREV_UUID));
            link.next = link.next.or(uuid_of(&loaded, ids::NEXT_UUID));
            loaded.remove_all(ids::PREV_UUID);
            loaded.remove_all(ids::NEXT_UUID);
            children.append(loaded.children_mut());
        }
        Ok(Self {
            info: Element::master(ids::INFO, children),
            segment_uids,
            link,
        })
    }

    /// Whether the output files are linked, which makes them one timeline.
    pub fn links_files(&self) -> bool {
        self.link.link
    }

    fn segment_uid(&mut self, file: usize, ctx: &mut Context) -> [u8; 16] {
        while self.segment_uids.len() <= file {
            self.segment_uids.push(ctx.uids.next_uid128());
        }
        self.segment_uids[file]
    }

    /// The Info of the output file with an index, with a Duration of 0. It has the NextUUID of a
    /// file that is not the last one, or else room for the one of the last file.
    pub fn info(&mut self, file: usize, ctx: &mut Context) -> Element {
        let uid = self.segment_uid(file, ctx);
        let previous = match file.checked_sub(1) {
            None => self.link.previous,
            Some(previous) if self.link.link => Some(self.segment_uid(previous, ctx)),
            Some(_) => None,
        };
        let next = if self.link.link {
            Some(self.segment_uid(file + 1, ctx))
        } else {
            self.link.next
        };
        let mut info = self.info.clone();
        info.set(Element::binary(ids::SEGMENT_UUID, uid));
        info.set(Element::float(ids::DURATION, 0.0));
        if let Some(previous) = previous {
            info.set(Element::binary(ids::PREV_UUID, previous));
        }
        if let Some(next) = next {
            info.set(Element::binary(ids::NEXT_UUID, next));
        }
        info
    }

    /// Corrects the NextUUID when it is known whether a file is the last one.
    pub fn complete(&self, info: &mut Element, is_last: bool) {
        if is_last && let Some(next) = self.link.next {
            info.set(Element::binary(ids::NEXT_UUID, next));
        } else if is_last || !self.link.link {
            info.remove_all(ids::NEXT_UUID);
        }
    }
}

/// A SegmentUUID in an Info element. The segment info file has only ones of the right length.
fn uuid_of(info: &Element, id: ElementId) -> Option<[u8; 16]> {
    info.binary_of(id)?.try_into().ok()
}
