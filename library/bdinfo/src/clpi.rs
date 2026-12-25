//! Clip information (`*.clpi`) parser.
//!
//! A clip information file describes one `*.m2ts` file. Only its `ProgramInfo`
//! block is read: the elementary streams with their coding info. A pressed disc
//! has one program sequence per clip, a recorder may write several.
//!
//! The fields stay undecoded; [`stream::coded_stream`] turns an entry into a
//! stream.

use crate::bytes::{ascii, byte, u16_be, u32_off};
use crate::error::BdError;
use crate::stream::{self, StreamKind};

/// A parsed clip information file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipInfo {
    /// File name in upper case, `00000.CLPI`.
    pub name: String,
    /// The four digits behind the `HDMV` type indicator.
    pub version: [u8; 4],
    /// The entries of all program sequences in file order.
    ///
    /// Nothing is merged: a PID may occur more than once, and entries whose
    /// [`coded_kind`](crate::stream::coded_kind) is unknown are included. For a
    /// map by PID the last entry that `coded_stream` accepts wins.
    pub streams: Vec<ClipStream>,
}

/// One elementary stream of a clip. A field the kind of stream does not have is
/// zero or `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipStream {
    /// Packet identifier.
    pub pid: u16,
    /// The `stream_coding_type`.
    pub coding_type: u8,
    /// Video format or channel layout.
    pub format: u8,
    /// Frame rate or sampling frequency.
    pub rate: u8,
    /// Display aspect ratio of a video stream.
    pub aspect: u8,
    /// ISO 639-2 code; `None` for video and unknown types.
    pub language: Option<String>,
}

/// Parses the clip information file `name` with the content `data`.
///
/// # Errors
///
/// [`BdError::UnknownFileType`] when the type indicator is not `HDMV` with
/// version 0100, 0200, 0240 or 0300; [`BdError::UnexpectedEof`] when the program
/// info block or one of its fields is cut off.
pub fn parse(name: &str, data: &[u8]) -> Result<ClipInfo, BdError> {
    let file_type = ascii(data, 0, 8)?;
    let version = match file_type.as_str() {
        "HDMV0100" => *b"0100",
        "HDMV0200" => *b"0200",
        "HDMV0240" => *b"0240",
        "HDMV0300" => *b"0300",
        _ => return Err(BdError::UnknownFileType(file_type)),
    };

    let block_offset = u32_off(data, 12)?;
    let block_length = u32_off(data, block_offset)?;
    let block_start = block_offset.saturating_add(4);
    let program_info = data
        .get(block_start..block_start.saturating_add(block_length))
        .ok_or(BdError::UnexpectedEof)?;

    Ok(ClipInfo {
        name: name.to_ascii_uppercase(),
        version,
        streams: program_streams(program_info)?,
    })
}

/// Reads the streams of every program sequence. The block starts with a reserved
/// byte and the number of sequences; each sequence has an 8-byte header with its
/// stream count at 6.
fn program_streams(program_info: &[u8]) -> Result<Vec<ClipStream>, BdError> {
    let mut streams = Vec::new();
    let mut position = 2;
    for _ in 0..byte(program_info, 1)? {
        let stream_count = byte(program_info, position + 6)?;
        position += 8;
        for _ in 0..stream_count {
            streams.push(clip_stream(program_info, position)?);
            // PID, then the coding info behind its length byte.
            position += 3 + usize::from(byte(program_info, position + 2)?);
        }
    }
    Ok(streams)
}

/// Reads the entry at `position`: PID, coding info length, coding type and the
/// coding info itself. The declared length only locates the next entry.
fn clip_stream(program_info: &[u8], position: usize) -> Result<ClipStream, BdError> {
    let pid = u16_be(program_info, position)?;
    let coding_type = byte(program_info, position + 3)?;
    let info = CodingInfo::read(program_info, position + 4, coding_type)?;
    let aspect = match stream::coded_kind(coding_type) {
        StreamKind::Video => byte(program_info, position + 5)? >> 4,
        _ => 0,
    };
    Ok(ClipStream {
        pid,
        coding_type,
        format: info.format,
        rate: info.rate,
        aspect,
        language: info.language,
    })
}

/// The coding info fields that clip information and playlists have in common.
#[derive(Debug, Default)]
pub(crate) struct CodingInfo {
    pub format: u8,
    pub rate: u8,
    pub char_code: u8,
    pub language: Option<String>,
}

impl CodingInfo {
    /// Reads the fields behind the coding type byte. For a type of unknown kind
    /// nothing is read, so such an entry may be cut off here.
    pub(crate) fn read(data: &[u8], offset: usize, coding_type: u8) -> Result<Self, BdError> {
        let kind = stream::coded_kind(coding_type);
        let mut info = Self::default();
        match kind {
            StreamKind::Unknown => {}
            StreamKind::Video | StreamKind::Audio => {
                let attributes = byte(data, offset)?;
                info.format = attributes >> 4;
                info.rate = attributes & 0x0F;
            }
            StreamKind::Graphics => info.language = Some(ascii(data, offset, 3)?),
            StreamKind::Text => info.char_code = byte(data, offset)?,
        }
        if matches!(kind, StreamKind::Audio | StreamKind::Text) {
            info.language = Some(ascii(data, offset.saturating_add(1), 3)?);
        }
        Ok(info)
    }
}

#[cfg(test)]
pub(crate) mod clips;
#[cfg(test)]
mod tests;
