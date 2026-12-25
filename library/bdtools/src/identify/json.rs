//! The description as JSON, with the key names of mkvmerge's identification schema.

use serde_json::{Map, Value as Json, json};

use super::{chapter_count, global_tag_count, kind_name, track_tag_counts};
use crate::source::{Attachment, ContainerInfo, SourceTrack};

/// The version of mkvmerge's schema that the key names are from.
const FORMAT_VERSION: u32 = 20;

/// The description of an input that could be opened.
pub fn render(
    file_name: &str,
    container: &ContainerInfo,
    tracks: &[SourceTrack],
    warnings: &[String],
) -> Json {
    let attachments = container.attachments.iter().zip(1..);
    let track_tags = track_tag_counts(container).into_iter();
    json!({
        "identification_format_version": FORMAT_VERSION,
        "file_name": file_name,
        "container": {
            "recognized": true,
            "supported": true,
            "type": container.format,
            "properties": properties(&container.properties),
        },
        "tracks": tracks.iter().map(track).collect::<Vec<_>>(),
        "attachments": attachments.map(attachment).collect::<Vec<_>>(),
        "chapters": entry_count(chapter_count(container)),
        "global_tags": entry_count(global_tag_count(container)),
        "track_tags": track_tags
            .map(|(tid, count)| json!({ "track_id": tid, "num_entries": count }))
            .collect::<Vec<_>>(),
        "errors": [],
        "warnings": warnings,
    })
}

/// The description of an input that no reader knows.
pub fn unrecognized(file_name: &str, warnings: &[String]) -> Json {
    json!({
        "identification_format_version": FORMAT_VERSION,
        "file_name": file_name,
        "container": { "recognized": false, "supported": false },
        "errors": [],
        "warnings": warnings,
    })
}

/// The document for an input that could not be read. It has no `container`, because nothing is
/// known about the format.
pub fn failed(file_name: &str, error: &str, warnings: &[String]) -> Json {
    json!({
        "identification_format_version": FORMAT_VERSION,
        "file_name": file_name,
        "errors": [error],
        "warnings": warnings,
    })
}

/// A document as it is printed: indented by two spaces, with a line break at the end.
pub fn to_text(json: &Json) -> String {
    format!("{json:#}\n")
}

fn track(track: &SourceTrack) -> Json {
    let mut json = json!({
        "id": track.tid,
        "type": kind_name(track.kind),
        "codec": track.codec_label,
        "properties": properties(&track.properties),
    });
    if !track.supported {
        json["supported"] = false.into();
    }
    json
}

fn attachment((attachment, id): (&Attachment, u64)) -> Json {
    let properties = match attachment.uid {
        Some(uid) => json!({ "uid": uid }),
        None => json!({}),
    };
    json!({
        "id": id,
        "file_name": attachment.name,
        "content_type": attachment.mime,
        "description": attachment.description.as_deref().unwrap_or_default(),
        "size": attachment.data.len(),
        "properties": properties,
    })
}

fn properties(properties: &[(String, Json)]) -> Map<String, Json> {
    properties.iter().cloned().collect()
}

/// Nothing is an empty list, not a count of 0.
fn entry_count(count: usize) -> Json {
    match count {
        0 => json!([]),
        _ => json!([{ "num_entries": count }]),
    }
}
