//! The arguments of `bdtools identify`.

use std::path::PathBuf;

use bdtools::identify::Format;
use bdtools::mux::options::InputSpec;
use clap::ValueEnum;

#[derive(Debug, clap::Args)]
pub struct IdentifyArgs {
    /// The file to describe
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// The form of the output
    #[arg(short = 'F', long, value_name = "FORMAT", default_value = "text")]
    identification_format: FormatArg,

    /// Short for --identification-format json
    #[arg(short = 'J', conflicts_with = "identification_format")]
    json: bool,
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
            ..InputSpec::default()
        };
        (input, format)
    }
}
