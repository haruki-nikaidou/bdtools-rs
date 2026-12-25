//! The arguments of `bdtools bdinfo`.

use std::path::PathBuf;

use bdinfo::playlist::order::MAX_SHORT_PLAYLIST_SECONDS;

#[derive(Debug, clap::Args)]
pub struct BdinfoArgs {
    /// BDMV folder or .iso image
    #[arg(value_name = "BD_PATH")]
    pub bd_path: PathBuf,

    /// Report folder (default: BD_PATH; required for .iso)
    #[arg(value_name = "REPORT_DEST")]
    pub report_dest: Option<PathBuf>,

    /// List playlists and exit
    #[arg(short, long)]
    pub list: bool,

    /// Scan only the named playlists
    #[arg(short, long, value_name = "NAME,...", value_delimiter = ',')]
    pub mpls: Vec<String>,

    /// Scan every listed playlist
    #[arg(short, long)]
    pub whole: bool,

    /// Also list short playlists
    #[arg(long)]
    pub show_short_playlists: bool,

    /// Also list looping playlists
    #[arg(long)]
    pub show_looping_playlists: bool,

    /// Short-playlist cutoff (default: 20)
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 20,
        hide_default_value = true,
        value_parser = clap::value_parser!(u32).range(..=i64::from(MAX_SHORT_PLAYLIST_SECONDS))
    )]
    pub short_playlist_seconds: u32,

    /// Discard partially scanned stream data
    #[arg(long)]
    pub drop_partial: bool,

    /// Omit the STREAM DIAGNOSTICS sections
    #[arg(long)]
    pub no_stream_diagnostics: bool,

    /// Omit the QUICK SUMMARY blocks
    #[arg(long)]
    pub no_quick_summary: bool,
}
