//! What to mux and how. Plain data; [`parse`] reads the values as they are written on a command
//! line.
//!
//! Unless a field says otherwise, `None` and `false` mean that the option was not given, and times
//! are nanoseconds.

pub mod parse;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::attachment::AttachmentSpec;
use crate::chapters::ChapterLoad;
use crate::chapters::generate::GenerateMode;
use crate::error::Error;
use crate::lang::{Language, LanguageRules, Normalize};
use crate::matroska::index::{ParseMode, index_segment};
use crate::matroska::info;
use crate::matroska::load::load_merged;
use crate::matroska::schema::ids;
use crate::matroska::track::TrackKind;
use crate::matroska::writer::{Compression, CueMode, LacingMode};
use crate::time::Ratio;

/// Everything one run of the muxer does.
#[derive(Debug, Clone, Default)]
pub struct MergeJob {
    pub output: PathBuf,
    pub global: GlobalOptions,
    pub inputs: Vec<InputSpec>,
    pub attachments: Vec<AttachmentSpec>,
    /// Input index and track ID of the tracks that come first in the output.
    pub track_order: Vec<(usize, u64)>,
    pub append_to: Vec<AppendMapping>,
    pub split: Option<SplitSpec>,
    pub link: LinkOptions,
}

impl MergeJob {
    /// Whether to write WebM, which the name of the output can also ask for.
    pub fn is_webm(&self) -> bool {
        self.global.webm || has_extension(&self.output, "webm")
    }
}

/// Whether a path has the given extension, in any case.
pub(crate) fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|other| other.eq_ignore_ascii_case(extension))
}

/// Options for the whole output.
#[derive(Debug, Clone, Default)]
pub struct GlobalOptions {
    pub webm: bool,
    pub title: Option<String>,
    /// For tracks whose source does not know the language; undetermined when missing.
    pub default_language: Option<Language>,
    pub segmentinfo: Option<PathBuf>,
    /// The SegmentUUIDs of the output files in order.
    pub segment_uid: Vec<[u8; 16]>,
    pub chapters: Option<PathBuf>,
    pub chapter_language: Option<Language>,
    pub chapter_charset: Option<String>,
    pub generate_chapters: Option<GenerateMode>,
    pub generate_chapters_name_template: Option<String>,
    pub cue_chapter_name_format: Option<String>,
    pub global_tags: Option<PathBuf>,
    pub cluster_length: Option<ClusterLength>,
    pub clusters_in_meta_seek: bool,
    pub timestamp_scale: Option<TimestampScale>,
    pub enable_durations: bool,
    pub no_cues: bool,
    pub no_date: bool,
    pub date: Option<jiff::Timestamp>,
    pub disable_track_statistics_tags: bool,
    pub disable_language_ietf: bool,
    pub normalize_language_ietf: Normalize,
    pub stop_after_video_ends: bool,
    /// The seed for all UIDs.
    pub deterministic: Option<u64>,
    pub split_max_files: Option<u32>,
    pub append_mode: AppendMode,
    pub enable_legacy_font_mime_types: bool,
    pub abort_on_warnings: bool,
    pub quiet: bool,
    pub verbose: u8,
    pub redirect_output: Option<PathBuf>,
    pub no_bom: bool,
    pub flush_on_close: bool,
    pub probe_range_percentage: Option<f64>,
    /// For every decoder and encoder; libavcodec decides when missing.
    pub threads: Option<u32>,
}

impl GlobalOptions {
    pub fn language_rules(&self) -> LanguageRules {
        LanguageRules {
            normalize: self.normalize_language_ietf,
            write_ietf: !self.disable_language_ietf,
        }
    }

    /// How the file of `--chapters` is read.
    pub fn chapter_load(&self) -> ChapterLoad {
        ChapterLoad {
            charset: self.chapter_charset.clone(),
            language: self.chapter_language.clone(),
            languages: self.language_rules(),
            cue_name_format: self.cue_chapter_name_format.clone(),
            name_template: self.generate_chapters_name_template.clone(),
            keep_last_chapter: false,
        }
    }
}

/// The limit of a Cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterLength {
    Blocks(u32),
    /// Nanoseconds.
    Duration(u64),
}

/// The length of a Segment tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimestampScale {
    Nanoseconds(u64),
    /// One sample of the first audio track.
    AudioSample,
}

/// What the timestamps of an appended track continue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppendMode {
    /// The end of the whole previous input.
    #[default]
    File,
    /// The end of the track it is appended to.
    Track,
}

/// Options for one input.
#[derive(Debug, Clone, PartialEq)]
pub struct FileOptions {
    pub audio_tracks: Option<TrackList>,
    pub video_tracks: Option<TrackList>,
    pub subtitle_tracks: Option<TrackList>,
    pub button_tracks: Option<TrackList>,
    pub track_tags: Option<TrackList>,
    pub attachments: Option<AttachmentList>,
    pub no_audio: bool,
    pub no_video: bool,
    pub no_subtitles: bool,
    pub no_buttons: bool,
    pub no_track_tags: bool,
    pub no_chapters: bool,
    pub no_attachments: bool,
    pub no_global_tags: bool,
    pub regenerate_track_uids: bool,
    pub chapter_sync: Option<Sync>,
    /// The playlist to take from a disc.
    pub playlist: Option<String>,
    /// Counted from 1.
    pub angle: u8,
    pub keep_last_chapter: bool,
    pub title_from_disc: bool,
    pub attach_disc_cover: bool,
    pub keep_dolby_vision_layers_separate: bool,
    /// Copied from the global options.
    pub probe_range_percentage: Option<f64>,
    /// Copied from the global options.
    pub default_language: Option<Language>,
    /// Copied from the global options.
    pub threads: Option<u32>,
}

impl Default for FileOptions {
    fn default() -> Self {
        Self {
            audio_tracks: None,
            video_tracks: None,
            subtitle_tracks: None,
            button_tracks: None,
            track_tags: None,
            attachments: None,
            no_audio: false,
            no_video: false,
            no_subtitles: false,
            no_buttons: false,
            no_track_tags: false,
            no_chapters: false,
            no_attachments: false,
            no_global_tags: false,
            regenerate_track_uids: false,
            chapter_sync: None,
            playlist: None,
            angle: 1,
            keep_last_chapter: false,
            title_from_disc: false,
            attach_disc_cover: false,
            keep_dolby_vision_layers_separate: false,
            probe_range_percentage: None,
            default_language: None,
            threads: None,
        }
    }
}

impl FileOptions {
    /// The list for one kind of track, and whether the kind is switched off.
    fn tracks_of(&self, kind: TrackKind) -> (Option<&TrackList>, bool) {
        match kind {
            TrackKind::Video => (self.video_tracks.as_ref(), self.no_video),
            TrackKind::Audio => (self.audio_tracks.as_ref(), self.no_audio),
            TrackKind::Subtitle => (self.subtitle_tracks.as_ref(), self.no_subtitles),
            TrackKind::Button => (self.button_tracks.as_ref(), self.no_buttons),
        }
    }

    /// Whether a track is copied.
    pub fn selects_track(&self, kind: TrackKind, tid: u64, language: Option<&Language>) -> bool {
        let (list, none) = self.tracks_of(kind);
        !none && list.is_none_or(|list| list.selects(tid, language))
    }

    /// Whether the ID of a track is in the list for its kind, so that leaving the track out is an
    /// error.
    pub fn names_track(&self, kind: TrackKind, tid: u64) -> bool {
        let (list, _) = self.tracks_of(kind);
        list.is_some_and(|list| !list.exclude && list.items.contains(&TrackItem::Id(tid)))
    }

    /// Whether the tags of a track are copied.
    pub fn selects_track_tags(&self, tid: u64, language: Option<&Language>) -> bool {
        let list = self.track_tags.as_ref();
        !self.no_track_tags && list.is_none_or(|list| list.selects(tid, language))
    }

    /// The output files that get the attachment with an ID counted from 1; `None` for no file.
    pub fn attachment_scope(&self, id: u64) -> Option<AttachmentScope> {
        if self.no_attachments {
            return None;
        }
        match &self.attachments {
            Some(list) => list.scope(id),
            None => Some(AttachmentScope::All),
        }
    }

    /// Refuses a list together with the switch that turns the same thing off.
    pub fn check(&self) -> Result<(), Error> {
        let pairs = [
            ("audio", self.no_audio && self.audio_tracks.is_some()),
            ("video", self.no_video && self.video_tracks.is_some()),
            (
                "subtitles",
                self.no_subtitles && self.subtitle_tracks.is_some(),
            ),
            ("buttons", self.no_buttons && self.button_tracks.is_some()),
            (
                "track-tags",
                self.no_track_tags && self.track_tags.is_some(),
            ),
            (
                "attachments",
                self.no_attachments && self.attachments.is_some(),
            ),
        ];
        match pairs.into_iter().find(|&(_, conflict)| conflict) {
            Some((name, _)) => Err(Error::Invalid(format!(
                "--no-{name} cannot be combined with a list of what to copy"
            ))),
            None => Ok(()),
        }
    }
}

/// The tracks to copy, or with `exclude` the ones not to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackList {
    pub exclude: bool,
    pub items: Vec<TrackItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackItem {
    Id(u64),
    /// All tracks in the language. One without a script, region and so on also stands for its
    /// variants: `en` covers `en-GB`.
    Language(Language),
}

impl TrackList {
    pub fn selects(&self, tid: u64, language: Option<&Language>) -> bool {
        let listed = self.items.iter().any(|item| match item {
            TrackItem::Id(id) => *id == tid,
            TrackItem::Language(wanted) => {
                language.is_some_and(|language| covers(&wanted.ietf, &language.ietf))
            }
        });
        listed != self.exclude
    }
}

/// Whether the BCP 47 tag `wanted` is `tag` or a prefix of it.
fn covers(wanted: &str, tag: &str) -> bool {
    let start = tag.get(..wanted.len());
    start.is_some_and(|start| start.eq_ignore_ascii_case(wanted))
        && matches!(tag.as_bytes().get(wanted.len()), None | Some(b'-'))
}

/// The output files that get an attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentScope {
    All,
    First,
}

/// The attachments to copy by ID, or with `exclude` the ones not to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentList {
    pub exclude: bool,
    pub items: Vec<(u64, AttachmentScope)>,
}

impl AttachmentList {
    fn scope(&self, id: u64) -> Option<AttachmentScope> {
        let item = self.items.iter().find(|&&(other, _)| other == id);
        match (self.exclude, item) {
            (false, item) => item.map(|&(_, scope)| scope),
            (true, None) => Some(AttachmentScope::All),
            (true, Some(_)) => None,
        }
    }
}

/// A correction of timestamps: they are multiplied by `ratio`, then moved by `offset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sync {
    pub offset: i64,
    pub ratio: Ratio,
}

impl Sync {
    pub fn timestamp(self, timestamp: i64) -> i64 {
        let den = i128::from(self.ratio.den());
        let scaled = i128::from(timestamp) * i128::from(self.ratio.num()) + den / 2;
        let moved = scaled.div_euclid(den) + i128::from(self.offset);
        moved.clamp(i64::MIN.into(), i64::MAX.into()) as i64
    }

    pub fn duration(self, duration: u64) -> u64 {
        self.ratio.times(duration).unwrap_or(u64::MAX)
    }
}

/// The tracks of an input that an option applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSel {
    Id(u64),
    /// Every track; options for a specific one win.
    All,
}

/// Options for one track. A value replaces the one of the source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackOptions {
    pub sync: Option<Sync>,
    pub cues: Option<CueMode>,
    pub default_track_flag: Option<bool>,
    pub track_enabled_flag: Option<bool>,
    pub forced_display_flag: Option<bool>,
    pub hearing_impaired_flag: Option<bool>,
    pub visual_impaired_flag: Option<bool>,
    pub text_descriptions_flag: Option<bool>,
    pub original_flag: Option<bool>,
    pub commentary_flag: Option<bool>,
    pub track_name: Option<String>,
    pub language: Option<Language>,
    pub tags: Option<PathBuf>,
    pub timestamps: Option<PathBuf>,
    pub default_duration: Option<u64>,
    pub compression: Option<Compression>,
    pub lacing: Option<LacingMode>,

    pub aac_is_sbr: Option<bool>,
    /// See [`parse::AUDIO_EMPHASIS`].
    pub audio_emphasis: Option<u64>,
    pub reduce_to_core: bool,
    pub remove_dialog_normalization_gain: bool,

    pub fourcc: Option<[u8; 4]>,
    /// Width and height. At most one of this and the next two is set.
    pub display_dimensions: Option<(u64, u64)>,
    /// Width by height of the displayed picture.
    pub aspect_ratio: Option<Ratio>,
    /// Multiplies the ratio of the pixel dimensions.
    pub aspect_ratio_factor: Option<Ratio>,
    /// Left, top, right, bottom.
    pub cropping: Option<[u64; 4]>,
    pub color_matrix_coefficients: Option<u64>,
    pub color_bits_per_channel: Option<u64>,
    /// This and the next two: horizontal, vertical.
    pub chroma_subsample: Option<(u64, u64)>,
    pub cb_subsample: Option<(u64, u64)>,
    pub chroma_siting: Option<(u64, u64)>,
    pub color_range: Option<u64>,
    pub color_transfer_characteristics: Option<u64>,
    pub color_primaries: Option<u64>,
    pub max_content_light: Option<u64>,
    pub max_frame_light: Option<u64>,
    /// Red x and y, green x and y, blue x and y.
    pub chromaticity_coordinates: Option<[f64; 6]>,
    pub white_color_coordinates: Option<[f64; 2]>,
    pub max_luminance: Option<f64>,
    pub min_luminance: Option<f64>,
    pub projection_type: Option<u64>,
    pub projection_private: Option<Vec<u8>>,
    pub projection_pose_yaw: Option<f64>,
    pub projection_pose_pitch: Option<f64>,
    pub projection_pose_roll: Option<f64>,
    pub field_order: Option<u64>,
    /// See [`parse::STEREO_MODES`].
    pub stereo_mode: Option<u64>,
    pub fix_bitstream_timing_information: Option<bool>,

    pub sub_charset: Option<String>,

    /// See [`InputSpec::encode_spec`].
    pub encode: EncodeOptions,
}

/// The options about encoding as they were given. Options for all tracks can name an encoder for
/// video and one for audio, so nothing here knows yet what it applies to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncodeOptions {
    pub video_codec: Option<CodecChoice>,
    pub audio_codec: Option<CodecChoice>,
    /// Names and values in the order they were given; the last value of a name counts.
    pub options: Vec<(String, String)>,
    pub bit_rate: Option<u64>,
    pub pix_fmt: Option<String>,
    pub video_filter: Option<String>,
    pub audio_filter: Option<String>,
}

/// Whether a track is encoded again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecChoice {
    Copy,
    /// The name of a libavcodec encoder.
    Encoder(String),
}

/// How a track is encoded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncodeSpec {
    /// The name of a libavcodec encoder.
    pub encoder: String,
    /// Options for the encoder; the last value of a name counts.
    pub options: Vec<(String, String)>,
    /// Bits per second.
    pub bit_rate: Option<u64>,
    /// The name of a pixel format; the one of the source when missing.
    pub pix_fmt: Option<String>,
    /// A libavfilter graph with one input and one output.
    pub filter: Option<String>,
    /// The number of threads; libavcodec chooses it when missing.
    pub threads: Option<u32>,
}

impl EncodeOptions {
    /// These options, completed by the ones of `base` where they say nothing.
    fn over(self, base: Self) -> Self {
        let mut options = base.options;
        options.extend(self.options);
        Self {
            video_codec: self.video_codec.or(base.video_codec),
            audio_codec: self.audio_codec.or(base.audio_codec),
            options,
            bit_rate: self.bit_rate.or(base.bit_rate),
            pix_fmt: self.pix_fmt.or(base.pix_fmt),
            video_filter: self.video_filter.or(base.video_filter),
            audio_filter: self.audio_filter.or(base.audio_filter),
        }
    }

    /// The first option that makes no sense for a kind of track.
    fn misplaced(&self, kind: TrackKind) -> Option<&'static str> {
        let (video, audio) = (kind == TrackKind::Video, kind == TrackKind::Audio);
        let flags = [
            ("--video-codec", self.video_codec.is_some(), video),
            ("--audio-codec", self.audio_codec.is_some(), audio),
            ("--video-filter", self.video_filter.is_some(), video),
            ("--audio-filter", self.audio_filter.is_some(), audio),
            ("--pix-fmt", self.pix_fmt.is_some(), video),
            ("--codec-option", !self.options.is_empty(), video || audio),
            ("--bitrate", self.bit_rate.is_some(), video || audio),
        ];
        let (flag, ..) = flags.into_iter().find(|&(_, given, fits)| given && !fits)?;
        Some(flag)
    }

    /// Whether anything but the choice of the encoder was given.
    fn has_details(&self) -> bool {
        let choice_only = Self {
            video_codec: self.video_codec.clone(),
            audio_codec: self.audio_codec.clone(),
            ..Self::default()
        };
        *self != choice_only
    }
}

impl TrackOptions {
    /// These options, completed by the ones of `base` where they say nothing.
    pub fn over(self, base: Self) -> Self {
        // The three ways to say how large a picture is displayed replace each other.
        let base = if self.sets_display_size() {
            Self {
                display_dimensions: None,
                aspect_ratio: None,
                aspect_ratio_factor: None,
                ..base
            }
        } else {
            base
        };
        Self {
            sync: self.sync.or(base.sync),
            cues: self.cues.or(base.cues),
            default_track_flag: self.default_track_flag.or(base.default_track_flag),
            track_enabled_flag: self.track_enabled_flag.or(base.track_enabled_flag),
            forced_display_flag: self.forced_display_flag.or(base.forced_display_flag),
            hearing_impaired_flag: self.hearing_impaired_flag.or(base.hearing_impaired_flag),
            visual_impaired_flag: self.visual_impaired_flag.or(base.visual_impaired_flag),
            text_descriptions_flag: self.text_descriptions_flag.or(base.text_descriptions_flag),
            original_flag: self.original_flag.or(base.original_flag),
            commentary_flag: self.commentary_flag.or(base.commentary_flag),
            track_name: self.track_name.or(base.track_name),
            language: self.language.or(base.language),
            tags: self.tags.or(base.tags),
            timestamps: self.timestamps.or(base.timestamps),
            default_duration: self.default_duration.or(base.default_duration),
            compression: self.compression.or(base.compression),
            lacing: self.lacing.or(base.lacing),
            aac_is_sbr: self.aac_is_sbr.or(base.aac_is_sbr),
            audio_emphasis: self.audio_emphasis.or(base.audio_emphasis),
            reduce_to_core: self.reduce_to_core || base.reduce_to_core,
            remove_dialog_normalization_gain: self.remove_dialog_normalization_gain
                || base.remove_dialog_normalization_gain,
            fourcc: self.fourcc.or(base.fourcc),
            display_dimensions: self.display_dimensions.or(base.display_dimensions),
            aspect_ratio: self.aspect_ratio.or(base.aspect_ratio),
            aspect_ratio_factor: self.aspect_ratio_factor.or(base.aspect_ratio_factor),
            cropping: self.cropping.or(base.cropping),
            color_matrix_coefficients: self
                .color_matrix_coefficients
                .or(base.color_matrix_coefficients),
            color_bits_per_channel: self.color_bits_per_channel.or(base.color_bits_per_channel),
            chroma_subsample: self.chroma_subsample.or(base.chroma_subsample),
            cb_subsample: self.cb_subsample.or(base.cb_subsample),
            chroma_siting: self.chroma_siting.or(base.chroma_siting),
            color_range: self.color_range.or(base.color_range),
            color_transfer_characteristics: self
                .color_transfer_characteristics
                .or(base.color_transfer_characteristics),
            color_primaries: self.color_primaries.or(base.color_primaries),
            max_content_light: self.max_content_light.or(base.max_content_light),
            max_frame_light: self.max_frame_light.or(base.max_frame_light),
            chromaticity_coordinates: self
                .chromaticity_coordinates
                .or(base.chromaticity_coordinates),
            white_color_coordinates: self
                .white_color_coordinates
                .or(base.white_color_coordinates),
            max_luminance: self.max_luminance.or(base.max_luminance),
            min_luminance: self.min_luminance.or(base.min_luminance),
            projection_type: self.projection_type.or(base.projection_type),
            projection_private: self.projection_private.or(base.projection_private),
            projection_pose_yaw: self.projection_pose_yaw.or(base.projection_pose_yaw),
            projection_pose_pitch: self.projection_pose_pitch.or(base.projection_pose_pitch),
            projection_pose_roll: self.projection_pose_roll.or(base.projection_pose_roll),
            field_order: self.field_order.or(base.field_order),
            stereo_mode: self.stereo_mode.or(base.stereo_mode),
            fix_bitstream_timing_information: self
                .fix_bitstream_timing_information
                .or(base.fix_bitstream_timing_information),
            sub_charset: self.sub_charset.or(base.sub_charset),
            encode: self.encode.over(base.encode),
        }
    }

    fn sets_display_size(&self) -> bool {
        self.display_dimensions.is_some()
            || self.aspect_ratio.is_some()
            || self.aspect_ratio_factor.is_some()
    }

    /// The flag of the first option that only the FFmpeg reader can carry out.
    pub fn ffmpeg_only_flag(&self) -> Option<&'static str> {
        let encodes =
            |choice: &Option<CodecChoice>| matches!(choice, Some(CodecChoice::Encoder(_)));
        let flags = [
            ("--reduce-to-core", self.reduce_to_core),
            (
                "--remove-dialog-normalization-gain",
                self.remove_dialog_normalization_gain,
            ),
            (
                "--fix-bitstream-timing-information",
                self.fix_bitstream_timing_information == Some(true),
            ),
            ("--aac-is-sbr", self.aac_is_sbr.is_some()),
            ("--fourcc", self.fourcc.is_some()),
            ("--sub-charset", self.sub_charset.is_some()),
            ("--video-codec", encodes(&self.encode.video_codec)),
            ("--audio-codec", encodes(&self.encode.audio_codec)),
        ];
        let (flag, _) = flags.into_iter().find(|&(_, given)| given)?;
        Some(flag)
    }
}

/// One input with its options.
#[derive(Debug, Clone, Default)]
pub struct InputSpec {
    /// Several files are read as if they were one.
    pub paths: Vec<PathBuf>,
    /// The input continues the previous one.
    pub append: bool,
    pub file: FileOptions,
    /// In the order they were given; later ones win over earlier ones.
    pub tracks: Vec<(TrackSel, TrackOptions)>,
}

impl InputSpec {
    /// The options that apply to a track.
    pub fn track_options(&self, tid: u64) -> TrackOptions {
        self.options_for(TrackSel::Id(tid))
            .over(self.options_for(TrackSel::All))
    }

    /// The options that were given for exactly this selection.
    fn options_for(&self, wanted: TrackSel) -> TrackOptions {
        let mut options = TrackOptions::default();
        for (selection, given) in &self.tracks {
            if *selection == wanted {
                options = given.clone().over(options);
            }
        }
        options
    }

    /// How a track of the given kind is encoded; `None` when it is copied.
    ///
    /// Options that name the track must make sense for it. Options for all tracks apply where
    /// they can.
    pub fn encode_spec(&self, tid: u64, kind: TrackKind) -> Result<Option<EncodeSpec>, Error> {
        let own = self.options_for(TrackSel::Id(tid)).encode;
        if let Some(flag) = own.misplaced(kind) {
            return Err(Error::Invalid(format!(
                "{flag} cannot be used for track {tid}, which is of another type"
            )));
        }
        let has_own_details = own.has_details();
        let options = own.over(self.options_for(TrackSel::All).encode);
        let (choice, filter, pix_fmt) = match kind {
            TrackKind::Video => (options.video_codec, options.video_filter, options.pix_fmt),
            TrackKind::Audio => (options.audio_codec, options.audio_filter, None),
            TrackKind::Subtitle | TrackKind::Button => return Ok(None),
        };
        match choice {
            Some(CodecChoice::Encoder(encoder)) => Ok(Some(EncodeSpec {
                encoder,
                options: options.options,
                bit_rate: options.bit_rate,
                pix_fmt,
                filter,
                threads: self.file.threads,
            })),
            Some(CodecChoice::Copy) | None if has_own_details => Err(Error::Invalid(format!(
                "there are encoding options for track {tid}, but it is not encoded"
            ))),
            Some(CodecChoice::Copy) | None => Ok(None),
        }
    }

    /// See [`TrackOptions::ffmpeg_only_flag`].
    pub fn ffmpeg_only_flag(&self) -> Option<&'static str> {
        let mut tracks = self.tracks.iter();
        tracks.find_map(|(_, options)| options.ffmpeg_only_flag())
    }
}

/// Appends a track to another one instead of to the one with the same ID in the previous input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppendMapping {
    pub src_input: usize,
    pub src_tid: u64,
    pub dst_input: usize,
    pub dst_tid: u64,
}

/// How the output files refer to each other and to other files by their SegmentUUIDs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkOptions {
    /// Link the parts of a split output.
    pub link: bool,
    pub previous: Option<[u8; 16]>,
    pub next: Option<[u8; 16]>,
}

/// A part of the inputs to keep. The bounds are times in nanoseconds or frame numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartRange {
    /// `None` is the start of the inputs.
    pub start: Option<u64>,
    /// `None` is the end of the inputs.
    pub end: Option<u64>,
    /// Goes on in the output file of the previous part.
    pub join_previous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChapterSplit {
    All,
    /// Chapter numbers from 1, ascending.
    Numbers(Vec<u32>),
}

/// Where a new output file begins. All lists are ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitSpec {
    /// Bytes.
    Size(u64),
    Duration(u64),
    Timestamps(Vec<u64>),
    Parts(Vec<PartRange>),
    /// Frame numbers count from 1.
    PartsFrames(Vec<PartRange>),
    Frames(Vec<u64>),
    Chapters(ChapterSplit),
}

/// A SegmentUUID, given directly or as the one of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentUidSource {
    Uid([u8; 16]),
    File(PathBuf),
}

impl SegmentUidSource {
    /// Reads the SegmentUUID from the file if there is one.
    pub fn resolve(&self) -> Result<[u8; 16], Error> {
        let path = match self {
            Self::Uid(uid) => return Ok(*uid),
            Self::File(path) => path,
        };
        let mut file = open_file(path)?;
        let index = index_segment(&mut file, ParseMode::Fast)?;
        load_merged(&mut file, &index, ids::INFO)?
            .and_then(|segment_info| info::segment_uuid(&segment_info))
            .ok_or_else(|| Error::Invalid(format!("{} has no segment UID", path.display())))
    }
}

/// Opens a file for reading; the error names it.
pub(crate) fn open_file(path: &Path) -> Result<std::fs::File, Error> {
    std::fs::File::open(path).map_err(|err| {
        std::io::Error::new(err.kind(), format!("cannot open {}: {err}", path.display())).into()
    })
}
