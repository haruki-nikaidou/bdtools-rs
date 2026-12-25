//! The arguments of `bdtools info`.

use std::path::PathBuf;

use bdtools::info::{Hexdump, InfoOptions, Positions};

#[derive(Debug, clap::Args)]
pub struct InfoArgs {
    /// The Matroska or WebM file
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// Print the whole file, with the children of SeekHead and Cues
    #[arg(short, long)]
    all: bool,

    /// Print Adler-32 checksums of binary values and frames
    #[arg(short, long)]
    checksums: bool,

    /// Go on after the first Cluster
    #[arg(short = 'o', long = "continue")]
    continue_walk: bool,

    /// Print the positions of the elements in hexadecimal
    #[arg(short = 'p', long)]
    hex_positions: bool,

    /// Print the positions of the elements in decimal
    #[arg(short = 'P', long)]
    positions: bool,

    /// Print the tracks and frames instead of the element tree
    #[arg(short, long)]
    summary: bool,

    /// Print the blocks, bytes, duration and bit rate of every track at the end
    #[arg(short, long)]
    track_info: bool,

    /// Print the first 16 bytes of every frame
    #[arg(short = 'x', long)]
    hexdump: bool,

    /// Print all bytes of frames and binary values
    #[arg(short = 'X', long)]
    full_hexdump: bool,

    /// Print the sizes of the elements
    #[arg(short = 'z', long = "size")]
    sizes: bool,
}

impl InfoArgs {
    /// The file and what to print about it. `-p` wins over `-P`, and `-X` over `-x`.
    pub fn into_options(self) -> (PathBuf, InfoOptions) {
        let positions = match (self.hex_positions, self.positions) {
            (true, _) => Positions::Hex,
            (false, true) => Positions::Decimal,
            (false, false) => Positions::None,
        };
        let hexdump = match (self.full_hexdump, self.hexdump) {
            (true, _) => Hexdump::Full,
            (false, true) => Hexdump::Start,
            (false, false) => Hexdump::None,
        };
        let options = InfoOptions {
            all: self.all,
            checksums: self.checksums,
            continue_walk: self.continue_walk,
            positions,
            summary: self.summary,
            track_info: self.track_info,
            hexdump,
            sizes: self.sizes,
        };
        (self.file, options)
    }
}
