//! The playlist parser.
//!
//! What the BDInfo report depends on is read strictly: play items, their stream
//! number tables and the chapter marks. A cut-off field there fails the file,
//! because the report then names it as damaged. Everything else, above all the
//! sub-paths, is read as far as it goes and never fails the file.
//!
//! Offsets come from the file, so they are added with saturation; a position past
//! the end fails at the next read.

use super::{
    ClipCodec, ClipRef, Mark, PlayItem, Playlist, StnStream, StnTable, SubPath, SubPlayItem,
};
use crate::bytes::{ascii, byte, read_u8, read_u16_be, u16_be, u32_be, u32_off};
use crate::clpi::CodingInfo;
use crate::error::BdError;

/// The `mark_type` of a chapter.
const CHAPTER_MARK: u8 = 1;

/// Parses the playlist file `name` with the content `data`.
///
/// # Errors
///
/// [`BdError::UnknownFileType`] when the type indicator is not `MPLS` with
/// version 0100, 0200, 0240 or 0300; [`BdError::UnexpectedEof`] when a play item,
/// its stream number table or a chapter mark is cut off.
pub fn parse(name: &str, data: &[u8]) -> Result<Playlist, BdError> {
    let file_type = ascii(data, 0, 8)?;
    let version = match file_type.as_str() {
        "MPLS0100" => *b"0100",
        "MPLS0200" => *b"0200",
        "MPLS0240" => *b"0240",
        "MPLS0300" => *b"0300",
        _ => return Err(BdError::UnknownFileType(file_type)),
    };
    let playlist_offset = u32_off(data, 8)?;
    let marks_offset = u32_off(data, 12)?;
    let mvc_base_view_r = byte(data, 0x38)? & 0x10 != 0;

    // Length (4), reserved (2), play item count (2), sub-path count (2).
    let item_count = u16_be(data, playlist_offset.saturating_add(6))?;
    let mut position = playlist_offset.saturating_add(10);
    let mut items = Vec::new();
    for _ in 0..item_count {
        items.push(play_item(data, position)?);
        // The item's length alone locates the next one, however far its stream
        // number table reached.
        let length = usize::from(u16_be(data, position)?);
        position = position.saturating_add(2).saturating_add(length);
    }
    let sub_path_count = read_u16_be(data, playlist_offset.saturating_add(8)).unwrap_or(0);

    Ok(Playlist {
        name: name.to_ascii_uppercase(),
        version,
        items,
        sub_paths: sub_paths(data, position, sub_path_count),
        marks: marks(data, marks_offset)?,
        mvc_base_view_r,
    })
}

/// Reads the play item whose length field is at `start`.
fn play_item(data: &[u8], start: usize) -> Result<PlayItem, BdError> {
    let clip = clip_ref(data, start.saturating_add(2))?;
    let flags = byte(data, start.saturating_add(12))?;
    let is_multi_angle = flags & 0x10 != 0;
    let stc_id = byte(data, start.saturating_add(13))?;
    let in_time = ticks(data, start.saturating_add(14))?;
    let out_time = ticks(data, start.saturating_add(18))?;

    // User operation mask, random access flag and still time end at 34.
    let mut position = start.saturating_add(34);
    let mut angles = Vec::new();
    if is_multi_angle {
        let angle_count = byte(data, position)?;
        position = position.saturating_add(2);
        // The count includes the first angle, which is the item's own clip.
        for _ in 1..angle_count {
            angles.push(clip_ref(data, position)?);
            // Clip name (5), codec identifier (4), STC identifier (1).
            position = position.saturating_add(10);
        }
    }

    Ok(PlayItem {
        clip,
        angles,
        is_multi_angle,
        connection_condition: flags & 0x0F,
        stc_id,
        in_time,
        out_time,
        streams: stn_table(data, position)?,
    })
}

/// Reads the stream number table at `start`: length (2), reserved (2), the counts
/// of the entry kinds (8), reserved (4), then the entries.
fn stn_table(data: &[u8], start: usize) -> Result<StnTable, BdError> {
    let count = |kind: usize| byte(data, start.saturating_add(4).saturating_add(kind));
    let video_count = count(0)?;
    let audio_count = count(1)?;
    let pg_count = count(2)?;
    let ig_count = count(3)?;
    let secondary_audio_count = count(4)?;
    let secondary_video_count = count(5)?;
    let pip_pg_count = count(6)?;
    // The eighth count is that of the Dolby Vision entries, which come last.

    let mut position = start.saturating_add(16);
    let video = stn_streams(data, &mut position, video_count)?;
    let audio = stn_streams(data, &mut position, audio_count)?;
    let pg = stn_streams(data, &mut position, pg_count)?;
    for _ in 0..pip_pg_count {
        stn_stream(data, &mut position)?;
    }
    let ig = stn_streams(data, &mut position, ig_count)?;
    let mut secondary_audio = Vec::new();
    for _ in 0..secondary_audio_count {
        secondary_audio.push(stn_stream(data, &mut position)?);
        // The primary audio streams it may be mixed with.
        skip_stream_refs(data, &mut position)?;
    }
    let mut secondary_video = Vec::new();
    for _ in 0..secondary_video_count {
        secondary_video.push(stn_stream(data, &mut position)?);
        // Its secondary audio streams, then its subtitles.
        skip_stream_refs(data, &mut position)?;
        skip_stream_refs(data, &mut position)?;
    }

    Ok(StnTable {
        video,
        audio,
        pg,
        ig,
        secondary_audio,
        secondary_video,
    })
}

fn stn_streams(data: &[u8], position: &mut usize, count: u8) -> Result<Vec<StnStream>, BdError> {
    (0..count).map(|_| stn_stream(data, position)).collect()
}

/// Reads the entry at `position` and moves `position` behind it. An entry has two
/// blocks, each behind its length byte: where the stream is, and how it is coded.
fn stn_stream(data: &[u8], position: &mut usize) -> Result<StnStream, BdError> {
    let entry = position.saturating_add(1);
    let entry_length = usize::from(byte(data, *position)?);
    let id = |offset: usize| byte(data, entry.saturating_add(offset));
    let pid_at = |offset: usize| u16_be(data, entry.saturating_add(offset));
    // The identifiers lie in front of the PID: they are cut off only if it is.
    let (sub_path_id, sub_clip_id, pid) = match byte(data, entry)? {
        1 => (None, None, pid_at(1)?),
        2 => (Some(id(1)?), Some(id(2)?), pid_at(3)?),
        3 | 4 => (Some(id(1)?), None, pid_at(2)?),
        _ => (None, None, 0),
    };

    let attributes = entry.saturating_add(entry_length);
    let attributes_length = usize::from(byte(data, attributes)?);
    let coding_type = byte(data, attributes.saturating_add(1))?;
    let info = CodingInfo::read(data, attributes.saturating_add(2), coding_type)?;
    *position = attributes
        .saturating_add(1)
        .saturating_add(attributes_length);

    Ok(StnStream {
        pid,
        sub_path_id,
        sub_clip_id,
        coding_type,
        format: info.format,
        rate: info.rate,
        char_code: info.char_code,
        language: info.language,
    })
}

/// Moves `position` behind a list of stream references: count (1), reserved (1),
/// one byte per reference, padded to an even number.
fn skip_stream_refs(data: &[u8], position: &mut usize) -> Result<(), BdError> {
    let count = usize::from(byte(data, *position)?);
    *position = position
        .saturating_add(2)
        .saturating_add(count.next_multiple_of(2));
    Ok(())
}

/// Reads the mark table at `start`: length (4), count (2), then 14 bytes per
/// mark. Of a mark that is not a chapter only the type must be present.
fn marks(data: &[u8], start: usize) -> Result<Vec<Mark>, BdError> {
    let count = u16_be(data, start.saturating_add(4))?;
    let mut position = start.saturating_add(6);
    let mut marks = Vec::new();
    for _ in 0..count {
        let kind = byte(data, position.saturating_add(1))?;
        let play_item = u16_be(data, position.saturating_add(2));
        let time = ticks(data, position.saturating_add(4));
        let (play_item, time) = match kind {
            CHAPTER_MARK => (play_item?, time?),
            _ => (play_item.unwrap_or(0), time.unwrap_or(0)),
        };
        marks.push(Mark {
            kind,
            play_item,
            time,
            entry_es_pid: read_u16_be(data, position.saturating_add(8)).unwrap_or(0),
            duration: ticks(data, position.saturating_add(10)).unwrap_or(0),
        });
        position = position.saturating_add(14);
    }
    Ok(marks)
}

/// Reads up to `count` sub-paths from `position` on, stopping at one that is
/// damaged: behind it nothing can be located, and an index into the list must
/// stay valid.
fn sub_paths(data: &[u8], mut position: usize, count: u16) -> Vec<SubPath> {
    let mut paths = Vec::new();
    for _ in 0..count {
        let Some(body) = u32_off(data, position)
            .ok()
            .and_then(|length| slice_at(data, position.saturating_add(4), length))
        else {
            break;
        };
        let Some(path) = sub_path(body) else {
            break;
        };
        paths.push(path);
        position = position.saturating_add(4).saturating_add(body.len());
    }
    paths
}

/// Reads a sub-path from what follows its length field: reserved (1), type (1),
/// flags (2), reserved (1), item count (1), then the items.
fn sub_path(body: &[u8]) -> Option<SubPath> {
    let kind = read_u8(body, 1)?;
    let is_repeat = read_u8(body, 3)? & 1 != 0;
    let count = read_u8(body, 5)?;
    let mut position = 6;
    let mut items = Vec::new();
    for _ in 0..count {
        let Some(item_body) = read_u16_be(body, position)
            .and_then(|length| slice_at(body, position + 2, usize::from(length)))
        else {
            break;
        };
        let Ok(item) = sub_play_item(item_body) else {
            break;
        };
        items.push(item);
        position += 2 + item_body.len();
    }
    Some(SubPath {
        kind,
        is_repeat,
        items,
    })
}

/// Reads a sub-path's item from what follows its length field. Flags (4) and the
/// STC identifier (1) follow the clip; further clips may follow the last field.
fn sub_play_item(body: &[u8]) -> Result<SubPlayItem, BdError> {
    Ok(SubPlayItem {
        clip: clip_ref(body, 0)?,
        in_time: ticks(body, 14)?,
        out_time: ticks(body, 18)?,
        sync_play_item: u16_be(body, 22)?,
        sync_start_pts: ticks(body, 24)?,
    })
}

fn slice_at(data: &[u8], start: usize, length: usize) -> Option<&[u8]> {
    data.get(start..start.checked_add(length)?)
}

/// Reads a clip name (5) and the codec identifier (4) behind it.
fn clip_ref(data: &[u8], offset: usize) -> Result<ClipRef, BdError> {
    let stem = ascii(data, offset, 5)?;
    let codec = match ascii(data, offset.saturating_add(5), 4)?.as_str() {
        "FMTS" => ClipCodec::Fmts,
        _ => ClipCodec::M2ts,
    };
    Ok(ClipRef { stem, codec })
}

/// Reads a time in 45 kHz ticks. Bit 31 is not part of it.
fn ticks(data: &[u8], offset: usize) -> Result<u32, BdError> {
    u32_be(data, offset).map(|time| time & 0x7FFF_FFFF)
}
