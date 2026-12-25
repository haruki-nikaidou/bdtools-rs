//! The arguments of `bdtools identify`.

use std::path::PathBuf;

use bdtools::identify::Format;
use bdtools::mux::options::{FileOptions, InputSpec};
use clap::ValueEnum;

#[derive(Debug, clap::Args)]
pub struct IdentifyArgs {
    /// The file, Blu-ray disc or playlist to describe
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// The form of the output
    #[arg(short = 'F', long, value_name = "FORMAT", default_value = "text")]
    identification_format: FormatArg,

    /// Short for --identification-format json
    #[arg(short = 'J', conflicts_with = "identification_format")]
    json: bool,

    #[command(flatten)]
    disc: DiscArgs,
}

/// Which playlist of a disc is described, and how.
#[derive(Debug, clap::Args)]
#[command(next_help_heading = "Options for Blu-ray discs and playlists")]
struct DiscArgs {
    /// The playlist to describe, such as 00800; without one the playlists are listed
    #[arg(long, value_name = "NAME")]
    playlist: Option<String>,

    /// The camera angle to read, counted from 1
    #[arg(long, value_name = "N", default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..))]
    angle: u8,

    /// Keep a chapter that starts within the last 5 seconds of a playlist
    #[arg(long)]
    keep_last_chapter: bool,

    /// Take the title from the disc
    #[arg(long)]
    title_from_disc: bool,

    /// Attach the largest cover image of the disc
    #[arg(long)]
    attach_disc_cover: bool,

    /// Show the enhancement layer of Dolby Vision as a track of its own
    #[arg(long)]
    keep_dolby_vision_layers_separate: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FormatArg {
    Text,
    Json,
}

impl IdentifyArgs {
    pub fn into_input(self) -> (InputSpec, Format) {
        let format = match (self.json, self.identification_format) {
            (true, _) | (false, FormatArg::Json) => Format::Json,
            (false, FormatArg::Text) => Format::Text,
        };
        let input = InputSpec {
            paths: vec![self.file],
            file: FileOptions {
                playlist: self.disc.playlist,
                angle: self.disc.angle,
                keep_last_chapter: self.disc.keep_last_chapter,
                title_from_disc: self.disc.title_from_disc,
                attach_disc_cover: self.disc.attach_disc_cover,
                keep_dolby_vision_layers_separate: self.disc.keep_dolby_vision_layers_separate,
                ..FileOptions::default()
            },
            ..InputSpec::default()
        };
        (input, format)
    }
}
