//! H.264.

use crate::bits::BitBuffer;
use crate::stream::TsVideoStream;

/// What the bytes behind the last start code belong to.
enum State {
    Searching,
    /// The next byte is the one of an access unit delimiter.
    Delimiter,
    /// The next bytes are `profile_idc`, the constraint flags and `level_idc`.
    Profile,
    Constraints {
        profile: &'static str,
    },
    Level {
        profile: &'static str,
        is_constraint_set3: bool,
    },
}

/// Takes the picture type for the tag from the access unit delimiter, and profile
/// and level from the first sequence parameter set.
pub fn scan(stream: &mut TsVideoStream, buffer: &mut BitBuffer, tag: &mut Option<String>) {
    let mut window = 0_u32;
    let mut state = State::Searching;
    for &byte in buffer.content() {
        window = window << 8 | u32::from(byte);
        if window == 0x0000_0109 {
            state = State::Delimiter;
            continue;
        }
        let is_parameter_set = matches!(window, 0x0000_0127 | 0x0000_0167);
        state = match state {
            State::Delimiter => {
                *tag = Some(picture_type(byte).to_owned());
                if stream.base.is_initialized {
                    return;
                }
                State::Searching
            }
            _ if is_parameter_set => State::Profile,
            State::Searching => State::Searching,
            State::Profile => State::Constraints {
                profile: profile_name(byte),
            },
            State::Constraints { profile } => State::Level {
                profile,
                is_constraint_set3: byte & 0x10 != 0,
            },
            State::Level {
                profile,
                is_constraint_set3,
            } => {
                if !stream.base.is_initialized {
                    stream.encoding_profile = Some(if byte == 11 && is_constraint_set3 {
                        format!("{profile} 1b")
                    } else {
                        format!("{profile} {}.{}", byte / 10, byte % 10)
                    });
                    stream.base.is_vbr = true;
                    stream.base.is_initialized = true;
                }
                State::Searching
            }
        };
    }
}

/// Picture type by `primary_pic_type`, the upper three bits of the delimiter.
const fn picture_type(delimiter: u8) -> &'static str {
    match delimiter >> 5 {
        0 | 3 | 5 => "I",
        1 | 4 | 6 => "P",
        _ => "B",
    }
}

const fn profile_name(profile_idc: u8) -> &'static str {
    match profile_idc {
        66 => "Baseline Profile",
        77 => "Main Profile",
        88 => "Extended Profile",
        100 => "High Profile",
        110 => "High 10 Profile",
        122 => "High 4:2:2 Profile",
        144 | 244 => "High 4:4:4 Profile",
        _ => "Unknown Profile",
    }
}

#[cfg(test)]
mod tests;
