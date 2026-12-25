//! The text report of a scanned disc and the words around it.
//!
//! The library only composes strings; printing and saving them is up to the
//! front-end.

pub mod format;

/// Characters that Windows does not allow in file names, path separators
/// included.
const ILLEGAL_IN_FILE_NAMES: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// A number with its noun, such as `1 error` or `2 errors`. `noun` is the
/// singular, and its plural must end in a plain `s`.
#[must_use]
pub fn counted(n: usize, noun: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{plural}")
}

/// The file name under which the report of the disc `label` is saved.
///
/// The label comes from the disc, so characters that could lead out of the
/// chosen directory or that a file system may reject become `_`, on every
/// platform alike.
#[must_use]
pub fn file_name(label: &str) -> String {
    let label = label.replace(
        |c: char| c.is_control() || ILLEGAL_IN_FILE_NAMES.contains(&c),
        "_",
    );
    format!("BDINFO.{label}.txt")
}

#[cfg(test)]
mod tests;
