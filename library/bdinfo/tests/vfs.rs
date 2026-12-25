//! The fixture disc read as a folder and as an image.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use bdinfo::vfs::{DiscFs, Entry, FolderFs, IsoFs};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn folder(path: &str) -> FolderFs {
    FolderFs::open(&fixture(path)).unwrap()
}

fn image() -> IsoFs {
    IsoFs::open(&fixture("BigBuckBunny.iso")).unwrap()
}

/// Paths and sizes of all files below `dir`, sorted. Empty directories, which git
/// drops from the folder, do not count.
fn walk(disc: &dyn DiscFs, dir: &[&str]) -> Vec<(String, u64)> {
    let mut files = Vec::new();
    for Entry { name, is_dir, size } in disc.list(dir).unwrap() {
        let path = [dir, &[name.as_str()]].concat();
        if is_dir {
            files.extend(walk(disc, &path));
        } else {
            files.push((path.join("/"), size));
        }
    }
    files.sort();
    files
}

fn read(disc: &dyn DiscFs, path: &[&str], from: SeekFrom, len: u64) -> Vec<u8> {
    let mut reader = disc.open(path).unwrap();
    reader.seek(from).unwrap();
    let mut data = Vec::new();
    reader.take(len).read_to_end(&mut data).unwrap();
    data
}

#[test]
fn folder_and_image_hold_the_same_files() {
    let (folder, image) = (folder("BigBuckBunny"), image());
    let files = walk(&folder, &[]);
    let playlist = std::fs::metadata(fixture("BigBuckBunny/BDMV/PLAYLIST/00000.mpls")).unwrap();
    assert!(files.contains(&("BDMV/PLAYLIST/00000.mpls".to_owned(), playlist.len())));
    assert_eq!(files, walk(&image, &[]));

    let start = SeekFrom::Start(0);
    let stream = ["BDMV", "STREAM", "00000.m2ts"];
    for (path, from) in [
        (["BDMV", "PLAYLIST", "00000.mpls"], start),
        (["BDMV", "CLIPINF", "00000.clpi"], start),
        (stream, start),
        (stream, SeekFrom::End(-100_000)),
    ] {
        let data = read(&folder, &path, from, 100_000);
        assert!(!data.is_empty(), "{path:?}");
        assert!(data == read(&image, &path, from, 100_000), "{path:?}");
    }
    assert!(folder.take_errors().is_empty());
    assert!(image.take_errors().is_empty());
}

#[test]
fn volume_labels_name_the_disc() {
    assert_eq!(folder("BigBuckBunny").volume_label(), "BigBuckBunny");
    assert_eq!(folder("MultiPlaylist").volume_label(), "MultiPlaylist");
    assert_eq!(image().volume_label(), "Blu-Ray");
}

#[test]
fn a_folder_opens_from_any_directory_of_the_disc() {
    let expected = walk(&folder("MultiPlaylist"), &[]);
    for path in ["MultiPlaylist/BDMV", "MultiPlaylist/BDMV/STREAM"] {
        let disc = folder(path);
        assert_eq!(disc.volume_label(), "MultiPlaylist", "{path}");
        assert_eq!(walk(&disc, &[]), expected, "{path}");
    }
}
