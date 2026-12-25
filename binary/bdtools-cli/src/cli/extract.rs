//! The arguments of `bdtools extract`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use bdtools::extract::{AttachmentOutput, TrackMode, TrackOutput};
use clap::builder::{OsStringValueParser, TypedValueParser as _};

#[derive(Debug, clap::Args)]
pub struct ExtractArgs {
    #[command(subcommand)]
    pub mode: ExtractMode,

    /// Read the whole file instead of relying on its index
    #[arg(short = 'f', long, global = true)]
    pub parse_fully: bool,
}

#[derive(Debug, clap::Subcommand)]
pub enum ExtractMode {
    /// Write tracks into files of their own
    Tracks(TracksArgs),
    /// Write attached files
    Attachments {
        /// The Matroska file
        #[arg(value_name = "SRC")]
        source: PathBuf,

        /// The attachment ID (from 1) and the output file; without a file name, the stored one
        #[arg(value_name = "AID:[FILE]", required = true, value_parser = attachment_parser())]
        outputs: Vec<AttachmentOutput>,
    },
    /// Write the chapters as XML
    Chapters {
        /// The Matroska file
        #[arg(value_name = "SRC")]
        source: PathBuf,

        /// Write the simple format of the OGM tools instead
        #[arg(short, long)]
        simple: bool,

        /// Use only chapter names in this language
        #[arg(long, value_name = "LANG", requires = "simple")]
        simple_language: Option<String>,

        /// The output file; stdout when missing or '-'
        #[arg(value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Write the tags as XML
    Tags {
        /// The Matroska file
        #[arg(value_name = "SRC")]
        source: PathBuf,

        /// Leave out the tags that belong to tracks
        #[arg(short = 'T', long)]
        no_track_tags: bool,

        /// The output file; stdout when missing or '-'
        #[arg(value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Write a cue sheet made from the chapters and tags
    Cuesheet {
        /// The Matroska file
        #[arg(value_name = "SRC")]
        source: PathBuf,

        /// The output file; stdout when missing or '-'
        #[arg(value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Write the timestamps of tracks as timestamp files (format v2)
    #[command(name = "timestamps_v2")]
    TimestampsV2(TrackOutputs),
    /// Write the cues of tracks as text
    Cues(TrackOutputs),
}

#[derive(Debug, clap::Args)]
pub struct TracksArgs {
    /// Write only the frames, without a container
    #[arg(long, conflicts_with = "fullraw")]
    raw: bool,

    /// Write the CodecPrivate and the frames, without a container
    #[arg(long)]
    fullraw: bool,

    /// Convert text subtitles to this character set
    #[arg(short = 'c', value_name = "CHARSET", conflicts_with_all = ["raw", "fullraw"])]
    pub charset: Option<String>,

    /// Also write a cue sheet next to every output file
    #[arg(long)]
    pub cuesheet: bool,

    #[command(flatten)]
    pub tracks: TrackOutputs,
}

impl TracksArgs {
    pub fn mode(&self) -> TrackMode {
        match (self.raw, self.fullraw) {
            (true, _) => TrackMode::Raw,
            (false, true) => TrackMode::FullRaw,
            (false, false) => TrackMode::Container,
        }
    }
}

#[derive(Debug, clap::Args)]
pub struct TrackOutputs {
    /// The Matroska file
    #[arg(value_name = "SRC")]
    pub source: PathBuf,

    /// The track ID and the output file
    #[arg(value_name = "TID:FILE", required = true, value_parser = track_parser())]
    pub outputs: Vec<TrackOutput>,
}

fn track_parser() -> impl clap::builder::TypedValueParser<Value = TrackOutput> {
    OsStringValueParser::new().try_map(|text: OsString| {
        let (tid, path) = split_id(&text).ok_or("expected TID:FILE")?;
        if path.is_empty() {
            return Err("the file name is missing");
        }
        Ok(TrackOutput {
            tid,
            path: path.into(),
        })
    })
}

fn attachment_parser() -> impl clap::builder::TypedValueParser<Value = AttachmentOutput> {
    OsStringValueParser::new().try_map(|text: OsString| {
        let (aid, path) = split_id(&text).ok_or("expected AID:[FILE]")?;
        Ok::<_, &str>(AttachmentOutput {
            aid,
            path: (!path.is_empty()).then(|| path.into()),
        })
    })
}

/// Splits `ID:rest` at the first colon.
fn split_id(text: &OsStr) -> Option<(u64, &OsStr)> {
    let colon = text.as_encoded_bytes().iter().position(|&b| b == b':')?;
    let (id, rest) = split_at(text, colon)?;
    if !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((id.parse().ok()?, rest))
}

/// The text in front of the colon and what is behind it, which may be a name that is not Unicode.
#[cfg(unix)]
fn split_at(text: &OsStr, colon: usize) -> Option<(&str, &OsStr)> {
    use std::os::unix::ffi::OsStrExt as _;
    let bytes = text.as_bytes();
    let id = str::from_utf8(&bytes[..colon]).ok()?;
    Some((id, OsStr::from_bytes(&bytes[colon + 1..])))
}

#[cfg(not(unix))]
fn split_at(text: &OsStr, colon: usize) -> Option<(&str, &OsStr)> {
    let text = text.to_str()?;
    Some((&text[..colon], OsStr::new(&text[colon + 1..])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_split_at_the_first_colon() {
        let split = |text| split_id(OsStr::new(text));
        assert_eq!(split("0:C:\\a.h264"), Some((0, OsStr::new("C:\\a.h264"))));
        assert_eq!(split("12:"), Some((12, OsStr::new(""))));
        for text in [
            "",
            "1",
            ":a",
            "-1:a",
            "+1:a",
            "a:1",
            "99999999999999999999:a",
        ] {
            assert_eq!(split(text), None, "{text}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_names_need_not_be_unicode() {
        use std::os::unix::ffi::OsStrExt as _;
        let text = OsStr::from_bytes(b"3:\xFF.aac");
        assert_eq!(split_id(text), Some((3, OsStr::from_bytes(b"\xFF.aac"))));
    }
}
