//! A disc in a directory of the host file system.

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::volume_label::{drive_root_probe, label_for, real_volume_label};
use super::{BdmvDir, DiscFs, Entry, ReadSeek, not_found};
use crate::error::{BdError, ScanError, ScanStage};

/// How many directories above the given path are searched for `BDMV`.
const MAX_ANCESTORS: usize = 64;

/// An extracted or mounted disc.
///
/// Symbolic links count as files, whatever they point to.
#[derive(Debug)]
pub struct FolderFs {
    root: PathBuf,
    label: String,
    errors: Mutex<Vec<ScanError>>,
}

impl FolderFs {
    /// Opens the disc that `path` belongs to: the disc root, its `BDMV` directory
    /// or any directory inside that.
    pub fn open(path: &Path) -> Result<Self, BdError> {
        // The raw device is read before anything else, because a damaged disc may
        // no longer answer after a failed read.
        let probed = drive_root_probe(path).and_then(real_volume_label);
        let root = enclosing_disc_root(path).unwrap_or_else(|| path.to_path_buf());
        let bdmv = find_child(&root, "BDMV", true)?.ok_or(BdError::StructureNotFound)?;
        for required in ["CLIPINF", "PLAYLIST"] {
            find_child(&bdmv, required, true)?.ok_or(BdError::StructureNotFound)?;
        }
        Ok(Self {
            label: label_for(&name_of(&root), probed),
            root,
            errors: Mutex::default(),
        })
    }

    fn directory(&self, path: &[&str]) -> io::Result<Option<PathBuf>> {
        let mut directory = self.root.clone();
        for name in path {
            match find_child(&directory, name, true)? {
                Some(child) => directory = child,
                None => return Ok(None),
            }
        }
        Ok(Some(directory))
    }

    /// Lists the items for which `is_wanted`, given whether the item is a
    /// directory, is true.
    fn list_where(&self, dir: &[&str], is_wanted: impl Fn(bool) -> bool) -> io::Result<Vec<Entry>> {
        let Some(directory) = self.directory(dir)? else {
            return Ok(Vec::new());
        };
        let listing = read_listing(&directory)?
            .filter(|item| item.as_ref().map_or(true, |&(_, is_dir)| is_wanted(is_dir)));
        Ok(collect_entries(&directory, listing, |path, error| {
            self.record(path, error);
        }))
    }

    /// Adds the files called `name` in `directory` and below it to `found`. `path`
    /// is where `directory` is on the disc.
    fn find_below(
        &self,
        directory: &Path,
        path: &mut Vec<String>,
        name: &str,
        found: &mut Vec<Vec<String>>,
    ) -> io::Result<()> {
        for item in read_listing(directory)? {
            let (item, is_dir) = match item {
                Ok(found) => found,
                Err(error) => {
                    self.record(directory, error);
                    continue;
                }
            };
            path.push(name_of(&item));
            if is_dir {
                if let Err(error) = self.find_below(&item, path, name, found) {
                    self.record(&item, error);
                }
            } else if name_of(&item).eq_ignore_ascii_case(name) {
                match fs::metadata(&item) {
                    Ok(_) => found.push(path.clone()),
                    Err(error) => self.record(&item, error),
                }
            }
            path.pop();
        }
        Ok(())
    }

    fn record(&self, path: &Path, error: io::Error) {
        self.errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(ScanError {
                file: path.to_string_lossy().into_owned(),
                stage: ScanStage::Discovery,
                reason: BdError::Io(error),
            });
    }
}

impl DiscFs for FolderFs {
    fn volume_label(&self) -> String {
        self.label.clone()
    }

    fn list(&self, dir: &[&str]) -> io::Result<Vec<Entry>> {
        self.list_where(dir, |_| true)
    }

    fn list_dirs(&self, dir: &[&str]) -> io::Result<Vec<String>> {
        let entries = self.list_where(dir, |is_dir| is_dir)?;
        Ok(entries.into_iter().map(|entry| entry.name).collect())
    }

    fn find_files(&self, dir: &[&str], name: &str) -> io::Result<Vec<Vec<String>>> {
        let mut found = Vec::new();
        if let Some(directory) = self.directory(dir)? {
            let mut path = dir.iter().map(|&part| part.to_owned()).collect();
            self.find_below(&directory, &mut path, name, &mut found)?;
        }
        Ok(found)
    }

    fn open(&self, path: &[&str]) -> io::Result<Box<dyn ReadSeek + Send>> {
        let missing = || not_found(path);
        let (name, dir) = path.split_last().ok_or_else(missing)?;
        let directory = self.directory(dir)?.ok_or_else(missing)?;
        let file = find_child(&directory, name, false)?.ok_or_else(missing)?;
        Ok(Box::new(open_sequential(&file)?))
    }

    fn take_errors(&self) -> Vec<ScanError> {
        std::mem::take(&mut *self.errors.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Opens a file for reading from front to back.
#[cfg(windows)]
pub(super) fn open_sequential(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
    File::options()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)
}

/// Opens a file for reading from front to back.
#[cfg(not(windows))]
pub(super) fn open_sequential(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Lists a directory as pairs of a path and whether it is a directory.
fn read_listing(dir: &Path) -> io::Result<impl Iterator<Item = io::Result<(PathBuf, bool)>>> {
    Ok(fs::read_dir(dir)?.map(|entry| {
        let entry = entry?;
        Ok((entry.path(), entry.file_type()?.is_dir()))
    }))
}

/// Turns the `(path, is directory)` pairs of a listing of `dir` into entries. An
/// item that cannot be read is reported to `record` and left out.
fn collect_entries(
    dir: &Path,
    listing: impl Iterator<Item = io::Result<(PathBuf, bool)>>,
    mut record: impl FnMut(&Path, io::Error),
) -> Vec<Entry> {
    let mut entries = Vec::new();
    for item in listing {
        let (path, is_dir) = match item {
            Ok(found) => found,
            Err(error) => {
                record(dir, error);
                continue;
            }
        };
        let size = if is_dir {
            Ok(0)
        } else {
            fs::metadata(&path).map(|metadata| metadata.len())
        };
        match size {
            Ok(size) => entries.push(Entry {
                name: name_of(&path),
                is_dir,
                size,
            }),
            Err(error) => record(&path, error),
        }
    }
    entries
}

/// The root of the disc when `path` is its `BDMV` directory or lies inside it.
///
/// Only a `BDMV` with the directories a disc needs counts, so that an unrelated
/// directory of that name further up does not hide the disc below it.
fn enclosing_disc_root(path: &Path) -> Option<PathBuf> {
    let mut directory = path.to_path_buf();
    for _ in 0..=MAX_ANCESTORS {
        if is_disc_bdmv(&directory) {
            return parent_of(&directory);
        }
        directory = parent_of(&directory)?;
    }
    None
}

fn is_disc_bdmv(path: &Path) -> bool {
    let holds = |name| matches!(find_child(path, name, true), Ok(Some(_)));
    BdmvDir::from_name(&name_of(path)) == Some(BdmvDir::Bdmv)
        && holds("CLIPINF")
        && holds("PLAYLIST")
}

/// The parent directory; `.` for a bare relative name.
fn parent_of(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    if parent.as_os_str().is_empty() {
        Some(PathBuf::from("."))
    } else {
        Some(parent.to_path_buf())
    }
}

/// The last component, or the whole path when it has none, as `/` and `.` do.
fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Finds the directory or file called `name` in `dir`, the exact spelling first.
fn find_child(dir: &Path, name: &str, directory: bool) -> io::Result<Option<PathBuf>> {
    // Names come from playlists too, so one that would leave `dir` is not joined.
    let mut components = Path::new(name).components();
    if matches!(components.next(), Some(Component::Normal(only)) if only == name)
        && components.next().is_none()
    {
        let exact = dir.join(name);
        if fs::symlink_metadata(&exact).is_ok_and(|found| found.is_dir() == directory) {
            return Ok(Some(exact));
        }
    }
    for entry in fs::read_dir(dir)?.flatten() {
        if entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() == directory)
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A directory tree under the system's temporary directory, removed on drop.
    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new(dirs: &[&str], files: &[(&str, &[u8])]) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            let name = format!("bdinfo-folder-{}-{unique}", std::process::id());
            let root = std::env::temp_dir().join(name);
            // A killed run with the same process id may have left one behind.
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            for dir in dirs {
                fs::create_dir_all(root.join(dir)).unwrap();
            }
            for (file, data) in files {
                fs::write(root.join(file), data).unwrap();
            }
            Self { root }
        }

        /// A disc whose directory names are in the wrong case.
        fn disc() -> Self {
            Self::new(
                &["bdmv/PlayList", "bdmv/STREAM/sub", "bdmv/clipinf"],
                &[
                    ("bdmv/NOEXT", b"x"),
                    ("bdmv/PlayList/00000.mpls", b"ABCDEFGH"),
                    ("bdmv/PlayList/00001.MPLS", b"second"),
                    ("bdmv/PlayList/readme.txt", b"note"),
                    ("bdmv/STREAM/00000.m2ts", b"ts0"),
                    ("bdmv/STREAM/notes.txt", b"n"),
                    ("bdmv/STREAM/sub/00001.m2ts", b"ts1"),
                    ("bdmv/clipinf/00000.clpi", b"clip"),
                ],
            )
        }

        fn open(&self, path: &str) -> Result<FolderFs, BdError> {
            FolderFs::open(&self.root.join(path))
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn sorted(disc: &FolderFs, dir: &[&str]) -> Vec<(String, bool, u64)> {
        let mut entries: Vec<_> = disc
            .list(dir)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.name, entry.is_dir, entry.size))
            .collect();
        entries.sort();
        entries
    }

    fn entry(name: &str, is_dir: bool, size: u64) -> (String, bool, u64) {
        (name.to_owned(), is_dir, size)
    }

    #[test]
    fn lists_names_as_stored_through_any_spelling_of_the_path() {
        let tree = TempTree::disc();
        let disc = tree.open("").unwrap();
        assert_eq!(sorted(&disc, &[]), [entry("bdmv", true, 0)]);
        assert_eq!(
            sorted(&disc, &["BDMV"]),
            [
                entry("NOEXT", false, 1),
                entry("PlayList", true, 0),
                entry("STREAM", true, 0),
                entry("clipinf", true, 0),
            ]
        );
        assert_eq!(
            sorted(&disc, &["Bdmv", "PLAYLIST"]),
            [
                entry("00000.mpls", false, 8),
                entry("00001.MPLS", false, 6),
                entry("readme.txt", false, 4),
            ]
        );
        assert_eq!(
            sorted(&disc, &["BDMV", "STREAM", "SUB"]),
            [entry("00001.m2ts", false, 3)]
        );
        assert!(disc.take_errors().is_empty());
    }

    #[test]
    fn a_missing_directory_lists_as_empty() {
        let disc = TempTree::disc();
        let disc = disc.open("").unwrap();
        assert!(disc.list(&["AACS"]).unwrap().is_empty());
        assert!(disc.list(&["BDMV", "NOEXT"]).unwrap().is_empty());
    }

    #[test]
    fn opens_files_in_any_case_for_seekable_reading() {
        let tree = TempTree::disc();
        let disc = tree.open("").unwrap();
        let mut reader = disc.open(&["BDMV", "PLAYLIST", "00000.MPLS"]).unwrap();
        assert_eq!(reader.seek(SeekFrom::Start(4)).unwrap(), 4);
        let mut tail = [0; 4];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"EFGH");
    }

    #[test]
    fn opening_what_is_not_a_file_of_the_disc_fails() {
        let tree = TempTree::disc();
        fs::write(tree.root.join("outside"), b"x").unwrap();
        let disc = tree.open("").unwrap();
        let outside = tree.root.join("outside");
        let paths: [&[&str]; 6] = [
            &[],
            &["BDMV"],
            &["BDMV", "nope"],
            &["nope", "00000.mpls"],
            &["BDMV", "../outside"],
            &["BDMV", outside.to_str().unwrap()],
        ];
        for path in paths {
            let error = disc.open(path).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{path:?}");
        }
    }

    #[test]
    fn a_file_removed_after_opening_the_disc_fails_to_open() {
        let tree = TempTree::disc();
        let disc = tree.open("").unwrap();
        fs::remove_file(tree.root.join("bdmv/PlayList/00000.mpls")).unwrap();
        assert!(disc.open(&["BDMV", "PLAYLIST", "00000.mpls"]).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_exact_spelling_wins_over_another_case() {
        let tree = TempTree::disc();
        fs::write(tree.root.join("bdmv/PlayList/00000.MPLS"), b"upper").unwrap();
        let disc = tree.open("").unwrap();
        for (name, expected) in [("00000.mpls", "ABCDEFGH"), ("00000.MPLS", "upper")] {
            let mut text = String::new();
            let mut reader = disc.open(&["BDMV", "PLAYLIST", name]).unwrap();
            reader.read_to_string(&mut text).unwrap();
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn a_folder_without_a_disc_is_rejected() {
        let cases: [&[&str]; 3] = [&["random"], &["BDMV/PLAYLIST"], &["BDMV/CLIPINF"]];
        for dirs in cases {
            let error = TempTree::new(dirs, &[]).open("").unwrap_err();
            assert_eq!(error.to_string(), "unable to locate BD structure");
        }
        let error = TempTree::disc().open("nope").unwrap_err();
        assert!(matches!(error, BdError::Io(_)), "{error}");
    }

    #[test]
    fn a_path_inside_bdmv_leads_to_the_disc_root() {
        let tree = TempTree::new(&["Movie/BDMV/PLAYLIST", "Movie/BDMV/CLIPINF"], &[]);
        for path in ["Movie", "Movie/BDMV", "Movie/BDMV/PLAYLIST"] {
            let disc = tree.open(path).unwrap();
            assert_eq!(disc.volume_label(), "Movie", "{path}");
            assert_eq!(disc.root, tree.root.join("Movie"), "{path}");
        }
    }

    #[test]
    fn a_disc_root_may_itself_be_named_bdmv() {
        let tree = TempTree::new(&["BDMV/BDMV/PLAYLIST", "BDMV/BDMV/CLIPINF"], &[]);
        let disc = tree.open("BDMV").unwrap();
        assert_eq!(disc.root, tree.root.join("BDMV"));
        assert_eq!(disc.volume_label(), "BDMV");
    }

    #[test]
    fn an_unrelated_bdmv_above_the_disc_is_passed_by() {
        for stray in ["BDMV", "BDMV/CLIPINF", "BDMV/PLAYLIST"] {
            let tree = TempTree::new(
                &[stray, "BDMV/disc/BDMV/PLAYLIST", "BDMV/disc/BDMV/CLIPINF"],
                &[],
            );
            assert_eq!(tree.open("BDMV/disc").unwrap().volume_label(), "disc");
        }
    }

    #[test]
    fn the_parent_of_a_bare_name_is_the_current_directory() {
        assert_eq!(parent_of(Path::new("BDMV")), Some(PathBuf::from(".")));
        let filesystem_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .last()
            .unwrap();
        assert_eq!(parent_of(filesystem_root), None);
        assert!(!name_of(filesystem_root).is_empty());
    }

    #[test]
    fn files_are_found_at_any_depth() {
        let tree = TempTree::disc();
        fs::write(tree.root.join("bdmv/STREAM/sub/NOTES.TXT"), b"n").unwrap();
        let disc = tree.open("").unwrap();
        let mut found = disc.find_files(&["BDMV"], "notes.txt").unwrap();
        found.sort();
        assert_eq!(
            found,
            [
                vec!["BDMV", "STREAM", "notes.txt"],
                vec!["BDMV", "STREAM", "sub", "NOTES.TXT"]
            ]
        );
        assert!(disc.find_files(&["nope"], "notes.txt").unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_link_is_recorded_only_where_its_size_is_wanted() {
        let tree = TempTree::disc();
        std::os::unix::fs::symlink("nowhere", tree.root.join("bdmv/broken.txt")).unwrap();
        let disc = tree.open("").unwrap();
        let mut directories = disc.list_dirs(&["BDMV"]).unwrap();
        directories.sort();
        assert_eq!(directories, ["PlayList", "STREAM", "clipinf"]);
        assert!(!disc.find_files(&[], "00000.mpls").unwrap().is_empty());
        assert!(disc.take_errors().is_empty());

        assert!(disc.find_files(&[], "broken.txt").unwrap().is_empty());
        assert_eq!(disc.list(&["BDMV"]).unwrap().len(), 4);
        let broken = tree.root.join("bdmv/broken.txt");
        let files: Vec<_> = disc.take_errors().into_iter().map(|e| e.file).collect();
        assert_eq!(files, [broken.to_string_lossy(), broken.to_string_lossy()]);
    }

    #[test]
    fn unreadable_items_are_recorded_and_left_out() {
        let tree = TempTree::disc();
        let good = tree.root.join("bdmv/PlayList/00000.mpls");
        let missing = tree.root.join("vanished.mpls");
        let listing = [
            Err(io::Error::other("entry unreadable")),
            Ok((missing.clone(), false)),
            Ok((good, false)),
            Ok((tree.root.join("ghost"), true)),
        ];
        let disc = tree.open("").unwrap();
        let entries = collect_entries(&tree.root, listing.into_iter(), |path, error| {
            disc.record(path, error);
        });
        assert_eq!(
            entries,
            [("00000.mpls", false, 8), ("ghost", true, 0)].map(|(name, is_dir, size)| Entry {
                name: name.to_owned(),
                is_dir,
                size
            })
        );

        let errors = disc.take_errors();
        assert_eq!(errors.len(), 2);
        assert_eq!(
            errors[0].to_string(),
            format!(
                "discovery {}: io error: entry unreadable",
                tree.root.display()
            )
        );
        assert_eq!(errors[1].file, missing.to_string_lossy());
        assert_eq!(errors[1].stage, ScanStage::Discovery);
        assert!(disc.take_errors().is_empty());
    }
}
