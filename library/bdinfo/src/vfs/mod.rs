//! Access to the files of a disc, whatever holds them.
//!
//! Everything above this module reads a disc through [`DiscFs`]. Its paths are
//! slices of component names that start at the disc root, the directory that
//! holds `BDMV`. The backends are [`FolderFs`] for an extracted disc or a mounted
//! one, [`IsoFs`] for an image and [`MemFs`] for tests.

use std::io::{self, Read, Seek};
use std::path::Path;

use crate::error::ScanError;

mod folder;
mod mem;
mod udf;
mod volume_label;

pub use folder::FolderFs;
pub use mem::MemFs;
pub use udf::{IsoFs, IsoReader};

/// A seekable byte stream.
pub trait ReadSeek: Read + Seek {}

impl<T: Read + Seek> ReadSeek for T {}

/// One item of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as stored on the disc.
    pub name: String,
    /// Whether it is a directory.
    pub is_dir: bool,
    /// Size of a file in bytes; 0 for a directory.
    pub size: u64,
}

/// A read-only file tree rooted at the disc root.
///
/// Path components match names without regard to ASCII case. When a directory
/// holds several names that differ only in case, the exact spelling wins.
pub trait DiscFs: Send + Sync + std::fmt::Debug {
    /// The name of the disc: the directory name of a folder, the volume label of
    /// an image.
    fn volume_label(&self) -> String;

    /// Lists a directory in the order its medium stores it, which for a folder is
    /// arbitrary. A directory that does not exist lists as empty.
    fn list(&self, dir: &[&str]) -> io::Result<Vec<Entry>>;

    /// Lists the names of the directories in a directory, like
    /// [`list`](Self::list). The files in it are not examined, so unreadable ones
    /// are not reported.
    fn list_dirs(&self, dir: &[&str]) -> io::Result<Vec<String>> {
        let entries = self.list(dir)?.into_iter();
        Ok(entries
            .filter(|entry| entry.is_dir)
            .map(|entry| entry.name)
            .collect())
    }

    /// Finds the files called `name` in a directory and all directories below it,
    /// in the order of the listings, and returns their paths from the disc root.
    /// Only a failure to list `dir` itself is an error.
    fn find_files(&self, dir: &[&str], name: &str) -> io::Result<Vec<Vec<String>>> {
        let mut found = Vec::new();
        for entry in self.list(dir)? {
            let path = [dir, &[entry.name.as_str()]].concat();
            if entry.is_dir {
                found.extend(self.find_files(&path, name)?);
            } else if entry.name.eq_ignore_ascii_case(name) {
                found.push(path.into_iter().map(str::to_owned).collect());
            }
        }
        Ok(found)
    }

    /// Opens a file with a cursor of its own. A file that does not exist is an
    /// error of kind [`io::ErrorKind::NotFound`].
    fn open(&self, path: &[&str]) -> io::Result<Box<dyn ReadSeek + Send>>;

    /// Hands over the failures that did not stop a listing or a read since the
    /// last call.
    fn take_errors(&self) -> Vec<ScanError>;
}

/// Whether `path` is a file with the extension `iso`.
#[must_use]
pub fn is_iso_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("iso"))
}

/// A directory with a fixed role on a Blu-ray disc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BdmvDir {
    /// `BDMV`, which holds all the others but `SNP`.
    Bdmv,
    /// `BDMV/BACKUP`, copies of the index, playlists and clip information.
    Backup,
    /// `BDMV/PLAYLIST`.
    Playlist,
    /// `BDMV/CLIPINF`.
    ClipInf,
    /// `BDMV/STREAM`.
    Stream,
    /// `BDMV/STREAM/SSIF`, the interleaved files of 3D discs.
    Ssif,
    /// `BDMV/META`.
    Meta,
    /// `BDMV/BDJO`, the BD-Java objects.
    BdJo,
    /// `SNP`, content for the PSP.
    Snp,
}

impl BdmvDir {
    /// The directory called `name`, compared without regard to ASCII case.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        const NAMES: [(&str, BdmvDir); 9] = [
            ("BDMV", BdmvDir::Bdmv),
            ("BACKUP", BdmvDir::Backup),
            ("PLAYLIST", BdmvDir::Playlist),
            ("CLIPINF", BdmvDir::ClipInf),
            ("STREAM", BdmvDir::Stream),
            ("SSIF", BdmvDir::Ssif),
            ("META", BdmvDir::Meta),
            ("BDJO", BdmvDir::BdJo),
            ("SNP", BdmvDir::Snp),
        ];
        lookup(&NAMES, name)
    }
}

/// The kind of a file, told by its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BdFileKind {
    /// `*.mpls`.
    Playlist,
    /// `*.m2ts`, or `*.fmts` as some UHD discs name the same format.
    Stream,
    /// `*.clpi`.
    ClipInfo,
    /// `*.ssif`.
    Interleaved,
}

impl BdFileKind {
    /// The kind of the file called `name`, compared without regard to ASCII case.
    #[must_use]
    pub fn from_filename(name: &str) -> Option<Self> {
        const EXTENSIONS: [(&str, BdFileKind); 5] = [
            ("mpls", BdFileKind::Playlist),
            ("m2ts", BdFileKind::Stream),
            ("fmts", BdFileKind::Stream),
            ("clpi", BdFileKind::ClipInfo),
            ("ssif", BdFileKind::Interleaved),
        ];
        lookup(&EXTENSIONS, name.rsplit_once('.')?.1)
    }
}

fn lookup<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
    table
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|&(_, value)| value)
}

/// Picks the item called `wanted`, else the first one whose name differs from it
/// only in ASCII case.
pub(crate) fn find_named<T>(
    items: impl Iterator<Item = T> + Clone,
    name: impl Fn(&T) -> &str,
    wanted: &str,
) -> Option<T> {
    items.clone().find(|item| name(item) == wanted).or_else(|| {
        items
            .clone()
            .find(|item| name(item).eq_ignore_ascii_case(wanted))
    })
}

pub(crate) fn not_found(path: &[&str]) -> io::Error {
    let message = format!("{} is not on the disc", path.join("/"));
    io::Error::new(io::ErrorKind::NotFound, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_are_known_in_any_case() {
        assert_eq!(BdmvDir::from_name("BDMV"), Some(BdmvDir::Bdmv));
        assert_eq!(BdmvDir::from_name("bdmv"), Some(BdmvDir::Bdmv));
        assert_eq!(BdmvDir::from_name("BACKUP"), Some(BdmvDir::Backup));
        assert_eq!(BdmvDir::from_name("backup"), Some(BdmvDir::Backup));
        assert_eq!(BdmvDir::from_name("PlayList"), Some(BdmvDir::Playlist));
        assert_eq!(BdmvDir::from_name("clipinf"), Some(BdmvDir::ClipInf));
        assert_eq!(BdmvDir::from_name("STREAM"), Some(BdmvDir::Stream));
        assert_eq!(BdmvDir::from_name("ssif"), Some(BdmvDir::Ssif));
        assert_eq!(BdmvDir::from_name("META"), Some(BdmvDir::Meta));
        assert_eq!(BdmvDir::from_name("bdjo"), Some(BdmvDir::BdJo));
        assert_eq!(BdmvDir::from_name("SNP"), Some(BdmvDir::Snp));
        assert_eq!(BdmvDir::from_name("CERTIFICATE"), None);
        assert_eq!(BdmvDir::from_name(""), None);
    }

    #[test]
    fn file_kinds_are_known_in_any_case() {
        let kind = BdFileKind::from_filename;
        assert_eq!(kind("00000.mpls"), Some(BdFileKind::Playlist));
        assert_eq!(kind("00000.MPLS"), Some(BdFileKind::Playlist));
        assert_eq!(kind("00001.m2ts"), Some(BdFileKind::Stream));
        assert_eq!(kind("00001.fmts"), Some(BdFileKind::Stream));
        assert_eq!(kind("00001.FMTS"), Some(BdFileKind::Stream));
        assert_eq!(kind("00001.CLPI"), Some(BdFileKind::ClipInfo));
        assert_eq!(kind("00002.ssif"), Some(BdFileKind::Interleaved));
        assert_eq!(kind("a.b.m2ts"), Some(BdFileKind::Stream));
        assert_eq!(kind("index.bdmv"), None);
        assert_eq!(kind("README"), None);
        assert_eq!(kind(""), None);
    }

    #[test]
    fn iso_paths_are_files_with_the_extension() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        assert!(is_iso_path(&fixtures.join("BigBuckBunny.iso")));
        assert!(!is_iso_path(&fixtures.join("BigBuckBunny")));
        assert!(!is_iso_path(&fixtures.join("README.md")));
        assert!(!is_iso_path(&fixtures.join("missing.iso")));
    }
}
