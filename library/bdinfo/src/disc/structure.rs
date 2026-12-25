//! Access to the parts of a disc for remuxing.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use super::layout::{Dir, Layout, read_file};
use super::meta;
use crate::clpi::{self, ClipInfo};
use crate::error::{BdError, ScanError};
use crate::mpls::{self, ClipCodec, ClipRef, Playlist, normalize_playlist_name};
use crate::vfs::{
    BdFileKind, DiscFs, Entry, FolderFs, IsoFs, ReadSeek, find_named, is_iso_path, not_found,
};

/// An opened disc.
#[derive(Debug)]
pub struct DiscStructure {
    fs: Box<dyn DiscFs>,
    layout: Layout,
}

/// A picture of the disc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverImage {
    /// Three-letter code of the language the picture is for.
    pub language: String,
    pub file_name: String,
    /// Width in pixels, 0 when the disc does not state it.
    pub width: u32,
    /// Height in pixels, 0 when the disc does not state it.
    pub height: u32,
}

impl DiscStructure {
    /// Opens an `.iso` image, or a folder that is a disc or lies in one.
    pub fn open(path: &Path) -> Result<Self, BdError> {
        if is_iso_path(path) {
            Self::from_fs(Box::new(IsoFs::open(path)?))
        } else {
            Self::from_fs(Box::new(FolderFs::open(path)?))
        }
    }

    /// Uses an opened file tree. Fails with [`BdError::StructureNotFound`] when it
    /// is no Blu-ray disc.
    pub fn from_fs(fs: Box<dyn DiscFs>) -> Result<Self, BdError> {
        let layout = Layout::resolve(&*fs)?;
        Ok(Self { fs, layout })
    }

    #[must_use]
    pub fn volume_label(&self) -> String {
        self.fs.volume_label()
    }

    /// The names of all playlists in upper case, like `00800.MPLS`, sorted.
    pub fn playlist_names(&self) -> Result<Vec<String>, BdError> {
        let fs = &*self.fs;
        let files = self
            .layout
            .playlist
            .files_of_kind(fs, BdFileKind::Playlist)?;
        let mut names: Vec<String> = files
            .into_iter()
            .map(|file| file.name.to_ascii_uppercase())
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// Reads a playlist. The name may be in any case and lack the extension.
    pub fn playlist(&self, name: &str) -> Result<Playlist, BdError> {
        let name = normalize_playlist_name(name);
        let data = self.layout.playlist.read(&*self.fs, &name)?;
        mpls::parse(&name, &data)
    }

    /// Reads the clip information of the clip `stem`. Fails with
    /// [`BdError::MissingClipFile`] when there is none.
    pub fn clip_info(&self, stem: &str) -> Result<ClipInfo, BdError> {
        let name = format!("{stem}.CLPI");
        let data = self
            .layout
            .clipinf
            .read(&*self.fs, &name)
            .map_err(|error| match error {
                BdError::Io(error) if error.kind() == io::ErrorKind::NotFound => {
                    BdError::MissingClipFile(name.clone())
                }
                error => error,
            })?;
        clpi::parse(&name, &data)
    }

    /// The size of the stream file of a clip in bytes.
    pub fn stream_size(&self, clip: &ClipRef) -> Result<u64, BdError> {
        let name = stream_name(clip);
        let files = self.stream_dir(&name)?.files(&*self.fs)?;
        let file = find_named(files.iter(), |file| &file.name, &name);
        Ok(file.ok_or_else(|| missing_stream(&name))?.size)
    }

    /// Opens the stream file of a clip.
    ///
    /// A missing file is an error of kind [`io::ErrorKind::NotFound`]. In an image,
    /// sectors that cannot be read are returned as zeros and reported by
    /// [`take_errors`](Self::take_errors).
    pub fn open_stream(&self, clip: &ClipRef) -> Result<Box<dyn ReadSeek + Send>, BdError> {
        let name = stream_name(clip);
        Ok(self.stream_dir(&name)?.open(&*self.fs, &name)?)
    }

    /// Hands over the failures that did not stop a read since the last call.
    #[must_use]
    pub fn take_errors(&self) -> Vec<ScanError> {
        self.fs.take_errors()
    }

    /// The titles of the disc with their three-letter language codes, sorted by
    /// language. Damaged documents are left out.
    #[must_use]
    pub fn disc_titles(&self) -> Vec<(String, String)> {
        let documents = self.descriptions().into_iter();
        documents
            .filter_map(|(language, xml)| Some((language, meta::disc_title(&xml)?)))
            .collect()
    }

    /// The pictures of the disc, sorted by language. Damaged documents are left
    /// out.
    #[must_use]
    pub fn cover_images(&self) -> Vec<CoverImage> {
        let mut images = Vec::new();
        for (language, xml) in self.descriptions() {
            for thumbnail in meta::thumbnails(&xml) {
                images.push(CoverImage {
                    language: language.clone(),
                    file_name: thumbnail.file_name,
                    width: thumbnail.size.0,
                    height: thumbnail.size.1,
                });
            }
        }
        images
    }

    /// Reads the file of a picture.
    pub fn read_cover(&self, image: &CoverImage) -> Result<Vec<u8>, BdError> {
        let name = image.file_name.as_str();
        match &self.layout.meta {
            Some(meta) => read_file(&*self.fs, &meta.path_of(&["DL", name])),
            None => Err(not_found(&["BDMV", "META", "DL", name]).into()),
        }
    }

    /// The names of the chapters of the playlist `playlist_stem`, like `00800`, by
    /// three-letter language code. Damaged documents are left out.
    #[must_use]
    pub fn chapter_names(&self, playlist_stem: &str) -> BTreeMap<String, Vec<String>> {
        let suffix = format!("_{playlist_stem}.xml");
        self.documents("TN", "tnmt_", &suffix)
            .into_iter()
            .map(|(language, xml)| (language, meta::chapter_names(&xml)))
            .filter(|(_, names)| !names.is_empty())
            .collect()
    }

    /// The documents that describe the disc.
    fn descriptions(&self) -> Vec<(String, Vec<u8>)> {
        self.documents("DL", "bdmt_", ".xml")
    }

    /// The readable documents in a directory of `META` whose names have a language
    /// code between `prefix` and `suffix`, one for each language in their order.
    fn documents(&self, dir: &str, prefix: &str, suffix: &str) -> Vec<(String, Vec<u8>)> {
        let Some(meta) = &self.layout.meta else {
            return Vec::new();
        };
        let entries = self.fs.list(&meta.path_of(&[dir])).unwrap_or_default();
        let mut names: Vec<(String, &Entry)> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .filter_map(|entry| Some((language_in(&entry.name, prefix, suffix)?, entry)))
            .collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        names.dedup_by(|a, b| a.0 == b.0);
        names
            .into_iter()
            .filter_map(|(language, entry)| {
                let path = meta.path_of(&[dir, &entry.name]);
                Some((language, read_file(&*self.fs, &path).ok()?))
            })
            .collect()
    }

    fn stream_dir(&self, name: &str) -> Result<&Dir, BdError> {
        let dir = self.layout.stream.as_ref();
        dir.ok_or_else(|| missing_stream(name))
    }
}

/// The name of the stream file of a clip.
fn stream_name(clip: &ClipRef) -> String {
    let extension = match clip.codec {
        ClipCodec::M2ts => "m2ts",
        ClipCodec::Fmts => "fmts",
    };
    format!("{}.{extension}", clip.stem)
}

fn missing_stream(name: &str) -> BdError {
    not_found(&["BDMV", "STREAM", name]).into()
}

/// The three-letter code between `prefix` and `suffix` in lower case. Case does not
/// matter.
fn language_in(name: &str, prefix: &str, suffix: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let code = name
        .strip_prefix(prefix)?
        .strip_suffix(&suffix.to_ascii_lowercase())?;
    let is_code = code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_lowercase());
    is_code.then(|| code.to_owned())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::super::testing::{disc_with, title_xml};
    use super::*;

    /// Opens a disc with these files besides the directories every disc needs.
    fn open(files: &[(&str, &[u8])]) -> DiscStructure {
        let bare: [(&str, &[u8]); 2] = [("BDMV/CLIPINF/", &[]), ("BDMV/PLAYLIST/", &[])];
        let disc = disc_with(&[&bare[..], files].concat());
        DiscStructure::from_fs(Box::new(disc)).unwrap()
    }

    fn clip(stem: &str, codec: ClipCodec) -> ClipRef {
        ClipRef {
            stem: stem.to_owned(),
            codec,
        }
    }

    #[test]
    fn a_file_tree_must_be_a_disc() {
        let error = DiscStructure::from_fs(Box::new(disc_with(&[]))).unwrap_err();
        assert!(matches!(error, BdError::StructureNotFound));
    }

    #[test]
    fn playlist_names_are_sorted_and_in_upper_case() {
        let disc = open(&[
            ("BDMV/PLAYLIST/00800.mpls", &[]),
            ("BDMV/PLAYLIST/00001.MPLS", &[]),
            ("BDMV/PLAYLIST/note.txt", &[]),
        ]);
        assert_eq!(disc.volume_label(), "DISC");
        assert_eq!(disc.playlist_names().unwrap(), ["00001.MPLS", "00800.MPLS"]);
        assert_eq!(open(&[]).playlist_names().unwrap(), [""; 0]);
    }

    #[test]
    fn missing_and_malformed_files_are_errors() {
        let disc = open(&[
            ("BDMV/PLAYLIST/00001.mpls", b"XXXXjunk"),
            ("BDMV/CLIPINF/00001.clpi", b"XXXX0100junk"),
        ]);
        let message = |error: BdError| error.to_string();
        assert_eq!(
            disc.playlist("00001").map_err(message).unwrap_err(),
            "unknown file type: XXXXjunk"
        );
        assert_eq!(
            disc.clip_info("00001").map_err(message).unwrap_err(),
            "unknown file type: XXXX0100"
        );
        assert_eq!(
            disc.clip_info("00002").map_err(message).unwrap_err(),
            "referenced missing clip file: 00002.CLPI"
        );
        assert!(matches!(
            disc.playlist("00002"),
            Err(BdError::Io(error)) if error.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn stream_files_are_chosen_by_the_codec_of_the_clip() {
        let disc = open(&[
            ("BDMV/STREAM/00001.M2TS", b"transport"),
            ("BDMV/STREAM/00001.fmts", b"uhd"),
        ]);
        for (codec, expected) in [(ClipCodec::M2ts, "transport"), (ClipCodec::Fmts, "uhd")] {
            let clip = clip("00001", codec);
            assert_eq!(disc.stream_size(&clip).unwrap(), expected.len() as u64);
            let mut data = String::new();
            let mut stream = disc.open_stream(&clip).unwrap();
            stream.read_to_string(&mut data).unwrap();
            assert_eq!(data, expected);
        }
        let missing = clip("00002", ClipCodec::M2ts);
        for disc in [disc, open(&[])] {
            let size = disc.stream_size(&missing).unwrap_err();
            let stream = disc.open_stream(&missing).err().unwrap();
            for error in [size, stream] {
                assert_eq!(
                    error.to_string(),
                    "io error: BDMV/STREAM/00002.m2ts is not on the disc"
                );
            }
        }
    }

    #[test]
    fn titles_are_sorted_by_language() {
        let disc = open(&[
            ("BDMV/META/DL/bdmt_jpn.xml", &title_xml("映画")),
            ("BDMV/META/DL/BDMT_ENG.XML", &title_xml("Movie")),
            ("BDMV/META/DL/bdmt_fra.xml", &title_xml("Blu-ray")),
            ("BDMV/META/DL/bdmt_deu.xml", b"<not xml"),
            ("BDMV/META/DL/bdmt_english.xml", &title_xml("Other")),
        ]);
        let expected = [("eng", "Movie"), ("jpn", "映画")];
        assert_eq!(
            disc.disc_titles(),
            expected.map(|(language, title)| (language.to_owned(), title.to_owned()))
        );
        assert!(open(&[]).disc_titles().is_empty());
    }

    #[test]
    fn covers_are_listed_and_read() {
        let xml = |file: &str| {
            format!(
                "<disclib xmlns:di=\"urn:BDA:bdmv;discinfo\"><di:discinfo><di:description>\
                 <di:thumbnail href=\"{file}\" size=\"640x360\"/>\
                 </di:description></di:discinfo></disclib>"
            )
            .into_bytes()
        };
        let disc = open(&[
            ("BDMV/META/DL/bdmt_jpn.xml", &xml("missing.jpg")),
            ("BDMV/META/DL/bdmt_eng.xml", &xml("cover.jpg")),
            ("BDMV/META/DL/COVER.JPG", b"picture"),
        ]);
        let image = |language: &str, file_name: &str| CoverImage {
            language: language.to_owned(),
            file_name: file_name.to_owned(),
            width: 640,
            height: 360,
        };
        let images = disc.cover_images();
        assert_eq!(
            images,
            [image("eng", "cover.jpg"), image("jpn", "missing.jpg")]
        );
        assert_eq!(disc.read_cover(&images[0]).unwrap(), b"picture");
        assert!(disc.read_cover(&images[1]).is_err());
        assert!(disc.read_cover(&image("eng", "../../index.bdmv")).is_err());
        assert!(open(&[]).read_cover(&images[0]).is_err());
    }

    #[test]
    fn chapter_names_belong_to_a_playlist_and_a_language() {
        let xml = |name: &str| {
            format!("<chapters><name>{name}</name><name>End</name></chapters>").into_bytes()
        };
        let disc = open(&[
            ("BDMV/META/TN/tnmt_eng_00800.xml", &xml("Start")),
            ("BDMV/META/TN/TNMT_JPN_00800.XML", &xml("始まり")),
            ("BDMV/META/TN/tnmt_fra_00800.xml", b"<chapters>"),
            ("BDMV/META/TN/tnmt_eng_00801.xml", &xml("Other")),
        ]);
        let names = |first: &str| vec![first.to_owned(), "End".to_owned()];
        let expected = [("eng", names("Start")), ("jpn", names("始まり"))];
        assert_eq!(
            disc.chapter_names("00800"),
            expected
                .map(|(language, names)| (language.to_owned(), names))
                .into()
        );
        assert!(disc.chapter_names("00802").is_empty());
        assert!(open(&[]).chapter_names("00800").is_empty());
    }

    #[test]
    fn unreadable_descriptions_are_left_out() {
        let disc = disc_with(&[
            ("BDMV/CLIPINF/", &[]),
            ("BDMV/PLAYLIST/", &[]),
            ("BDMV/META/DL/bdmt_deu.xml", &title_xml("Film")),
            ("BDMV/META/DL/bdmt_eng.xml", &title_xml("Movie")),
        ])
        .with_read_fault(&["BDMV", "META", "DL", "bdmt_deu.xml"], 10);
        let disc = DiscStructure::from_fs(Box::new(disc)).unwrap();
        let expected = ("eng".to_owned(), "Movie".to_owned());
        assert_eq!(disc.disc_titles(), [expected]);
        assert!(disc.cover_images().is_empty());
    }
}
