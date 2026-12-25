//! The command line as clap types.

pub mod bdinfo;
pub mod encode;
pub mod extract;
pub mod identify;
pub mod info;
pub mod list;
pub mod merge;
pub mod propedit;

use clap::{Parser, Subcommand};
use clap_complete::Shell;

/// The one-line description shown by the help page and the banner.
pub const TAGLINE: &str = "Blu-ray toolkit: BDInfo reports, Matroska tools, FFmpeg encoding";

#[derive(Debug, Parser)]
#[command(
    name = "bdtools",
    bin_name = "bdtools",
    version,
    about = TAGLINE,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Never print the banner
    #[arg(long, global = true)]
    pub no_banner: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Scan a Blu-ray disc and write a BDInfo report
    Bdinfo(bdinfo::BdinfoArgs),
    /// Print a shell completion script to stdout
    Completions {
        /// The shell to generate the script for
        shell: Shell,
    },
    /// Like merge, but encode some of the tracks with FFmpeg
    Encode(Box<encode::EncodeArgs>),
    /// Extract parts of a Matroska file into other files
    Extract(extract::ExtractArgs),
    /// Describe the tracks and other contents of a file
    Identify(identify::IdentifyArgs),
    /// Print the elements of a Matroska file
    Info(info::InfoArgs),
    /// List languages, option values or input types
    List(list::ListArgs),
    /// Mux tracks from one or more files into a Matroska file
    Merge(Box<merge::MergeArgs>),
    /// Edit the headers of a Matroska file in place
    Propedit(Box<propedit::PropeditArgs>),
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory as _, Parser as _};

    use super::Cli;

    #[test]
    fn the_command_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn no_banner_is_accepted_on_both_sides_of_the_subcommand() {
        for args in [
            ["bdtools", "--no-banner", "completions", "bash"],
            ["bdtools", "completions", "bash", "--no-banner"],
        ] {
            assert!(Cli::try_parse_from(args).expect("parse").no_banner);
        }
    }
}
