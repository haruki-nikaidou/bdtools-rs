//! The arguments of `bdtools list`.

use clap::ValueEnum;

#[derive(Debug, clap::Args)]
pub struct ListArgs {
    /// What to list
    pub topic: Topic,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Topic {
    /// The languages of ISO 639-2 and their codes
    Languages,
    /// The values for the stereo mode of a video track
    StereoModes,
    /// The values for the emphasis of an audio track
    AudioEmphasis,
    /// The kinds of input
    Types,
}
