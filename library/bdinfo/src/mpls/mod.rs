//! Playlist (`*.mpls`) model and parser.
//!
//! A playlist presents clips one after another: each [`PlayItem`] names a clip,
//! the part of it to play and the streams to choose from. Sub-paths run beside
//! the play items, marks are the chapters.
//!
//! The model holds the fields as the disc stores them. Times are ticks of the
//! 45 kHz clock with bit 31 cleared, which is not part of the time. Stream
//! entries stay undecoded; [`stream::coded_stream`](crate::stream::coded_stream)
//! turns one into a stream.

mod parse;

pub use parse::parse;

/// Which kind of file holds a clip's transport stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipCodec {
    /// `*.m2ts`.
    M2ts,
    /// `*.fmts`.
    Fmts,
}

/// A reference to a clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipRef {
    /// File name without extension, `00001`. Always five characters, as stored.
    pub stem: String,
    /// `Fmts` for the codec identifier `FMTS`, `M2ts` for every other one.
    pub codec: ClipCodec,
}

/// A parsed playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playlist {
    /// File name in upper case, `00800.MPLS`.
    pub name: String,
    /// The four digits behind the `MPLS` type indicator.
    pub version: [u8; 4],
    /// The clips in playing order.
    pub items: Vec<PlayItem>,
    /// Paths that run beside the play items. The list ends in front of the first
    /// damaged one.
    pub sub_paths: Vec<SubPath>,
    /// Marks of every kind in file order. `play_item` is not checked and may lie
    /// outside `items`.
    pub marks: Vec<Mark>,
    /// Whether the base view of a 3D title is the right eye's.
    pub mvc_base_view_r: bool,
}

/// One clip of the main path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayItem {
    /// The clip of the first angle.
    pub clip: ClipRef,
    /// The clips of the second and further angles.
    pub angles: Vec<ClipRef>,
    /// Whether the item has an angle table, even if that lists one angle only.
    pub is_multi_angle: bool,
    /// How the item joins the previous one: 1 is not seamless, 5 and 6 are.
    pub connection_condition: u8,
    /// The system time clock sequence of the clip.
    pub stc_id: u8,
    /// Where in the clip the item starts.
    pub in_time: u32,
    /// Where in the clip the item ends. May lie before `in_time` on a damaged
    /// disc.
    pub out_time: u32,
    /// The streams the player may choose from.
    pub streams: StnTable,
}

/// The stream number table of a play item.
///
/// The lists are declared in the order in which the file stores them, and each
/// keeps the file's order. Entries of every coding type are included. The
/// picture-in-picture subtitles and the Dolby Vision entries, for which the table
/// has counts of their own, are not.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StnTable {
    /// Primary video.
    pub video: Vec<StnStream>,
    /// Primary audio.
    pub audio: Vec<StnStream>,
    /// Presentation graphics and text subtitles.
    pub pg: Vec<StnStream>,
    /// Interactive graphics.
    pub ig: Vec<StnStream>,
    /// Audio to be mixed with the primary audio.
    pub secondary_audio: Vec<StnStream>,
    /// Picture-in-picture video.
    pub secondary_video: Vec<StnStream>,
}

/// One entry of a stream number table. A field the kind of stream does not have
/// is zero or `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StnStream {
    /// Packet identifier; zero when the entry is of an undefined type.
    pub pid: u16,
    /// The sub-path that carries the stream; `None` when it is in the play item's
    /// own clip.
    pub sub_path_id: Option<u8>,
    /// The clip within the sub-path's item, for entries that name one.
    pub sub_clip_id: Option<u8>,
    /// The `stream_coding_type`.
    pub coding_type: u8,
    /// Video format or channel layout.
    pub format: u8,
    /// Frame rate or sampling frequency.
    pub rate: u8,
    /// Character code of text subtitles.
    pub char_code: u8,
    /// ISO 639-2 code; `None` for video and unknown types.
    pub language: Option<String>,
}

/// A path that runs beside the play items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubPath {
    /// The `SubPath_type`; 4 is text subtitles.
    pub kind: u8,
    /// Whether the path starts over when it ends.
    pub is_repeat: bool,
    /// The clips in playing order. The list ends in front of the first damaged
    /// one.
    pub items: Vec<SubPlayItem>,
}

/// One clip of a sub-path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubPlayItem {
    /// The clip; of several, the first.
    pub clip: ClipRef,
    /// Where in the clip the item starts.
    pub in_time: u32,
    /// Where in the clip the item ends.
    pub out_time: u32,
    /// Index of the play item with which this one starts.
    pub sync_play_item: u16,
    /// The time in that play item's clip at which this one starts.
    pub sync_start_pts: u32,
}

/// A point in the playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The `mark_type`; 1 is a chapter.
    pub kind: u8,
    /// Index of the play item the mark lies in.
    pub play_item: u16,
    /// The time in that play item's clip.
    pub time: u32,
    /// The stream the mark refers to; `0xFFFF` for none.
    pub entry_es_pid: u16,
    /// Length of the marked part.
    pub duration: u32,
}

/// Turns a playlist name as a user types it into the form of [`Playlist::name`]:
/// upper case, and with `.MPLS` when there is no extension at all.
#[must_use]
pub fn normalize_playlist_name(name: &str) -> String {
    let mut name = name.to_ascii_uppercase();
    if !name.contains('.') {
        name.push_str(".MPLS");
    }
    name
}

#[cfg(test)]
pub(crate) mod playlists;
#[cfg(test)]
mod tests;
