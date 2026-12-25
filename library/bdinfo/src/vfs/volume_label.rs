//! The name of a disc in a drive that Windows mounts without one.
//!
//! A folder is named after its directory, but the root of a drive (`J:\`) has no
//! name. Its label is then read from the drive itself, and the drive letter
//! stands in when that fails.

#[cfg(any(windows, test))]
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::BdmvDir;
#[cfg(any(windows, test))]
use super::ReadSeek;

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

/// The label of the disc in drive `letter`. `None` when it is empty or cannot be
/// read.
#[cfg(windows)]
pub(super) fn real_volume_label(letter: char) -> Option<String> {
    const ATTEMPTS: u32 = 3;
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

    let drive = Drive {
        device: format!(r"\\.\{letter}:"),
    };
    for attempt in 0..ATTEMPTS {
        // The first read may fail while the disc is still spinning up.
        if attempt > 0 {
            std::thread::sleep(PAUSE);
        }
        if let Ok(label) = super::udf::read_label(&drive) {
            return Some(label).filter(|label| !label.is_empty());
        }
    }
    None
}

/// Only Windows mounts discs without a name.
#[cfg(not(windows))]
pub(super) fn real_volume_label(_letter: char) -> Option<String> {
    None
}

/// A drive opened as a device, which holds the disc like an image.
#[cfg(windows)]
#[derive(Debug)]
struct Drive {
    device: String,
}

#[cfg(windows)]
impl super::IsoReader for Drive {
    fn open(&self) -> io::Result<Box<dyn ReadSeek + Send>> {
        let device = std::fs::File::open(&self.device)?;
        Ok(Box::new(SectorReader::new(Box::new(device))))
    }
}

#[cfg(any(windows, test))]
const SECTOR_SIZE: usize = 2048;

/// Reads any range from a device that only reads whole sectors.
#[cfg(any(windows, test))]
struct SectorReader {
    device: Box<dyn ReadSeek + Send>,
    position: u64,
    /// The sector read last. It is short at the end of the device.
    sector: [u8; SECTOR_SIZE],
    sector_len: usize,
    sector_number: Option<u64>,
}

#[cfg(any(windows, test))]
impl SectorReader {
    fn new(device: Box<dyn ReadSeek + Send>) -> Self {
        Self {
            device,
            position: 0,
            sector: [0; SECTOR_SIZE],
            sector_len: 0,
            sector_number: None,
        }
    }

    fn load(&mut self, number: u64) -> io::Result<()> {
        if self.sector_number != Some(number) {
            self.sector_number = None;
            self.device
                .seek(SeekFrom::Start(number * SECTOR_SIZE as u64))?;
            // One read for the whole sector: continuing a short one would not be
            // aligned. Only the end of the device gives less.
            self.sector_len = self.device.read(&mut self.sector)?;
            self.sector_number = Some(number);
        }
        Ok(())
    }
}

#[cfg(any(windows, test))]
impl Read for SectorReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.load(self.position / SECTOR_SIZE as u64)?;
        let start = (self.position % SECTOR_SIZE as u64) as usize;
        let data = self.sector[..self.sector_len]
            .get(start..)
            .unwrap_or_default();
        let len = data.len().min(buf.len());
        buf[..len].copy_from_slice(&data[..len]);
        self.position += len as u64;
        Ok(len)
    }
}

#[cfg(any(windows, test))]
impl Seek for SectorReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let moved = match target {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self
                .device
                .seek(SeekFrom::End(0))?
                .checked_add_signed(delta),
        };
        self.position = moved
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek out of range"))?;
        Ok(self.position)
    }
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

    /// A device that refuses reads that are not of whole sectors.
    struct Device(io::Cursor<Vec<u8>>);

    impl Read for Device {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert_eq!(self.0.position() % 2048, 0, "unaligned offset");
            assert_eq!(buf.len() % 2048, 0, "unaligned length");
            self.0.read(buf)
        }
    }

    impl Seek for Device {
        fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
            self.0.seek(target)
        }
    }

    /// `len` bytes in which every short range is unique to its place.
    fn ramp(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    fn sector_reader(data: &[u8]) -> SectorReader {
        SectorReader::new(Box::new(Device(io::Cursor::new(data.to_vec()))))
    }

    #[test]
    fn any_range_is_read_in_whole_sectors() {
        let data = ramp(3 * 2048);
        let mut reader = sector_reader(&data);
        for (start, len) in [(100, 50), (2028, 100), (0, 10), (10, 10), (6000, 144)] {
            reader.seek(SeekFrom::Start(start as u64)).unwrap();
            let mut read = vec![0; len];
            reader.read_exact(&mut read).unwrap();
            assert_eq!(read, data[start..start + len], "{len} bytes at {start}");
        }
        assert_eq!(reader.read(&mut []).unwrap(), 0);
    }

    #[test]
    fn reads_end_with_the_device() {
        let mut reader = sector_reader(&ramp(2048 + 100));
        for position in [2048 + 100, 2048 + 150] {
            reader.seek(SeekFrom::Start(position)).unwrap();
            assert_eq!(reader.read(&mut [0; 16]).unwrap(), 0);
        }
    }

    #[test]
    fn seeks_from_every_origin() {
        let data = ramp(3 * 2048);
        let mut reader = sector_reader(&data);
        reader.seek(SeekFrom::Start(200)).unwrap();
        assert_eq!(reader.seek(SeekFrom::Current(50)).unwrap(), 250);
        assert_eq!(reader.seek(SeekFrom::End(-10)).unwrap(), 6134);
        assert_eq!(reader.seek(SeekFrom::Current(-4)).unwrap(), 6130);
        let mut read = [0; 4];
        reader.read_exact(&mut read).unwrap();
        assert_eq!(read, data[6130..6134]);
        assert!(reader.seek(SeekFrom::End(i64::MIN)).is_err());
        assert!(reader.seek(SeekFrom::Current(-7000)).is_err());
    }
}
