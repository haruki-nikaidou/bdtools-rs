//! The structure of the fixture discs.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use bdinfo::disc::DiscStructure;
use bdinfo::error::BdError;
use bdinfo::mpls::Playlist;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn open(name: &str) -> DiscStructure {
    DiscStructure::open(&fixture(name)).unwrap()
}

/// The first and the last 1000 bytes of the stream file of the first clip.
fn stream_ends(disc: &DiscStructure, playlist: &Playlist) -> [Vec<u8>; 2] {
    let mut stream = disc.open_stream(&playlist.items[0].clip).unwrap();
    let mut first = vec![0; 1000];
    stream.read_exact(&mut first).unwrap();
    stream.seek(SeekFrom::End(-1000)).unwrap();
    let mut last = Vec::new();
    stream.read_to_end(&mut last).unwrap();
    [first, last]
}

#[test]
fn folder_and_image_have_the_same_structure() {
    let (folder, image) = (open("BigBuckBunny"), open("BigBuckBunny.iso"));
    assert_eq!(folder.volume_label(), "BigBuckBunny");
    assert_eq!(image.volume_label(), "Blu-Ray");
    let file = std::fs::read(fixture("BigBuckBunny/BDMV/STREAM/00000.m2ts")).unwrap();
    let mut first_playlists = Vec::new();
    for disc in [&folder, &image] {
        assert_eq!(disc.playlist_names().unwrap(), ["00000.MPLS"]);
        let playlist = disc.playlist("00000").unwrap();
        let clip = &playlist.items[0].clip;
        assert_eq!(clip.stem, "00000");
        assert_eq!(disc.stream_size(clip).unwrap(), 11_145_216);
        let ends = [&file[..1000], &file[file.len() - 1000..]];
        assert!(stream_ends(disc, &playlist) == ends);
        let clip_info = disc.clip_info(&clip.stem).unwrap();
        assert_eq!(clip_info.name, "00000.CLPI");
        assert!(!clip_info.streams.is_empty());
        first_playlists.push(format!("{playlist:?} {clip_info:?}"));

        assert!(disc.disc_titles().is_empty());
        assert!(disc.cover_images().is_empty());
        assert!(disc.chapter_names("00000").is_empty());
        assert!(disc.take_errors().is_empty());
    }
    assert_eq!(first_playlists[0], first_playlists[1]);
}

#[test]
fn every_clip_of_every_playlist_is_there() {
    let disc = open("MultiPlaylist");
    let names = disc.playlist_names().unwrap();
    assert_eq!(names, ["00000.MPLS", "00001.MPLS", "00002.MPLS"]);
    for name in names {
        let playlist = disc.playlist(&name.to_lowercase()).unwrap();
        assert_eq!(playlist.name, name);
        assert!(!playlist.items.is_empty());
        for item in &playlist.items {
            assert!(disc.stream_size(&item.clip).unwrap() > 0);
            disc.open_stream(&item.clip).unwrap();
            disc.clip_info(&item.clip.stem).unwrap();
        }
    }
}

#[test]
fn a_path_that_is_no_disc_is_rejected() {
    let error = DiscStructure::open(&fixture("golden")).unwrap_err();
    assert!(matches!(error, BdError::StructureNotFound));
}
