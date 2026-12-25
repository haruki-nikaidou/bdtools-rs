//! Discs for the tests of the scan.

use std::io;
use std::sync::Mutex;

use crate::error::ScanError;
use crate::vfs::{DiscFs, Entry, MemFs, ReadSeek};

/// A disc with the given files. A path that ends in `/` is an empty directory.
pub(crate) fn disc_with(files: &[(&str, &[u8])]) -> MemFs {
    let mut disc = MemFs::new("DISC");
    for (path, data) in files {
        let mut names: Vec<&str> = path.split('/').collect();
        let name = names.pop().unwrap_or_default();
        if name.is_empty() {
            disc.add_dir(&names);
        } else {
            disc.add_file(&names, name, *data);
        }
    }
    disc
}

/// A `bdmt_*.xml` with a title.
pub(crate) fn title_xml(title: &str) -> Vec<u8> {
    format!(
        "<disclib xmlns:di=\"urn:BDA:bdmv;discinfo\">\
         <di:discinfo><di:title><di:name>{title}</di:name></di:title></di:discinfo></disclib>"
    )
    .into_bytes()
}

/// 32 packets of a stream file of which only those in `synced` have a sync byte.
pub(crate) fn aligned_unit(synced: &[usize]) -> Vec<u8> {
    let mut unit = vec![0xAA; 32 * 192];
    for packet in synced {
        unit[packet * 192 + 4] = 0x47;
    }
    unit
}

/// A disc of which one listing or opening fails.
#[derive(Debug)]
pub(crate) struct FailingFs {
    disc: MemFs,
    fail_at: usize,
    /// What was listed and opened.
    log: Mutex<Vec<String>>,
}

impl FailingFs {
    /// Lets the step `fail_at`, counted from 0, fail.
    pub(crate) fn new(disc: MemFs, fail_at: usize) -> Self {
        Self {
            disc,
            fail_at,
            log: Mutex::default(),
        }
    }

    pub(crate) fn steps(&self) -> usize {
        self.log().len()
    }

    pub(crate) fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn step(&self, action: &str, path: &[&str]) -> io::Result<()> {
        let mut log = self.log.lock().unwrap();
        log.push(format!("{action} {}", path.join("/")));
        if log.len() == self.fail_at.wrapping_add(1) {
            return Err(io::Error::other("injected io failure"));
        }
        Ok(())
    }
}

impl DiscFs for FailingFs {
    fn volume_label(&self) -> String {
        self.disc.volume_label()
    }

    fn list(&self, dir: &[&str]) -> io::Result<Vec<Entry>> {
        self.step("list", dir)?;
        self.disc.list(dir)
    }

    fn list_dirs(&self, dir: &[&str]) -> io::Result<Vec<String>> {
        self.step("list_dirs", dir)?;
        self.disc.list_dirs(dir)
    }

    fn find_files(&self, dir: &[&str], name: &str) -> io::Result<Vec<Vec<String>>> {
        self.step("find", dir)?;
        self.disc.find_files(dir, name)
    }

    fn open(&self, path: &[&str]) -> io::Result<Box<dyn ReadSeek + Send>> {
        self.step("open", path)?;
        self.disc.open(path)
    }

    fn take_errors(&self) -> Vec<ScanError> {
        self.disc.take_errors()
    }
}
