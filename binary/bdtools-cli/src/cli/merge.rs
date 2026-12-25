//! The arguments of `bdtools merge`.
//!
//! Options for inputs and tracks apply to the next input. `cmd::merge` reads that order from the
//! matches, because the fields here only keep the order within one option.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Args, Command, FromArgMatches};

const OUTPUT: &str = "Output";
const CHAPTERS_TAGS: &str = "Chapters and tags";
const SPLITTING: &str = "Splitting, linking and appending";
const ATTACHMENTS: &str = "Attachments";
const INPUT: &str = "Options for the next input";
const TRACK: &str =
    "Options for a track of the next input (TID from 'identify', -1 for all tracks)";

#[derive(Debug, Args)]
#[command(args_override_self = true)]
pub struct MergeArgs {
    /// The input files. "+" or a "+" in front of a name appends a file to the previous one,
    /// "[ a b ]" appends b to a, and "( a b )" reads several files as one
    #[arg(value_name = "INPUT", required = true)]
    pub inputs: Vec<OsString>,

    /// The file to write
    #[arg(short, long, value_name = "FILE")]
    pub output: PathBuf,

    /// Write a WebM file; also chosen by the extension .webm
    #[arg(short, long, help_heading = OUTPUT)]
    pub webm: bool,

    /// The title of the output, instead of that of the first input
    #[arg(long, allow_hyphen_values = true, help_heading = OUTPUT)]
    pub title: Option<String>,

    /// The language of tracks whose source does not tell it [default: und]
    #[arg(long, value_name = "LANGUAGE", help_heading = OUTPUT)]
    pub default_language: Option<String>,

    /// Read segment information from an XML file
    #[arg(long, value_name = "FILE", help_heading = OUTPUT)]
    pub segmentinfo: Option<PathBuf>,

    /// The segment UIDs of the output files: 32 hex digits, or =FILE for that of a Matroska file
    #[arg(long, value_name = "UID,...", help_heading = OUTPUT)]
    pub segment_uid: Option<String>,

    /// The tracks that come first, as input number (from 0) and track ID
    #[arg(long, value_name = "FID:TID,...", help_heading = OUTPUT)]
    pub track_order: Option<String>,

    /// The most blocks, or with the suffix "ms" the longest time, in a cluster
    #[arg(long, value_name = "N|Nms", help_heading = OUTPUT)]
    pub cluster_length: Option<String>,

    /// List all clusters in a second seek head
    #[arg(long, help_heading = OUTPUT)]
    pub clusters_in_meta_seek: bool,

    /// Nanoseconds per timestamp unit, or -1 for one sample of the first audio track
    /// [default: 1000000]
    #[arg(long, value_name = "N", allow_negative_numbers = true, help_heading = OUTPUT)]
    pub timestamp_scale: Option<String>,

    /// Write the duration of every frame
    #[arg(long, help_heading = OUTPUT)]
    pub enable_durations: bool,

    /// Write no index
    #[arg(long, help_heading = OUTPUT)]
    pub no_cues: bool,

    /// Do not write the date
    #[arg(long, help_heading = OUTPUT)]
    pub no_date: bool,

    /// The date to write, in ISO 8601 with an offset or Z, instead of now
    #[arg(long, value_name = "DATE", help_heading = OUTPUT)]
    pub date: Option<String>,

    /// Write no tags with statistics, and keep those of the inputs
    #[arg(long, help_heading = OUTPUT)]
    pub disable_track_statistics_tags: bool,

    /// Write only ISO 639-2 languages, no BCP 47 ones
    #[arg(long, help_heading = OUTPUT)]
    pub disable_language_ietf: bool,

    /// The form of BCP 47 languages: "canonical" (the default), "extlang" or "off"
    #[arg(long, value_name = "MODE", help_heading = OUTPUT)]
    pub normalize_language_ietf: Option<String>,

    /// Stop when the input of the first video track ends
    #[arg(long, help_heading = OUTPUT)]
    pub stop_after_video_ends: bool,

    /// Make the same bytes from the same inputs: UIDs come from a seed and dates are left out
    #[arg(long, value_name = "SEED", help_heading = OUTPUT)]
    pub deterministic: Option<String>,

    /// Read chapters from a file
    #[arg(long, value_name = "FILE", help_heading = CHAPTERS_TAGS)]
    pub chapters: Option<PathBuf>,

    /// The language of chapters that do not tell it [default: eng]
    #[arg(long, value_name = "LANGUAGE", help_heading = CHAPTERS_TAGS)]
    pub chapter_language: Option<String>,

    /// The character set of chapter files that do not tell it
    #[arg(long, value_name = "CHARSET", help_heading = CHAPTERS_TAGS)]
    pub chapter_charset: Option<String>,

    /// Make chapters: "when-appending" or "interval:TIME"
    #[arg(long, value_name = "MODE", help_heading = CHAPTERS_TAGS)]
    pub generate_chapters: Option<String>,

    /// The names of generated chapters [default: "Chapter <NUM:2>"]
    #[arg(long, value_name = "TEMPLATE", help_heading = CHAPTERS_TAGS)]
    pub generate_chapters_name_template: Option<String>,

    /// The names of chapters from cue sheets [default: "%p - %t"]
    #[arg(long, value_name = "FORMAT", help_heading = CHAPTERS_TAGS)]
    pub cue_chapter_name_format: Option<String>,

    /// Read tags for the whole output from an XML file
    #[arg(long, value_name = "FILE", help_heading = CHAPTERS_TAGS)]
    pub global_tags: Option<PathBuf>,

    /// Begin new files: "size:N[k|m|g]", "duration:TIME", "timestamps:A,...",
    /// "parts:A-B,[+]C-D,...", "parts-frames:...", "frames:A,..." or "chapters:all|A,..."
    #[arg(long, value_name = "SPEC", help_heading = SPLITTING)]
    pub split: Option<String>,

    /// The most files to write; the last one takes the rest
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(2..), help_heading = SPLITTING)]
    pub split_max_files: Option<u32>,

    /// Link the files of a split output to each other
    #[arg(long, help_heading = SPLITTING)]
    pub link: bool,

    /// Link the first output file to a segment before it
    #[arg(long, value_name = "UID|=FILE", help_heading = SPLITTING)]
    pub link_to_previous: Option<String>,

    /// Link the last output file to a segment behind it
    #[arg(long, value_name = "UID|=FILE", help_heading = SPLITTING)]
    pub link_to_next: Option<String>,

    /// Whether an appended track goes on behind the whole previous file ("file", the default) or
    /// behind the track in front of it ("track")
    #[arg(long, value_name = "MODE", help_heading = SPLITTING)]
    pub append_mode: Option<String>,

    /// Which tracks are appended to which
    #[arg(long, value_name = "SFID:STID:DFID:DTID,...", help_heading = SPLITTING)]
    pub append_to: Option<String>,

    /// Attach a file
    #[arg(long, value_name = "FILE", help_heading = ATTACHMENTS)]
    pub attach_file: Vec<PathBuf>,

    /// Attach a file to the first output file only
    #[arg(long, value_name = "FILE", help_heading = ATTACHMENTS)]
    pub attach_file_once: Vec<PathBuf>,

    /// The name for the next attached file
    #[arg(long, value_name = "NAME", allow_hyphen_values = true, help_heading = ATTACHMENTS)]
    pub attachment_name: Vec<String>,

    /// The MIME type for the next attached file
    #[arg(long, value_name = "TYPE", help_heading = ATTACHMENTS)]
    pub attachment_mime_type: Vec<String>,

    /// The description for the next attached file
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true, help_heading = ATTACHMENTS)]
    pub attachment_description: Vec<String>,

    /// Use the MIME types from before RFC 8081 for fonts
    #[arg(long, help_heading = ATTACHMENTS)]
    pub enable_legacy_font_mime_types: bool,

    /// Stop at the first warning
    #[arg(long)]
    pub abort_on_warnings: bool,

    /// Print only warnings and errors
    #[arg(short, long)]
    pub quiet: bool,

    /// Print more
    #[arg(short, long, action = ArgAction::Count)]
    pub verbose: u8,

    /// Write all messages to a file
    #[arg(short, long, value_name = "FILE")]
    pub redirect_output: Option<PathBuf>,

    /// Write text files without a byte order mark
    #[arg(long)]
    pub no_bom: bool,

    /// Wait until the output is on the disk
    #[arg(long)]
    pub flush_on_close: bool,

    /// How much of an input may be read to find its tracks, in percent [default: 0.3]
    #[arg(long, value_name = "PERCENT")]
    pub probe_range_percentage: Option<String>,

    /// The audio tracks to copy, by ID or language; "!" lists the ones not to copy
    #[arg(short, long, value_name = "[!]N,...", help_heading = INPUT)]
    pub audio_tracks: Vec<String>,

    /// The video tracks to copy
    #[arg(short = 'd', long, value_name = "[!]N,...", help_heading = INPUT)]
    pub video_tracks: Vec<String>,

    /// The subtitle tracks to copy
    #[arg(short, long, value_name = "[!]N,...", help_heading = INPUT)]
    pub subtitle_tracks: Vec<String>,

    /// The button tracks to copy
    #[arg(short, long, value_name = "[!]N,...", help_heading = INPUT)]
    pub button_tracks: Vec<String>,

    /// The tracks whose tags are copied
    #[arg(long, value_name = "[!]N,...", help_heading = INPUT)]
    pub track_tags: Vec<String>,

    /// The attachments to copy, to all output files or only the first
    #[arg(short = 'm', long, value_name = "[!]N[:all|first],...", help_heading = INPUT)]
    pub attachments: Vec<String>,

    /// Copy no audio
    #[arg(short = 'A', long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_audio: Vec<bool>,

    /// Copy no video
    #[arg(short = 'D', long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_video: Vec<bool>,

    /// Copy no subtitles
    #[arg(short = 'S', long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_subtitles: Vec<bool>,

    /// Copy no buttons
    #[arg(short = 'B', long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_buttons: Vec<bool>,

    /// Copy no tags of tracks
    #[arg(short = 'T', long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_track_tags: Vec<bool>,

    /// Copy no chapters
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_chapters: Vec<bool>,

    /// Copy no attachments
    #[arg(short = 'M', long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_attachments: Vec<bool>,

    /// Copy no tags that belong to no track
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub no_global_tags: Vec<bool>,

    /// Give the tracks new UIDs
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub regenerate_track_uids: Vec<bool>,

    /// Move the chapters by D milliseconds after multiplying their times by O/P
    #[arg(long, value_name = "D[,O[/P]]", allow_hyphen_values = true, help_heading = INPUT)]
    pub chapter_sync: Vec<String>,

    /// The playlist of a Blu-ray disc to read, such as 00800
    #[arg(long, value_name = "NAME", help_heading = INPUT)]
    pub playlist: Vec<String>,

    /// The camera angle to read, counted from 1
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..), help_heading = INPUT)]
    pub angle: Vec<u8>,

    /// Keep a chapter that starts within the last 5 seconds of a playlist
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub keep_last_chapter: Vec<bool>,

    /// Take the title from the disc
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub title_from_disc: Vec<bool>,

    /// Attach the largest cover image of the disc
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub attach_disc_cover: Vec<bool>,

    /// Copy the enhancement layer of Dolby Vision as a track of its own
    #[arg(long, num_args = 0, action = ArgAction::Append, default_missing_value = "true", help_heading = INPUT)]
    pub keep_dolby_vision_layers_separate: Vec<bool>,

    #[command(flatten)]
    pub track: TrackArgs,
}

/// An option of the form `--flag TID:value`.
pub struct TrackFlag {
    /// The name on the command line, the clap ID and the name `mux::options::parse` knows.
    pub name: &'static str,
    short: Option<char>,
    value: &'static str,
    help: &'static str,
}

impl TrackFlag {
    pub fn arg(&self, heading: &'static str) -> Arg {
        let arg = Arg::new(self.name)
            .long(self.name)
            .value_name(self.value)
            .help(self.help)
            .help_heading(heading)
            .action(ArgAction::Append)
            .allow_hyphen_values(true);
        match self.short {
            Some(short) => arg.short(short),
            None => arg,
        }
    }
}

pub const fn flag(name: &'static str, value: &'static str, help: &'static str) -> TrackFlag {
    TrackFlag {
        name,
        short: None,
        value,
        help,
    }
}

const fn short(short: char, flag: TrackFlag) -> TrackFlag {
    TrackFlag {
        short: Some(short),
        ..flag
    }
}

/// The options for tracks. They differ only in what this table says.
#[rustfmt::skip]
pub const TRACK_FLAGS: [TrackFlag; 49] = [
    short('y', flag("sync", "TID:D[,O[/P]]", "Move a track by D milliseconds after multiplying its times by O/P")),
    flag("cues", "TID:MODE", "What the index lists: none, iframes or all"),
    flag("default-track-flag", "TID[:BOOL]", "Whether players choose the track by default"),
    flag("track-enabled-flag", "TID[:BOOL]", "Whether the track is usable at all"),
    flag("forced-display-flag", "TID[:BOOL]", "Whether the track is always shown, like translated signs"),
    flag("hearing-impaired-flag", "TID[:BOOL]", "Whether the track suits users who hear badly"),
    flag("visual-impaired-flag", "TID[:BOOL]", "Whether the track suits users who see badly"),
    flag("text-descriptions-flag", "TID[:BOOL]", "Whether the track describes the video in text"),
    flag("original-flag", "TID[:BOOL]", "Whether the track is in the original language"),
    flag("commentary-flag", "TID[:BOOL]", "Whether the track is a commentary"),
    flag("track-name", "TID:NAME", "The name of the track"),
    flag("language", "TID:LANGUAGE", "The language of the track"),
    short('t', flag("tags", "TID:FILE", "Read tags for the track from an XML file")),
    flag("timestamps", "TID:FILE", "Read the timestamps of the frames from a file"),
    flag("default-duration", "TID:X", "The duration of a frame, such as 40ms, 25p or 24000/1001fps"),
    flag("compression", "TID:METHOD", "none or zlib"),
    flag("lacing", "TID:MODE", "Several audio frames per block: off (the default), auto, xiph, ebml or fixed"),
    flag("aac-is-sbr", "TID[:0|1]", "Whether the AAC track has spectral band replication"),
    flag("audio-emphasis", "TID:N|NAME", "The emphasis that was applied to the audio"),
    flag("reduce-to-core", "TID", "Copy only the lossy core of the audio"),
    flag("remove-dialog-normalization-gain", "TID", "Take the dialog normalization out of the audio"),
    short('f', flag("fourcc", "TID:FOURCC", "The FourCC of a Video for Windows track")),
    flag("display-dimensions", "TID:WxH", "The size to display the video with"),
    flag("aspect-ratio", "TID:RATIO|W/H", "The aspect ratio to display the video with"),
    flag("aspect-ratio-factor", "TID:F|N/D", "Multiply the aspect ratio of the pixels"),
    flag("cropping", "TID:L,T,R,B", "The pixels to hide on each side"),
    flag("color-matrix-coefficients", "TID:N", "The matrix coefficients"),
    flag("color-bits-per-channel", "TID:N", "The bits per color channel"),
    flag("chroma-subsample", "TID:H,V", "Pixels without own chroma values per pixel with them"),
    flag("cb-subsample", "TID:H,V", "The same for Cb alone, in addition to --chroma-subsample"),
    flag("chroma-siting", "TID:H,V", "Where chroma is sited: 0 unspecified, 1 top or left collocated, 2 half"),
    flag("color-range", "TID:N", "0 unspecified, 1 broadcast, 2 full, 3 defined by the matrix and transfer"),
    flag("color-transfer-characteristics", "TID:N", "The transfer characteristics"),
    flag("color-primaries", "TID:N", "The color primaries"),
    flag("max-content-light", "TID:N", "The maximum brightness of a pixel in cd/m²"),
    flag("max-frame-light", "TID:N", "The maximum average brightness of a frame in cd/m²"),
    flag("chromaticity-coordinates", "TID:RX,RY,GX,GY,BX,BY", "The primaries of the mastering display"),
    flag("white-color-coordinates", "TID:X,Y", "The white point of the mastering display"),
    flag("max-luminance", "TID:N", "The maximum luminance of the mastering display in cd/m²"),
    flag("min-luminance", "TID:N", "The minimum luminance of the mastering display in cd/m²"),
    flag("projection-type", "TID:N", "0 rectangular, 1 equirectangular, 2 cubemap, 3 mesh"),
    flag("projection-private", "TID:HEX", "Data for the projection"),
    flag("projection-pose-yaw", "TID:N", "The yaw of the projection"),
    flag("projection-pose-pitch", "TID:N", "The pitch of the projection"),
    flag("projection-pose-roll", "TID:N", "The roll of the projection"),
    flag("field-order", "TID:N", "0 progressive, 1 tff, 2 undetermined, 6 bff, 9 or 14 interleaved"),
    flag("stereo-mode", "TID:N|NAME", "How the video holds two views"),
    flag("fix-bitstream-timing-information", "TID[:0|1]", "Write the frame rate into the video, too"),
    flag("sub-charset", "TID:CHARSET", "The character set of text subtitles"),
];

/// Adds [`TRACK_FLAGS`]. The values are read from the matches.
#[derive(Debug)]
pub struct TrackArgs;

impl Args for TrackArgs {
    fn augment_args(command: Command) -> Command {
        command.args(TRACK_FLAGS.iter().map(|flag| flag.arg(TRACK)))
    }

    fn augment_args_for_update(command: Command) -> Command {
        Self::augment_args(command)
    }
}

impl FromArgMatches for TrackArgs {
    fn from_arg_matches(_: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self)
    }

    fn update_from_arg_matches(&mut self, _: &ArgMatches) -> Result<(), clap::Error> {
        Ok(())
    }
}
