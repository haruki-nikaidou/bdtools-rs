//! The directories of a disc and access to the files in them.

use std::collections::BTreeMap;
use std::io::{self, Read};

use super::Sink;
use crate::error::{BdError, ScanStage};
use crate::vfs::{BdFileKind, BdmvDir, DiscFs, Entry, ReadSeek};

/// The most bytes read of a metadata file. Real ones are far smaller, but an image
/// can declare a file of any size without storing it.
const MAX_METADATA_BYTES: u64 = 64 << 20;

/// A directory of the disc, known by its names as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Dir {
    path: Vec<String>,
}

impl Dir {
    pub(crate) fn root() -> Self {
        Self::default()
    }

    /// The directory at a path of names separated by `/`.
    #[cfg(test)]
    pub(super) fn at(path: &str) -> Self {
        Self {
            path: path.split('/').map(str::to_owned).collect(),
        }
    }

    /// The name of the directory, empty for the disc root.
    pub(crate) fn name(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }

    /// The path of something in this directory.
    pub(crate) fn path_of<'a>(&'a self, names: &[&'a str]) -> Vec<&'a str> {
        let own = self.path.iter().map(String::as_str);
        own.chain(names.iter().copied()).collect()
    }

    pub(crate) fn directories(&self, fs: &dyn DiscFs) -> io::Result<Vec<Self>> {
        let names = fs.list_dirs(&self.path_of(&[]))?;
        Ok(names
            .into_iter()
            .map(|name| {
                let mut path = self.path.clone();
                path.push(name);
                Self { path }
            })
            .collect())
    }

    /// The first directory in this one that `is_match` accepts by its name.
    pub(crate) fn find_directory(
        &self,
        fs: &dyn DiscFs,
        is_match: impl Fn(&str) -> bool,
    ) -> io::Result<Option<Self>> {
        let mut directories = self.directories(fs)?.into_iter();
        Ok(directories.find(|directory| is_match(directory.name())))
    }

    fn child(&self, fs: &dyn DiscFs, which: BdmvDir) -> io::Result<Option<Self>> {
        self.find_directory(fs, |name| BdmvDir::from_name(name) == Some(which))
    }

    pub(crate) fn files(&self, fs: &dyn DiscFs) -> io::Result<Vec<Entry>> {
        let mut entries = fs.list(&self.path_of(&[]))?;
        entries.retain(|entry| !entry.is_dir);
        Ok(entries)
    }

    pub(crate) fn files_of_kind(
        &self,
        fs: &dyn DiscFs,
        kind: BdFileKind,
    ) -> io::Result<Vec<Entry>> {
        let mut files = self.files(fs)?;
        files.retain(|file| BdFileKind::from_filename(&file.name) == Some(kind));
        Ok(files)
    }

    pub(crate) fn has_file(
        &self,
        fs: &dyn DiscFs,
        is_match: impl Fn(&str) -> bool,
    ) -> Result<bool, BdError> {
        Ok(self.files(fs)?.iter().any(|file| is_match(&file.name)))
    }

    /// The sizes of the files of a kind by their names in upper case.
    #[allow(
        dead_code,
        reason = "called by the playlist scan, which does not exist yet"
    )]
    pub(crate) fn file_sizes(
        &self,
        fs: &dyn DiscFs,
        kind: BdFileKind,
    ) -> Result<BTreeMap<String, u64>, BdError> {
        let files = self.files_of_kind(fs, kind)?.into_iter();
        Ok(files
            .map(|file| (file.name.to_ascii_uppercase(), file.size))
            .collect())
    }

    /// The bytes of all files in this directory and below it: first of those that
    /// are not interleaved, then of the interleaved ones.
    pub(crate) fn total_size(&self, fs: &dyn DiscFs) -> Result<(u64, u64), BdError> {
        let (mut plain, mut interleaved) = (0_u64, 0_u64);
        for file in self.files(fs)? {
            let total = match BdFileKind::from_filename(&file.name) {
                Some(BdFileKind::Interleaved) => &mut interleaved,
                _ => &mut plain,
            };
            *total = total.saturating_add(file.size);
        }
        for directory in self.directories(fs)? {
            let below = directory.total_size(fs)?;
            plain = plain.saturating_add(below.0);
            interleaved = interleaved.saturating_add(below.1);
        }
        Ok((plain, interleaved))
    }

    pub(crate) fn open(&self, fs: &dyn DiscFs, name: &str) -> io::Result<Box<dyn ReadSeek + Send>> {
        fs.open(&self.path_of(&[name]))
    }

    /// Reads a metadata file of this directory.
    pub(crate) fn read(&self, fs: &dyn DiscFs, name: &str) -> Result<Vec<u8>, BdError> {
        read_file(fs, &self.path_of(&[name]))
    }

    /// The files called `name` in this directory and below it.
    pub(crate) fn find_files(&self, fs: &dyn DiscFs, name: &str) -> io::Result<Vec<Vec<String>>> {
        fs.find_files(&self.path_of(&[]), name)
    }
}

/// Reads a metadata file. One larger than 64 MiB is an error.
pub(crate) fn read_file(fs: &dyn DiscFs, path: &[&str]) -> Result<Vec<u8>, BdError> {
    let name = path.last().copied().unwrap_or_default();
    read_capped(fs.open(path)?, name, MAX_METADATA_BYTES)
}

fn read_capped(reader: impl Read, name: &str, limit: u64) -> Result<Vec<u8>, BdError> {
    let mut data = Vec::new();
    // One byte more tells a file of exactly the limit from a larger one.
    reader.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(BdError::MetadataTooLarge {
            file: name.to_owned(),
            limit,
        });
    }
    Ok(data)
}

/// The directories a disc is made of.
#[allow(dead_code, reason = "read by the playlist scan, which does not exist yet")]
#[derive(Debug)]
pub(crate) struct Layout {
    pub(crate) bdmv: Dir,
    pub(crate) clipinf: Dir,
    pub(crate) playlist: Dir,
    pub(crate) stream: Option<Dir>,
    pub(crate) ssif: Option<Dir>,
    pub(crate) meta: Option<Dir>,
    pub(crate) bdjo: Option<Dir>,
    pub(crate) snp: Option<Dir>,
}

impl Layout {
    /// Finds the directories. Fails with [`BdError::StructureNotFound`] when
    /// `BDMV`, or `CLIPINF` or `PLAYLIST` in it, is missing.
    pub(crate) fn resolve(fs: &dyn DiscFs) -> Result<Self, BdError> {
        let root = Dir::root();
        let bdmv = root
            .child(fs, BdmvDir::Bdmv)?
            .ok_or(BdError::StructureNotFound)?;
        let clipinf = bdmv.child(fs, BdmvDir::ClipInf)?;
        let playlist = bdmv.child(fs, BdmvDir::Playlist)?;
        let stream = bdmv.child(fs, BdmvDir::Stream)?;
        let ssif = match &stream {
            Some(stream) => stream.child(fs, BdmvDir::Ssif)?,
            None => None,
        };
        let meta = bdmv.child(fs, BdmvDir::Meta)?;
        let bdjo = bdmv.child(fs, BdmvDir::BdJo)?;
        let snp = root.child(fs, BdmvDir::Snp)?;
        // Checked last, because a directory that cannot be listed is an error of
        // its own.
        Ok(Self {
            bdmv,
            clipinf: clipinf.ok_or(BdError::StructureNotFound)?,
            playlist: playlist.ok_or(BdError::StructureNotFound)?,
            stream,
            ssif,
            meta,
            bdjo,
            snp,
        })
    }
}

/// The files of one directory of `BDMV/BACKUP`.
#[derive(Debug, Default)]
pub(crate) struct BackupFiles {
    dir: Dir,
    /// Names as stored by the names in upper case.
    names: BTreeMap<String, String>,
}

impl BackupFiles {
    fn list(fs: &dyn DiscFs, dir: Dir) -> io::Result<Self> {
        let files = dir.files(fs)?.into_iter();
        let names = files
            .map(|file| (file.name.to_ascii_uppercase(), file.name))
            .collect();
        Ok(Self { dir, names })
    }

    fn list_child(fs: &dyn DiscFs, backup: &Dir, which: BdmvDir) -> io::Result<Self> {
        match backup.child(fs, which)? {
            Some(dir) => Self::list(fs, dir),
            None => Ok(Self::default()),
        }
    }

    /// Reads the copy of the file `name` and hands its stored name and its data to
    /// `parse`. `None` when there is no copy.
    pub(crate) fn recover<T>(
        &self,
        fs: &dyn DiscFs,
        name: &str,
        parse: impl FnOnce(&str, &[u8]) -> Result<T, BdError>,
    ) -> Option<Result<T, BdError>> {
        let stored = self.names.get(&name.to_ascii_uppercase())?;
        let data = self.dir.read(fs, stored);
        Some(data.and_then(|data| parse(stored, &data)))
    }
}

/// The copies in `BDMV/BACKUP` that stand in for unusable files.
#[derive(Debug, Default)]
pub(crate) struct Backups {
    /// The files of `BACKUP` itself, among them `index.bdmv`.
    pub(crate) index: BackupFiles,
    #[allow(
        dead_code,
        reason = "read by the playlist scan, which does not exist yet"
    )]
    pub(crate) playlist: BackupFiles,
    #[allow(
        dead_code,
        reason = "read by the playlist scan, which does not exist yet"
    )]
    pub(crate) clipinf: BackupFiles,
}

impl Backups {
    /// Lists the copies. A strict scan makes no use of them and gets none.
    pub(crate) fn find(fs: &dyn DiscFs, bdmv: &Dir, sink: &mut Sink<'_>) -> Self {
        if !sink.is_resilient() {
            return Self::default();
        }
        Self::list(fs, bdmv).unwrap_or_else(|error| {
            sink.record(ScanStage::Discovery, "BACKUP", BdError::Io(error));
            Self::default()
        })
    }

    fn list(fs: &dyn DiscFs, bdmv: &Dir) -> io::Result<Self> {
        let Some(backup) = bdmv.child(fs, BdmvDir::Backup)? else {
            return Ok(Self::default());
        };
        Ok(Self {
            index: BackupFiles::list(fs, backup.clone())?,
            playlist: BackupFiles::list_child(fs, &backup, BdmvDir::Playlist)?,
            clipinf: BackupFiles::list_child(fs, &backup, BdmvDir::ClipInf)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{FailingFs, disc_with};
    use super::*;
    use crate::vfs::MemFs;

    #[test]
    fn a_disc_needs_bdmv_with_clipinf_and_playlist() {
        let resolve = |dirs: &[&[&str]]| {
            let mut disc = MemFs::new("DISC");
            for dir in dirs {
                disc.add_dir(dir);
            }
            Layout::resolve(&disc).map_err(|error| error.to_string())
        };
        let missing = "unable to locate BD structure";
        assert_eq!(resolve(&[&["random"]]).unwrap_err(), missing);
        assert_eq!(resolve(&[&["BDMV", "PLAYLIST"]]).unwrap_err(), missing);
        assert_eq!(resolve(&[&["BDMV", "CLIPINF"]]).unwrap_err(), missing);
        let layout = resolve(&[&["bdmv", "PlayList"], &["bdmv", "clipinf"]]).unwrap();
        assert_eq!(layout.playlist.path, ["bdmv", "PlayList"]);
        assert_eq!(layout.clipinf.name(), "clipinf");
        assert_eq!(layout.stream, None);
    }

    #[test]
    fn interleaved_files_are_counted_apart_in_any_case() {
        let mut disc = MemFs::new("DISC");
        disc.add_file(&["SSIF"], "00000.SSIF", [0; 10]);
        disc.add_file(&["SSIF"], "00001.ssif", [0; 20]);
        disc.add_file(&["SSIF"], "00000.m2ts", [0; 5]);
        assert_eq!(Dir::root().total_size(&disc).unwrap(), (5, 30));
    }

    #[test]
    fn file_sizes_are_keyed_by_upper_case_names_of_the_kind() {
        let mut disc = MemFs::new("DISC");
        disc.add_file(&[], "00000.m2ts", [0; 3]);
        disc.add_file(&[], "00001.FMTS", [0; 4]);
        disc.add_file(&[], "00000.clpi", [0; 5]);
        let sizes = Dir::root().file_sizes(&disc, BdFileKind::Stream).unwrap();
        let expected = [("00000.M2TS", 3), ("00001.FMTS", 4)];
        assert_eq!(
            sizes,
            expected.map(|(name, size)| (name.to_owned(), size)).into()
        );
    }

    #[test]
    fn metadata_files_are_read_up_to_the_limit() {
        assert_eq!(read_capped(&[7; 8][..], "00000.MPLS", 8).unwrap(), [7; 8]);
        let error = read_capped(&[7; 9][..], "00000.MPLS", 8).unwrap_err();
        assert_eq!(
            error.to_string(),
            "metadata file too large: 00000.MPLS exceeds 8 bytes"
        );
        // A file without end, as an image can declare one.
        let error = read_capped(io::repeat(0), "00000.MPLS", MAX_METADATA_BYTES).unwrap_err();
        assert_eq!(
            error.to_string(),
            "metadata file too large: 00000.MPLS exceeds 67108864 bytes"
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_io_error() {
        let disc = disc_with(&[("unreadable.bin", &[1])]).with_read_fault(&["unreadable.bin"], 0);
        let error = Dir::root().read(&disc, "unreadable.bin").unwrap_err();
        assert_eq!(error.to_string(), "io error: read failed");
        assert!(matches!(
            Dir::root().read(&disc, "gone.bin"),
            Err(BdError::Io(_))
        ));
    }

    /// The names of the copies in the three directories of `BACKUP`.
    fn backup_names(fs: &dyn DiscFs) -> io::Result<[Vec<String>; 3]> {
        let backups = Backups::list(fs, &Dir::at("BDMV"))?;
        Ok([backups.index, backups.playlist, backups.clipinf]
            .map(|files| files.names.into_keys().collect()))
    }

    #[test]
    fn backups_are_listed_by_directory() {
        let disc = disc_with(&[
            ("BDMV/BACKUP/index.bdmv", &[1]),
            ("BDMV/BACKUP/PLAYLIST/00000.mpls", &[1]),
            ("BDMV/BACKUP/CLIPINF/00000.clpi", &[1]),
        ]);
        let expected = ["INDEX.BDMV", "00000.MPLS", "00000.CLPI"].map(|name| vec![name.to_owned()]);
        assert_eq!(backup_names(&disc).unwrap(), expected);
        let partial = disc_with(&[("BDMV/BACKUP/PLAYLIST/00000.mpls", &[1])]);
        assert_eq!(
            backup_names(&partial).unwrap(),
            [vec![], vec!["00000.MPLS".to_owned()], vec![]]
        );
        assert_eq!(
            backup_names(&disc_with(&[])).unwrap(),
            [const { Vec::<String>::new() }; 3]
        );

        let probe = FailingFs::new(disc.clone(), usize::MAX);
        backup_names(&probe).unwrap();
        for step in 0..probe.steps() {
            let failing = FailingFs::new(disc.clone(), step);
            assert!(backup_names(&failing).is_err(), "failure of step {step}");
        }
    }
}
