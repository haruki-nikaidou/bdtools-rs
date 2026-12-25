//! The name of a disc in a drive that Windows mounts without one.
//!
//! A folder is named after its directory, but the root of a drive (`J:\`) has no
//! name. Its label is then read from the drive itself, and the drive letter
//! stands in when that fails.

use std::path::Path;

use super::BdmvDir;

/// The drive whose label a disc at `path` may need: `path` is a drive root or
/// leads from one only through directories of a disc.
pub(super) fn drive_root_probe(path: &Path) -> Option<char> {
    let text = path.to_string_lossy();
    let (letter, rest) = split_drive(&text)?;
    rest.split(['/', '\\'])
        .all(|part| part.is_empty() || BdmvDir::from_name(part).is_some())
        .then_some(letter)
}

/// The label of a disc whose root directory is called `name`. `probed` is what
/// the drive itself said and only counts for a nameless root.
pub(super) fn label_for(name: &str, probed: Option<String>) -> String {
    match split_drive(name) {
        Some((letter, "" | "/" | "\\")) => probed.unwrap_or_else(|| letter.to_string()),
        _ => name.to_owned(),
    }
}

/// Splits `j:rest` into the upper-case drive letter and the rest.
fn split_drive(path: &str) -> Option<(char, &str)> {
    let (drive, rest) = path.split_once(':')?;
    let mut letters = drive.chars();
    let letter = letters.next().filter(char::is_ascii_alphabetic)?;
    letters
        .next()
        .is_none()
        .then_some((letter.to_ascii_uppercase(), rest))
}

/// The label of the disc in drive `letter`, when it can be read.
pub(super) fn real_volume_label(_letter: char) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nameless_root_takes_the_probed_label_or_the_drive_letter() {
        for (root, letter) in [("J:\\", "J"), ("k:/", "K"), ("k:", "K"), ("Z:/", "Z")] {
            assert_eq!(label_for(root, Some("MY_DISC".to_owned())), "MY_DISC");
            assert_eq!(label_for(root, None), letter);
        }
    }

    #[test]
    fn a_real_name_is_kept_whatever_was_probed() {
        for name in ["BigBuckBunny", "", "C:temp", "1:/", "J:\\sub"] {
            assert_eq!(label_for(name, Some("MY_DISC".to_owned())), name);
            assert_eq!(label_for(name, None), name);
        }
    }

    #[test]
    fn every_spelling_of_a_disc_at_a_drive_root_is_probed() {
        let probe = |path| drive_root_probe(Path::new(path));
        assert_eq!(probe("J:\\"), Some('J'));
        assert_eq!(probe("k:/"), Some('K'));
        assert_eq!(probe("k:"), Some('K'));
        assert_eq!(probe("J:\\BDMV"), Some('J'));
        assert_eq!(probe("j:/bdmv/stream/"), Some('J'));
        assert_eq!(probe("J:\\BDMV\\PLAYLIST"), Some('J'));
    }

    #[test]
    fn a_disc_below_a_named_directory_is_not_probed() {
        let probe = |path| drive_root_probe(Path::new(path));
        assert_eq!(probe("J:\\Rips\\Disc\\BDMV"), None);
        assert_eq!(probe("J:\\BigBuckBunny"), None);
        assert_eq!(probe("BigBuckBunny"), None);
        assert_eq!(probe("/media/user/MY_DISC/BDMV"), None);
        assert_eq!(probe(""), None);
        assert_eq!(probe("1:/"), None);
        assert_eq!(probe("Jx"), None);
    }
}
