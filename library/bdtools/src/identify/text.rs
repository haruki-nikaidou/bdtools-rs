//! The description as lines of text.

use super::{chapter_count, global_tag_count, kind_name, track_tag_counts};
use crate::source::{ContainerInfo, SourceTrack};

/// The description of an input that could be opened. `listing` is a finished table that follows
/// the line about the container, for inputs that offer a choice instead of tracks.
pub fn render(
    file_name: &str,
    container: &ContainerInfo,
    tracks: &[SourceTrack],
    listing: Option<&str>,
) -> String {
    let mut out = format!("File '{file_name}': container: {}\n", container.format);
    out.push_str(listing.unwrap_or_default());
    for track in tracks {
        let kind = kind_name(track.kind);
        out += &format!("Track ID {}: {kind} ({})\n", track.tid, track.codec_label);
    }
    for (attachment, id) in container.attachments.iter().zip(1..) {
        out += &format!(
            "Attachment ID {id}: type '{}', size {} bytes, file name '{}'\n",
            attachment.mime,
            attachment.data.len(),
            attachment.name
        );
    }
    let chapters = chapter_count(container);
    if chapters > 0 {
        out += &format!("Chapters: {chapters} entries\n");
    }
    let global_tags = global_tag_count(container);
    if global_tags > 0 {
        out += &format!("Global tags: {global_tags} entries\n");
    }
    for (tid, count) in track_tag_counts(container) {
        out += &format!("Tags for track ID {tid}: {count} entries\n");
    }
    out
}

/// The line about an input that no reader knows.
pub fn unrecognized(file_name: &str) -> String {
    format!("File '{file_name}' has unknown type.\n")
}
