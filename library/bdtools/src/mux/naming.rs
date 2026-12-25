//! The names of the files of a split output.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The name of the output file `number`, counted from 1. `%d` and `%0Nd` in the file name of
/// `template` stand for the number and `%c` for the name of the first chapter in the file. Without
/// any of them, the number goes in front of the extension.
pub(super) fn output_path(template: &Path, number: usize, chapter: &str) -> PathBuf {
    let name = template.file_name().unwrap_or_default();
    let replaced = name
        .to_str()
        .and_then(|name| replace(name, number, chapter));
    match replaced {
        Some(name) => template.with_file_name(name),
        None => numbered(template, number),
    }
}

/// Puts `-NNN` in front of the extension.
pub(super) fn numbered(path: &Path, number: usize) -> PathBuf {
    let mut name = OsString::from(path.file_stem().unwrap_or_default());
    name.push(format!("-{number:03}"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

/// Replaces the variables; `None` when there are none.
fn replace(name: &str, number: usize, chapter: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = name;
    let mut found = false;
    while let Some(place) = rest.find('%') {
        out.push_str(&rest[..place]);
        let variable = &rest[place + 1..];
        let digits = variable.bytes().take_while(u8::is_ascii_digit).count();
        // The width is optional and small: a file name has no room for more.
        let width = match &variable[..digits] {
            "" => Some(0),
            width => width.parse().ok().filter(|&width: &usize| width <= 20),
        };
        match (variable[digits..].chars().next(), width) {
            (Some('d'), Some(width)) => {
                out.push_str(&format!("{number:0width$}"));
                rest = &variable[digits + 1..];
                found = true;
            }
            (Some('c'), _) if digits == 0 => {
                out.push_str(&file_name_part(chapter));
                rest = &variable[1..];
                found = true;
            }
            _ => {
                out.push('%');
                rest = variable;
            }
        }
    }
    out.push_str(rest);
    found.then_some(out)
}

/// Replaces what a file name cannot have on some system.
fn file_name_part(text: &str) -> String {
    let is_bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    text.replace(is_bad, "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_replaced_or_the_number_is_added() {
        let name = |template: &str| {
            let path = output_path(Path::new(template), 7, "AC/DC: Live");
            path.to_str().unwrap().to_owned()
        };
        assert_eq!(name("dir/out.mkv"), "dir/out-007.mkv");
        assert_eq!(name("out"), "out-007");
        assert_eq!(name("a.b.mkv"), "a.b-007.mkv");
        assert_eq!(name("%d.mkv"), "7.mkv");
        assert_eq!(name("x %02d of %5d.mkv"), "x 07 of 00007.mkv");
        assert_eq!(name("%c.mkv"), "AC_DC_ Live.mkv");
        assert_eq!(name("%03d %c.mkv"), "007 AC_DC_ Live.mkv");
        // Only the file name has variables, and only these.
        assert_eq!(name("%d/out.mkv"), "%d/out-007.mkv");
        assert_eq!(name("100%.mkv"), "100%-007.mkv");
        assert_eq!(name("50%x%d.mkv"), "50%x7.mkv");
        assert_eq!(name("%99d.mkv"), "%99d-007.mkv");
    }
}
