//! Extracts attached files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{ParseMode, Source, write_file};
use crate::error::Error;
use crate::matroska::attachments::{data, files, name};
use crate::matroska::schema::ids;

/// Where one attachment goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentOutput {
    /// The place in the Attachments element, from 1.
    pub aid: u64,
    /// The stored name, in the current directory, when missing.
    pub path: Option<PathBuf>,
}

/// Writes the content of the given attachments.
pub fn attachments(src: &Path, outputs: &[AttachmentOutput], mode: ParseMode) -> Result<(), Error> {
    let mut source = Source::open(src, mode)?;
    let attachments = source.load(ids::ATTACHMENTS)?;
    let files: Vec<_> = attachments.iter().flat_map(files).collect();
    let mut seen = HashSet::new();
    let mut paths = Vec::with_capacity(outputs.len());
    let mut contents = Vec::with_capacity(outputs.len());
    for output in outputs {
        let aid = output.aid;
        if !seen.insert(aid) {
            return Err(Error::Invalid(format!(
                "the attachment {aid} is given twice"
            )));
        }
        let file = usize::try_from(aid)
            .ok()
            .and_then(|aid| files.get(aid.checked_sub(1)?))
            .ok_or_else(|| Error::Invalid(format!("there is no attachment with the ID {aid}")))?;
        let path = match &output.path {
            Some(path) => path.clone(),
            None => stored_name(name(file)).ok_or_else(|| {
                Error::Invalid(format!(
                    "the attachment {aid} has no usable file name: give one"
                ))
            })?,
        };
        paths.push(path);
        contents.push(data(file));
    }
    source.check_outputs(&paths)?;
    for (path, content) in paths.iter().zip(contents) {
        write_file(path, content)?;
    }
    Ok(())
}

/// The last component of a stored name, which may come from any system. A file must not choose
/// where it is written.
fn stored_name(name: &str) -> Option<PathBuf> {
    let base = name.rsplit(['/', '\\']).next()?;
    let is_usable = !matches!(base, "" | "." | "..") && !base.contains('\0');
    is_usable.then(|| PathBuf::from(base))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_names_never_leave_the_directory() {
        let cases = [
            ("a.ttf", Some("a.ttf")),
            ("/etc/passwd", Some("passwd")),
            ("..\\..\\x y.jpg", Some("x y.jpg")),
            ("../", None),
            ("a/..", None),
            ("", None),
        ];
        for (name, expected) in cases {
            assert_eq!(stored_name(name), expected.map(PathBuf::from), "{name}");
        }
    }
}
