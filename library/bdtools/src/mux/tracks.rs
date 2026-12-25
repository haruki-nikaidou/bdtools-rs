//! Which tracks go into the output, in which order, and with which TrackEntry.

use std::collections::HashSet;

use super::options::{GlobalOptions, InputSpec, TrackItem, TrackList, TrackOptions, TrackSel};
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::{self, Language, Tables};
use crate::matroska::schema::{ElementId, ids};
use crate::matroska::track::{self, TrackKind};
use crate::matroska::writer::{Compression, CueMode, LacingMode, OutTrack};
use crate::report::Reporter;
use crate::rng::UidSource;
use crate::source::SourceTrack;
use crate::time::Ratio;

/// A track of an input that is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Selected {
    pub input: usize,
    pub tid: u64,
    pub kind: TrackKind,
}

/// The IDs of the tracks that an input contributes, in the order of the source. `name` is the
/// input in messages.
pub(super) fn select(
    name: &str,
    spec: &InputSpec,
    tracks: &[SourceTrack],
    reporter: &mut dyn Reporter,
) -> Result<Vec<u64>, Error> {
    let mut selected = Vec::new();
    for track in tracks {
        let (kind, tid) = (track.kind, track.tid);
        if track.supported {
            if spec.file.selects_track(kind, tid, track.language.as_ref()) {
                selected.push(tid);
            }
        } else if spec.file.names_track(kind, tid) {
            return Err(Error::Unsupported(format!(
                "track {tid} of {name} ({}) cannot be copied",
                track.codec_label
            )));
        } else if spec.file.selects_track(kind, tid, track.language.as_ref()) {
            reporter.warn(&format!(
                "{name}: track {tid} ({}) is not supported and left out",
                track.codec_label
            ));
        }
    }
    for tid in unknown_ids(spec, tracks) {
        reporter.warn(&format!(
            "{name}: there is no track {tid}, its options are ignored"
        ));
    }
    Ok(selected)
}

/// The track IDs that options name but the source does not have, ascending.
fn unknown_ids(spec: &InputSpec, tracks: &[SourceTrack]) -> Vec<u64> {
    let file = &spec.file;
    let lists: [&Option<TrackList>; 5] = [
        &file.video_tracks,
        &file.audio_tracks,
        &file.subtitle_tracks,
        &file.button_tracks,
        &file.track_tags,
    ];
    let mut ids = Vec::new();
    for item in lists.into_iter().flatten().flat_map(|list| &list.items) {
        if let TrackItem::Id(tid) = item {
            ids.push(*tid);
        }
    }
    for (selection, _) in &spec.tracks {
        if let TrackSel::Id(tid) = selection {
            ids.push(*tid);
        }
    }
    ids.retain(|tid| !tracks.iter().any(|track| track.tid == *tid));
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Sorts the tracks for the output: first the ones in `first` (input index and track ID), then by
/// kind, input and track ID.
pub(super) fn sort(tracks: &mut [Selected], first: &[(usize, u64)]) {
    let place = |track: &Selected| {
        let wanted = (track.input, track.tid);
        let place = first.iter().position(|&id| id == wanted);
        place.unwrap_or(first.len())
    };
    tracks.sort_by_key(|track| (place(track), track.kind, track.input, track.tid));
}

/// UIDs of one type that are in use.
#[derive(Debug, Default)]
pub(super) struct UsedUids(HashSet<u64>);

impl UsedUids {
    /// Returns `wanted`, or a new UID when there is none or when it is used already.
    pub fn take(&mut self, wanted: Option<u64>, uids: &mut UidSource) -> u64 {
        if let Some(uid) = wanted.filter(|&uid| uid != 0)
            && self.0.insert(uid)
        {
            return uid;
        }
        loop {
            let uid = uids.next_u64();
            if self.0.insert(uid) {
                return uid;
            }
        }
    }
}

/// What the whole output decides about a track.
#[derive(Debug, Clone, Copy)]
pub(super) struct TrackRole {
    /// Counted from 1.
    pub number: u64,
    pub uid: u64,
    /// Its keyframes begin new Clusters.
    pub primary_video: bool,
    /// It stands in for the video in the Cues.
    pub leads_cues: bool,
}

/// Builds the output track. An option wins over the source.
pub(super) fn out_track(
    source: &SourceTrack,
    options: &TrackOptions,
    global: &GlobalOptions,
    role: TrackRole,
    langs: &Tables,
) -> OutTrack {
    let cue_mode = match source.kind {
        TrackKind::Video => CueMode::Keyframes,
        TrackKind::Subtitle => CueMode::All,
        TrackKind::Audio if role.leads_cues => CueMode::FirstPerCluster,
        TrackKind::Audio | TrackKind::Button => CueMode::None,
    };
    OutTrack {
        entry: entry(source, options, global, role, langs),
        kind: source.kind,
        cue_mode: options.cues.unwrap_or(cue_mode),
        compression: options
            .compression
            .unwrap_or_else(|| default_compression(&source.codec_id)),
        lacing: options.lacing.unwrap_or(LacingMode::Off),
        primary_video: role.primary_video,
    }
}

fn default_compression(codec_id: &str) -> Compression {
    match codec_id {
        "S_HDMV/PGS" | "S_VOBSUB" | "S_DVBSUB" => Compression::Zlib,
        _ => Compression::None,
    }
}

fn entry(
    source: &SourceTrack,
    options: &TrackOptions,
    global: &GlobalOptions,
    role: TrackRole,
    langs: &Tables,
) -> Element {
    let mut children = vec![
        Element::uint(ids::TRACK_NUMBER, role.number),
        Element::uint(ids::TRACK_UID, role.uid),
        Element::uint(ids::TRACK_TYPE, source.kind.track_type()),
    ];
    for (id, option) in flags(options) {
        let of_source = || source.flags.iter().find(|&&(other, _)| other == id);
        let value = option
            .map(u64::from)
            .or_else(|| of_source().map(|&(_, value)| value));
        children.extend(value.map(|value| Element::uint(id, value)));
    }
    let name = options.track_name.as_ref().or(source.name.as_ref());
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        children.push(Element::text(ids::NAME, name));
    }
    let language = track_language(source, options, global, langs);
    children.push(Element::text(ids::LANGUAGE, language.iso639_2));
    if !global.disable_language_ietf {
        children.push(Element::text(ids::LANGUAGE_BCP47, language.ietf));
    }
    let template = source.entry.children().iter();
    children.extend(
        template
            .filter(|child| child.id != ids::TRACK_TYPE)
            .cloned(),
    );
    let mut entry = Element::master(ids::TRACK_ENTRY, children);
    if let Some(duration) = options.default_duration {
        entry.set(Element::uint(ids::DEFAULT_DURATION, duration));
    }
    match source.kind {
        TrackKind::Video => set_video_options(&mut entry, options),
        TrackKind::Audio => {
            if let Some(emphasis) = options.audio_emphasis {
                let audio = entry.master_mut(&[ids::AUDIO]);
                audio.set(Element::uint(ids::EMPHASIS, emphasis));
            }
        }
        TrackKind::Subtitle | TrackKind::Button => {}
    }
    entry
}

fn flags(options: &TrackOptions) -> [(ElementId, Option<bool>); 8] {
    [
        (ids::FLAG_ENABLED, options.track_enabled_flag),
        (ids::FLAG_DEFAULT, options.default_track_flag),
        (ids::FLAG_FORCED, options.forced_display_flag),
        (ids::FLAG_HEARING_IMPAIRED, options.hearing_impaired_flag),
        (ids::FLAG_VISUAL_IMPAIRED, options.visual_impaired_flag),
        (ids::FLAG_TEXT_DESCRIPTIONS, options.text_descriptions_flag),
        (ids::FLAG_ORIGINAL, options.original_flag),
        (ids::FLAG_COMMENTARY, options.commentary_flag),
    ]
}

/// The language from the option, the source or the default, in the wanted form.
fn track_language(
    source: &SourceTrack,
    options: &TrackOptions,
    global: &GlobalOptions,
    langs: &Tables,
) -> Language {
    if let Some(language) = &options.language {
        return language.clone();
    }
    if let Some(language) = &source.language {
        // The source has checked the tag.
        return lang::parse(&language.ietf, langs, global.normalize_language_ietf)
            .unwrap_or_else(|_| language.clone());
    }
    global.default_language.clone().unwrap_or_else(|| Language {
        ietf: "und".to_owned(),
        iso639_2: "und".to_owned(),
    })
}

fn set_video_options(entry: &mut Element, options: &TrackOptions) {
    if let Some((width, height)) = display_size(entry, options) {
        let video = entry.master_mut(&[ids::VIDEO]);
        // The size is in pixels, whatever the source used.
        video.remove_all(ids::DISPLAY_UNIT);
        video.set(Element::uint(ids::DISPLAY_WIDTH, width));
        video.set(Element::uint(ids::DISPLAY_HEIGHT, height));
    }
    if let Some([left, top, right, bottom]) = options.cropping {
        let video = entry.master_mut(&[ids::VIDEO]);
        video.set(Element::uint(ids::PIXEL_CROP_LEFT, left));
        video.set(Element::uint(ids::PIXEL_CROP_TOP, top));
        video.set(Element::uint(ids::PIXEL_CROP_RIGHT, right));
        video.set(Element::uint(ids::PIXEL_CROP_BOTTOM, bottom));
    }
    let colour = &[ids::VIDEO, ids::COLOUR][..];
    let mastering = &[ids::VIDEO, ids::COLOUR, ids::MASTERING_METADATA][..];
    let projection = &[ids::VIDEO, ids::PROJECTION][..];
    let horizontal = |pair: Option<(u64, u64)>| pair.map(|(horizontal, _)| horizontal);
    let vertical = |pair: Option<(u64, u64)>| pair.map(|(_, vertical)| vertical);
    let integers = [
        (&[ids::VIDEO][..], ids::FIELD_ORDER, options.field_order),
        (&[ids::VIDEO], ids::STEREO_MODE, options.stereo_mode),
        (
            colour,
            ids::MATRIX_COEFFICIENTS,
            options.color_matrix_coefficients,
        ),
        (
            colour,
            ids::BITS_PER_CHANNEL,
            options.color_bits_per_channel,
        ),
        (
            colour,
            ids::CHROMA_SUBSAMPLING_HORZ,
            horizontal(options.chroma_subsample),
        ),
        (
            colour,
            ids::CHROMA_SUBSAMPLING_VERT,
            vertical(options.chroma_subsample),
        ),
        (
            colour,
            ids::CB_SUBSAMPLING_HORZ,
            horizontal(options.cb_subsample),
        ),
        (
            colour,
            ids::CB_SUBSAMPLING_VERT,
            vertical(options.cb_subsample),
        ),
        (
            colour,
            ids::CHROMA_SITING_HORZ,
            horizontal(options.chroma_siting),
        ),
        (
            colour,
            ids::CHROMA_SITING_VERT,
            vertical(options.chroma_siting),
        ),
        (colour, ids::RANGE, options.color_range),
        (
            colour,
            ids::TRANSFER_CHARACTERISTICS,
            options.color_transfer_characteristics,
        ),
        (colour, ids::PRIMARIES, options.color_primaries),
        (colour, ids::MAX_CLL, options.max_content_light),
        (colour, ids::MAX_FALL, options.max_frame_light),
        (projection, ids::PROJECTION_TYPE, options.projection_type),
    ];
    for (path, id, value) in integers {
        if let Some(value) = value {
            entry.master_mut(path).set(Element::uint(id, value));
        }
    }
    let corner = |index: usize| options.chromaticity_coordinates.map(|all| all[index]);
    let white = |index: usize| options.white_color_coordinates.map(|all| all[index]);
    let floats = [
        (mastering, ids::PRIMARY_R_CHROMATICITY_X, corner(0)),
        (mastering, ids::PRIMARY_R_CHROMATICITY_Y, corner(1)),
        (mastering, ids::PRIMARY_G_CHROMATICITY_X, corner(2)),
        (mastering, ids::PRIMARY_G_CHROMATICITY_Y, corner(3)),
        (mastering, ids::PRIMARY_B_CHROMATICITY_X, corner(4)),
        (mastering, ids::PRIMARY_B_CHROMATICITY_Y, corner(5)),
        (mastering, ids::WHITE_POINT_CHROMATICITY_X, white(0)),
        (mastering, ids::WHITE_POINT_CHROMATICITY_Y, white(1)),
        (mastering, ids::LUMINANCE_MAX, options.max_luminance),
        (mastering, ids::LUMINANCE_MIN, options.min_luminance),
        (
            projection,
            ids::PROJECTION_POSE_YAW,
            options.projection_pose_yaw,
        ),
        (
            projection,
            ids::PROJECTION_POSE_PITCH,
            options.projection_pose_pitch,
        ),
        (
            projection,
            ids::PROJECTION_POSE_ROLL,
            options.projection_pose_roll,
        ),
    ];
    for (path, id, value) in floats {
        if let Some(value) = value {
            entry.master_mut(path).set(Element::float(id, value));
        }
    }
    if let Some(data) = &options.projection_private {
        let element = Element::binary(ids::PROJECTION_PRIVATE, data.as_slice());
        entry.master_mut(projection).set(element);
    }
}

/// The display size from the options. An aspect ratio keeps the height of the pixels.
fn display_size(entry: &Element, options: &TrackOptions) -> Option<(u64, u64)> {
    if options.display_dimensions.is_some() {
        return options.display_dimensions;
    }
    let (width, height) = track::pixel_dimensions(entry)?;
    let scaled = |ratio: Ratio, size| Some((ratio.times(size)?.max(1), height));
    match (options.aspect_ratio, options.aspect_ratio_factor) {
        (Some(ratio), _) => scaled(ratio, height),
        (None, Some(factor)) => scaled(factor, width),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Normalize;

    fn source(kind: TrackKind, entry: Vec<Element>) -> SourceTrack {
        SourceTrack {
            tid: 0,
            kind,
            supported: true,
            codec_id: "X".to_owned(),
            codec_label: "X".to_owned(),
            entry: Element::master(ids::TRACK_ENTRY, entry),
            uid: Some(5),
            language: None,
            name: Some("source".to_owned()),
            flags: vec![(ids::FLAG_DEFAULT, 0), (ids::FLAG_FORCED, 1)],
            properties: Vec::new(),
        }
    }

    const ROLE: TrackRole = TrackRole {
        number: 3,
        uid: 9,
        primary_video: false,
        leads_cues: false,
    };

    fn build(source: &SourceTrack, options: &TrackOptions, global: &GlobalOptions) -> OutTrack {
        out_track(source, options, global, ROLE, &Tables::builtin())
    }

    #[test]
    fn an_option_wins_over_the_source_and_the_source_over_nothing() {
        let template = vec![
            Element::uint(ids::TRACK_TYPE, 2),
            Element::uint(ids::DEFAULT_DURATION, 1),
        ];
        let mut source = source(TrackKind::Audio, template);
        let global = GlobalOptions::default();
        let children = |options: &TrackOptions, source: &SourceTrack, global: &GlobalOptions| {
            let mut entry = build(source, options, global).entry;
            std::mem::take(entry.children_mut())
        };
        let start = |rest: Vec<Element>| {
            let mut expected = vec![
                Element::uint(ids::TRACK_NUMBER, 3),
                Element::uint(ids::TRACK_UID, 9),
                Element::uint(ids::TRACK_TYPE, 2),
            ];
            expected.extend(rest);
            expected
        };
        assert_eq!(
            children(&TrackOptions::default(), &source, &global),
            start(vec![
                Element::uint(ids::FLAG_DEFAULT, 0),
                Element::uint(ids::FLAG_FORCED, 1),
                Element::text(ids::NAME, "source"),
                Element::text(ids::LANGUAGE, "und"),
                Element::text(ids::LANGUAGE_BCP47, "und"),
                Element::uint(ids::DEFAULT_DURATION, 1),
            ])
        );
        let options = TrackOptions {
            default_track_flag: Some(true),
            commentary_flag: Some(false),
            track_name: Some(String::new()),
            default_duration: Some(7),
            audio_emphasis: Some(1),
            // Not for audio.
            stereo_mode: Some(1),
            ..TrackOptions::default()
        };
        source.language = Some(Language {
            ietf: "zh-yue".to_owned(),
            iso639_2: "chi".to_owned(),
        });
        let global = GlobalOptions {
            disable_language_ietf: true,
            normalize_language_ietf: Normalize::Off,
            ..GlobalOptions::default()
        };
        let emphasis = Element::uint(ids::EMPHASIS, 1);
        assert_eq!(
            children(&options, &source, &global),
            start(vec![
                Element::uint(ids::FLAG_DEFAULT, 1),
                Element::uint(ids::FLAG_FORCED, 1),
                Element::uint(ids::FLAG_COMMENTARY, 0),
                Element::text(ids::LANGUAGE, "chi"),
                Element::uint(ids::DEFAULT_DURATION, 7),
                Element::master(ids::AUDIO, vec![emphasis]),
            ])
        );
    }

    #[test]
    fn languages_are_normalized() {
        let mut source = source(TrackKind::Audio, vec![]);
        source.language = Some(Language {
            ietf: "zh-yue".to_owned(),
            iso639_2: "chi".to_owned(),
        });
        let tag = |normalize_language_ietf| {
            let global = GlobalOptions {
                normalize_language_ietf,
                ..GlobalOptions::default()
            };
            let entry = build(&source, &TrackOptions::default(), &global).entry;
            entry.text_of(ids::LANGUAGE_BCP47).unwrap().to_owned()
        };
        assert_eq!(tag(Normalize::Canonical), "yue");
        assert_eq!(tag(Normalize::Off), "zh-yue");
    }

    #[test]
    fn aspect_ratios_keep_the_height() {
        let video = Element::master(
            ids::VIDEO,
            vec![
                Element::uint(ids::PIXEL_WIDTH, 720),
                Element::uint(ids::PIXEL_HEIGHT, 576),
                Element::uint(ids::DISPLAY_UNIT, 3),
            ],
        );
        let source = source(TrackKind::Video, vec![video]);
        let size = |options: TrackOptions| {
            let entry = build(&source, &options, &GlobalOptions::default()).entry;
            let video = entry.find(ids::VIDEO).unwrap();
            assert_eq!(video.uint_of(ids::DISPLAY_UNIT), None);
            (
                video.uint_of(ids::DISPLAY_WIDTH).unwrap(),
                video.uint_of(ids::DISPLAY_HEIGHT).unwrap(),
            )
        };
        let ratio = TrackOptions {
            aspect_ratio: Ratio::parse("16/9"),
            ..TrackOptions::default()
        };
        assert_eq!(size(ratio), (1024, 576));
        let factor = TrackOptions {
            aspect_ratio_factor: Ratio::parse("1.5"),
            ..TrackOptions::default()
        };
        assert_eq!(size(factor), (1080, 576));
        let dimensions = TrackOptions {
            display_dimensions: Some((4, 3)),
            ..TrackOptions::default()
        };
        assert_eq!(size(dimensions), (4, 3));
    }

    #[test]
    fn the_defaults_depend_on_kind_and_codec() {
        let modes = |kind, codec_id: &str, leads_cues| {
            let mut source = source(kind, vec![]);
            source.codec_id = codec_id.to_owned();
            let role = TrackRole { leads_cues, ..ROLE };
            let options = TrackOptions::default();
            let global = GlobalOptions::default();
            let track = out_track(&source, &options, &global, role, &Tables::builtin());
            assert_eq!(track.lacing, LacingMode::Off);
            (track.cue_mode, track.compression)
        };
        let (none, zlib) = (Compression::None, Compression::Zlib);
        assert_eq!(
            modes(TrackKind::Video, "V_VP9", false),
            (CueMode::Keyframes, none)
        );
        assert_eq!(
            modes(TrackKind::Audio, "A_AC3", false),
            (CueMode::None, none)
        );
        assert_eq!(
            modes(TrackKind::Audio, "A_AC3", true),
            (CueMode::FirstPerCluster, none)
        );
        assert_eq!(
            modes(TrackKind::Subtitle, "S_TEXT/UTF8", false),
            (CueMode::All, none)
        );
        for codec_id in ["S_HDMV/PGS", "S_VOBSUB", "S_DVBSUB"] {
            let expected = (CueMode::All, zlib);
            assert_eq!(modes(TrackKind::Subtitle, codec_id, false), expected);
        }
    }

    #[test]
    fn tracks_are_sorted_by_kind_after_the_wanted_ones() {
        let track = |input, tid, kind| Selected { input, tid, kind };
        let mut tracks = [
            track(0, 0, TrackKind::Subtitle),
            track(0, 1, TrackKind::Audio),
            track(1, 0, TrackKind::Audio),
            track(1, 1, TrackKind::Video),
        ];
        let mut order = |first: &[(usize, u64)]| {
            sort(&mut tracks, first);
            tracks.map(|track| (track.input, track.tid))
        };
        assert_eq!(order(&[]), [(1, 1), (0, 1), (1, 0), (0, 0)]);
        assert_eq!(
            order(&[(0, 0), (7, 7), (1, 0)]),
            [(0, 0), (1, 0), (1, 1), (0, 1)]
        );
    }

    #[test]
    fn used_uids_are_replaced() {
        let mut uids = UidSource::Seeded(1);
        let mut used = UsedUids::default();
        assert_eq!(used.take(Some(5), &mut uids), 5);
        let second = used.take(Some(5), &mut uids);
        assert_ne!(second, 5);
        assert_ne!(used.take(Some(0), &mut uids), 0);
        assert_ne!(used.take(None, &mut uids), second);
    }
}
