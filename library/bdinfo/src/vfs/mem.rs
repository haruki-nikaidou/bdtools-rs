//! A disc held in memory, for tests.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;

use super::{DiscFs, Entry, ReadSeek, find_named, not_found};
use crate::error::ScanError;

/// A file tree built with [`add_file`](Self::add_file). Listings keep the order
/// in which names were first added.
#[derive(Debug, Clone, Default)]
pub struct MemFs {
    label: String,
    root: Vec<Node>,
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    kind: NodeKind,
}

#[derive(Debug, Clone)]
enum NodeKind {
    Dir(Vec<Node>),
    File(MemFile),
}

#[derive(Debug, Clone)]
struct MemFile {
    data: Arc<[u8]>,
    /// The first byte that cannot be read.
    fault: Option<u64>,
}

impl MemFs {
    /// Creates an empty disc.
    #[must_use]
    pub fn new(label: &str) -> Self {
        Self {
            label: label.to_owned(),
            root: Vec::new(),
        }
    }

    /// Adds a directory and those on the way to it, unless they are there.
    pub fn add_dir(&mut self, dirs: &[&str]) {
        self.directory_mut(dirs);
    }

    /// Adds a file, creating the directories on the way to it.
    pub fn add_file(&mut self, dirs: &[&str], name: &str, data: impl Into<Arc<[u8]>>) {
        self.directory_mut(dirs).push(Node {
            name: name.to_owned(),
            kind: NodeKind::File(MemFile {
                data: data.into(),
                fault: None,
            }),
        });
    }

    /// Makes every byte of a file from `offset` on unreadable.
    ///
    /// # Panics
    /// When there is no such file.
    #[must_use]
    pub fn with_read_fault(mut self, path: &[&str], offset: u64) -> Self {
        let (name, dirs) = path.split_last().expect("a path to a file");
        let file = self
            .directory_mut(dirs)
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                NodeKind::File(file) if node.name.eq_ignore_ascii_case(name) => Some(file),
                _ => None,
            })
            .expect("the file was added");
        file.fault = Some(offset);
        self
    }

    fn directory_mut(&mut self, path: &[&str]) -> &mut Vec<Node> {
        let mut nodes = &mut self.root;
        for name in path {
            nodes = subdirectory(nodes, name);
        }
        nodes
    }

    fn directory(&self, path: &[&str]) -> Option<&[Node]> {
        let mut nodes = self.root.as_slice();
        for name in path {
            let children = nodes.iter().filter_map(|node| match &node.kind {
                NodeKind::Dir(children) => Some((node.name.as_str(), children)),
                NodeKind::File(_) => None,
            });
            nodes = find_named(children, |child| child.0, name)?.1;
        }
        Some(nodes)
    }

    fn file(&self, path: &[&str]) -> Option<&MemFile> {
        let (name, dir) = path.split_last()?;
        let files = self
            .directory(dir)?
            .iter()
            .filter_map(|node| match &node.kind {
                NodeKind::File(file) => Some((node.name.as_str(), file)),
                NodeKind::Dir(_) => None,
            });
        find_named(files, |file| file.0, name).map(|file| file.1)
    }
}

/// The directory `name` among `nodes`, created when it is not there.
fn subdirectory<'a>(nodes: &'a mut Vec<Node>, name: &str) -> &'a mut Vec<Node> {
    let found = nodes
        .iter()
        .position(|node| node.name == name && matches!(node.kind, NodeKind::Dir(_)));
    let index = found.unwrap_or_else(|| {
        nodes.push(Node {
            name: name.to_owned(),
            kind: NodeKind::Dir(Vec::new()),
        });
        nodes.len() - 1
    });
    match &mut nodes[index].kind {
        NodeKind::Dir(children) => children,
        NodeKind::File(_) => unreachable!("only directories are selected"),
    }
}

impl DiscFs for MemFs {
    fn volume_label(&self) -> String {
        self.label.clone()
    }

    fn list(&self, dir: &[&str]) -> io::Result<Vec<Entry>> {
        let nodes = self.directory(dir).unwrap_or_default();
        Ok(nodes
            .iter()
            .map(|node| {
                let (is_dir, size) = match &node.kind {
                    NodeKind::Dir(_) => (true, 0),
                    NodeKind::File(file) => (false, file.data.len() as u64),
                };
                Entry {
                    name: node.name.clone(),
                    is_dir,
                    size,
                }
            })
            .collect())
    }

    fn open(&self, path: &[&str]) -> io::Result<Box<dyn ReadSeek + Send>> {
        let file = self.file(path).ok_or_else(|| not_found(path))?;
        Ok(Box::new(MemReader {
            data: Cursor::new(Arc::clone(&file.data)),
            fault: file.fault.unwrap_or(u64::MAX),
        }))
    }

    fn take_errors(&self) -> Vec<ScanError> {
        Vec::new()
    }
}

struct MemReader {
    data: Cursor<Arc<[u8]>>,
    fault: u64,
}

impl Read for MemReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let readable = self.fault.saturating_sub(self.data.position());
        if readable == 0 {
            return Err(io::Error::other("read failed"));
        }
        self.data.by_ref().take(readable).read(buf)
    }
}

impl Seek for MemReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.data.seek(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disc() -> MemFs {
        let mut disc = MemFs::new("DISC");
        disc.add_file(&["BDMV", "PLAYLIST"], "00000.mpls", *b"a");
        disc.add_file(&["BDMV", "PLAYLIST"], "00001.mpls", *b"bb");
        disc.add_file(&["BDMV"], "index.bdmv", *b"hello");
        disc.add_file(&["BDMV", "CLIPINF"], "00000.clpi", *b"ccc");
        disc.add_file(&[], "readme.txt", *b"d");
        disc
    }

    fn names(disc: &MemFs, dir: &[&str]) -> Vec<(String, bool, u64)> {
        let entries = disc.list(dir).unwrap();
        entries
            .into_iter()
            .map(|entry| (entry.name, entry.is_dir, entry.size))
            .collect()
    }

    #[test]
    fn lists_in_insertion_order_without_repeating_directories() {
        let disc = disc();
        assert_eq!(disc.volume_label(), "DISC");
        assert_eq!(
            names(&disc, &[]),
            [
                ("BDMV".to_owned(), true, 0),
                ("readme.txt".to_owned(), false, 1)
            ]
        );
        assert_eq!(
            names(&disc, &["bdmv"]),
            [
                ("PLAYLIST".to_owned(), true, 0),
                ("index.bdmv".to_owned(), false, 5),
                ("CLIPINF".to_owned(), true, 0),
            ]
        );
        assert_eq!(
            names(&disc, &["BDMV", "playlist"]),
            [
                ("00000.mpls".to_owned(), false, 1),
                ("00001.mpls".to_owned(), false, 2),
            ]
        );
        assert!(names(&disc, &["BDMV", "STREAM"]).is_empty());
    }

    #[test]
    fn opens_files_for_seekable_reading() {
        let disc = disc();
        let mut reader = disc.open(&["BDMV", "INDEX.BDMV"]).unwrap();
        assert_eq!(reader.seek(SeekFrom::Start(1)).unwrap(), 1);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"ello");
        let error = disc.open(&["BDMV", "PLAYLIST"]).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_faulty_file_reads_up_to_the_fault() {
        let disc = disc().with_read_fault(&["BDMV", "INDEX.BDMV"], 3);
        let mut reader = disc.open(&["BDMV", "index.bdmv"]).unwrap();
        let mut buf = [0; 8];
        assert_eq!(reader.read(&mut buf).unwrap(), 3);
        assert_eq!(&buf[..3], b"hel");
        let error = reader.read(&mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(error.to_string(), "read failed");
        reader.seek(SeekFrom::Start(2)).unwrap();
        assert_eq!(reader.read(&mut buf).unwrap(), 1);
    }
}
