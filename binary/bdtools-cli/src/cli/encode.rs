//! The arguments of `bdtools encode`: those of `merge` and how to encode tracks.

use clap::{ArgMatches, Args, Command, FromArgMatches};

use super::merge::{MergeArgs, TrackFlag, flag};

const ENCODING: &str =
    "Encoding of a track of the next input (TID from 'identify', -1 for all tracks)";

#[derive(Debug, Args)]
pub struct EncodeArgs {
    #[command(flatten)]
    pub merge: MergeArgs,

    /// The number of threads of each encoder and decoder [default: chosen by the codec]
    #[arg(long, value_name = "N")]
    pub threads: Option<String>,

    #[command(flatten)]
    pub track: EncodeTrackArgs,
}

/// The options for tracks that `merge` does not have.
#[rustfmt::skip]
pub const ENCODE_FLAGS: [TrackFlag; 9] = [
    flag("video-codec", "TID:ENCODER|copy", "Encode the video, for example with libx264, libx265 or libsvtav1"),
    flag("audio-codec", "TID:ENCODER|copy", "Encode the audio, for example with flac, libopus or aac"),
    flag("codec-option", "TID:KEY=VALUE", "Set an option of the encoder"),
    flag("crf", "TID:N", "The same as --codec-option TID:crf=N"),
    flag("preset", "TID:NAME", "The same as --codec-option TID:preset=NAME"),
    flag("bitrate", "TID:N[k|M]", "The bit rate to encode with"),
    flag("pix-fmt", "TID:NAME", "The pixel format to encode [default: the one of the source]"),
    flag("video-filter", "TID:GRAPH", "Send the pictures through an FFmpeg filter graph, such as scale=1280:-2"),
    flag("audio-filter", "TID:GRAPH", "Send the samples through an FFmpeg filter graph, such as aresample=48000"),
];

/// Adds [`ENCODE_FLAGS`]. The values are read from the matches.
#[derive(Debug)]
pub struct EncodeTrackArgs;

impl Args for EncodeTrackArgs {
    fn augment_args(command: Command) -> Command {
        command.args(ENCODE_FLAGS.iter().map(|flag| flag.arg(ENCODING)))
    }

    fn augment_args_for_update(command: Command) -> Command {
        Self::augment_args(command)
    }
}

impl FromArgMatches for EncodeTrackArgs {
    fn from_arg_matches(_: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self)
    }

    fn update_from_arg_matches(&mut self, _: &ArgMatches) -> Result<(), clap::Error> {
        Ok(())
    }
}
