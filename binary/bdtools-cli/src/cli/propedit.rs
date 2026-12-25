//! The arguments of `bdtools propedit`.

use std::ffi::OsString;
use std::path::PathBuf;

use bdtools::lang::{LanguageRules, Normalize};
use bdtools::matroska::index::ParseMode;
use clap::ValueEnum;

/// The actions run in the order they are given. `cmd::propedit` reads that order from the
/// matches, because the fields here only keep the order within one option.
#[derive(Debug, clap::Args)]
pub struct PropeditArgs {
    /// The Matroska file to edit
    #[arg(value_name = "FILE", required_unless_present = "list_property_names")]
    pub file: Option<PathBuf>,

    /// List the names of all properties and exit
    #[arg(short, long)]
    pub list_property_names: bool,

    /// How to look for the headers: "fast" follows the seek heads, "full" reads the whole file
    #[arg(short, long, value_enum, default_value_t = ParseModeArg::Fast, value_name = "MODE")]
    pub parse_mode: ParseModeArg,

    /// Select what the following changes apply to: "info" (the default), "track:N", "track:vN"
    /// (or aN, sN, bN), "track:=UID" or "track:@NUMBER"
    #[arg(short, long, value_name = "SELECTOR", help_heading = PROPERTIES)]
    pub edit: Vec<String>,

    /// Set a property, whether it exists or not
    #[arg(short, long, value_name = "NAME=VALUE", help_heading = PROPERTIES)]
    pub set: Vec<String>,

    /// Add a property that does not exist yet
    #[arg(short, long, value_name = "NAME=VALUE", help_heading = PROPERTIES)]
    pub add: Vec<String>,

    /// Delete a property
    #[arg(short, long, value_name = "NAME", help_heading = PROPERTIES)]
    pub delete: Vec<String>,

    /// Leave the BCP 47 language alone when the property "language" is changed, and write none
    /// for chapters and tags
    #[arg(long)]
    pub disable_language_ietf: bool,

    /// The form of BCP 47 languages
    #[arg(long, value_enum, default_value_t = NormalizeArg::Canonical, value_name = "MODE")]
    pub normalize_language_ietf: NormalizeArg,

    /// Replace tags by those in a file: "all:FILE", "global:FILE" or "track:N:FILE" with any
    /// track selector. Without a file name the tags are removed
    #[arg(short, long, value_name = "SELECTOR:FILE", help_heading = TAGS)]
    pub tags: Vec<String>,

    /// Replace the chapters by those in a file. An empty file name removes them
    #[arg(short, long, value_name = "FILE", help_heading = TAGS)]
    pub chapters: Vec<OsString>,

    /// The character set of chapter files that do not tell it themselves
    #[arg(long, value_name = "CHARSET", help_heading = TAGS)]
    pub chapter_charset: Option<String>,

    /// Count the frames and write tags with statistics for every track
    #[arg(long, help_heading = TAGS)]
    pub add_track_statistics_tags: bool,

    /// Delete the tags with statistics
    #[arg(long, help_heading = TAGS)]
    pub delete_track_statistics_tags: bool,

    /// Attach a file
    #[arg(long, value_name = "FILE", help_heading = ATTACHMENTS)]
    pub add_attachment: Vec<PathBuf>,

    /// Replace the content of attachments, selected with "N", "=UID", "name:NAME" or
    /// "mime-type:TYPE"; a colon in a name is written as \c
    #[arg(long, value_name = "SELECTOR:FILE", help_heading = ATTACHMENTS)]
    pub replace_attachment: Vec<String>,

    /// Change the name, type, description or UID of attachments
    #[arg(long, value_name = "SELECTOR", help_heading = ATTACHMENTS)]
    pub update_attachment: Vec<String>,

    /// Delete attachments
    #[arg(long, value_name = "SELECTOR", help_heading = ATTACHMENTS)]
    pub delete_attachment: Vec<String>,

    /// The name for the next added, replaced or updated attachment
    #[arg(long, value_name = "NAME", allow_hyphen_values = true, help_heading = ATTACHMENTS)]
    pub attachment_name: Vec<String>,

    /// The description for the next added, replaced or updated attachment
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true, help_heading = ATTACHMENTS)]
    pub attachment_description: Vec<String>,

    /// The MIME type for the next added, replaced or updated attachment
    #[arg(long, value_name = "TYPE", help_heading = ATTACHMENTS)]
    pub attachment_mime_type: Vec<String>,

    /// The UID for the next added, replaced or updated attachment
    #[arg(long, value_name = "UID", help_heading = ATTACHMENTS)]
    pub attachment_uid: Vec<u64>,

    /// Use the MIME types from before RFC 8081 for added fonts
    #[arg(long, help_heading = ATTACHMENTS)]
    pub enable_legacy_font_mime_types: bool,
}

const PROPERTIES: &str = "Properties";
const TAGS: &str = "Tags and chapters";
const ATTACHMENTS: &str = "Attachments";

impl PropeditArgs {
    pub fn languages(&self) -> LanguageRules {
        LanguageRules {
            normalize: match self.normalize_language_ietf {
                NormalizeArg::Canonical => Normalize::Canonical,
                NormalizeArg::Extlang => Normalize::Extlang,
                NormalizeArg::Off => Normalize::Off,
            },
            write_ietf: !self.disable_language_ietf,
        }
    }

    pub fn parse_mode(&self) -> ParseMode {
        match self.parse_mode {
            ParseModeArg::Fast => ParseMode::Fast,
            ParseModeArg::Full => ParseMode::Full,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ParseModeArg {
    Fast,
    Full,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum NormalizeArg {
    Canonical,
    Extlang,
    Off,
}
