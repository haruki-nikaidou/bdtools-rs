//! Writes VobSub subtitles: an MPEG program stream (`.sub`) and its index (`.idx`).

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};

use super::tracks::FrameWriter;
use super::{create_file, with_path, write_file};
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::Tables;
use crate::matroska::track;

/// Every pack fills one DVD sector.
const SECTOR: usize = 2048;
const PACK_HEADER_LEN: usize = 14;
/// Start code, length, two bytes of flags and the length of the rest of the header.
const PES_HEADER_LEN: usize = 9;
const PTS_LEN: usize = 5;
/// Start code and length.
const PADDING_HEADER_LEN: usize = 6;
/// The first subtitle stream.
const SUBSTREAM_ID: u8 = 0x20;

const INDEX_HEADER: &str = "# VobSub index file, v7 (do not modify this line!)\n";

pub(super) struct VobSubWriter {
    sub_path: PathBuf,
    sub: BufWriter<File>,
    sub_len: usize,
    idx_path: PathBuf,
    /// Written at the end.
    idx: String,
}

/// The index and the stream that belong to the output file name given for a track.
pub(super) fn paths(path: &Path) -> [PathBuf; 2] {
    [path.with_extension("idx"), path.with_extension("sub")]
}

impl VobSubWriter {
    /// `header` is the CodecPrivate: the part of the index with the size and the palette.
    pub fn create(path: &Path, header: &[u8], language: &str) -> Result<Self, Error> {
        let [idx_path, sub_path] = paths(path);
        Ok(Self {
            sub: BufWriter::new(create_file(&sub_path)?),
            sub_path,
            sub_len: 0,
            idx_path,
            idx: index_start(&String::from_utf8_lossy(header), language),
        })
    }
}

impl FrameWriter for VobSubWriter {
    fn frame(&mut self, data: &[u8], timestamp: i64) -> Result<(), Error> {
        let timestamp = u64::try_from(timestamp).unwrap_or(0);
        self.idx.push_str(&index_line(timestamp, self.sub_len));
        let packs = packs(data, timestamp);
        self.sub_len += packs.len();
        self.sub
            .write_all(&packs)
            .map_err(|err| with_path(&err, "write", &self.sub_path))
    }

    fn finish(&mut self) -> Result<(), Error> {
        self.sub
            .flush()
            .map_err(|err| with_path(&err, "write", &self.sub_path))?;
        write_file(&self.idx_path, self.idx.as_bytes())
    }
}

/// The two-letter code index files use, `--` for an unknown language.
pub(super) fn language_code(entry: &Element, langs: &Tables) -> String {
    let language = track::language_ietf(entry).unwrap_or_else(|| track::language(entry));
    let language = language.split('-').next().unwrap_or_default();
    let alpha2 = langs.iso639.find(language).and_then(|entry| entry.alpha2);
    alpha2.unwrap_or("--").to_owned()
}

fn index_start(header: &str, language: &str) -> String {
    let mut out = String::new();
    // Readers recognize the format by this line, which few files keep in the CodecPrivate.
    if !header.starts_with("# VobSub index file") {
        out.push_str(INDEX_HEADER);
    }
    out.push_str(header.trim_end_matches(['\0', '\r', '\n']));
    write!(out, "\n\nid: {language}, index: 0\n").expect("a string takes everything");
    out
}

fn index_line(timestamp: u64, position: usize) -> String {
    let ms = timestamp / 1_000_000;
    format!(
        "timestamp: {:02}:{:02}:{:02}:{:03}, filepos: {position:09x}\n",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Splits a subtitle into packs of one sector each. Only the first one has a timestamp.
fn packs(data: &[u8], timestamp: u64) -> Vec<u8> {
    let clock = u128::from(timestamp) * 9 / 100_000;
    // The clock of a program stream has 33 bits.
    let clock = (clock as u64) & 0x1_FFFF_FFFF;
    let mut out = Vec::with_capacity(data.len() + data.len() / 32 + SECTOR);
    let mut rest = data;
    let mut pts = Some(clock);
    while !rest.is_empty() || pts.is_some() {
        let pts = pts.take();
        let header = PES_HEADER_LEN + if pts.is_some() { PTS_LEN } else { 0 };
        let room = SECTOR - PACK_HEADER_LEN - header - 1;
        let (payload, next) = rest.split_at(rest.len().min(room));
        rest = next;
        push_pack_header(clock, &mut out);
        push_pes(payload, pts, room - payload.len(), &mut out);
    }
    out
}

fn push_pack_header(clock: u64, out: &mut Vec<u8>) {
    out.extend_from_slice(&[0, 0, 1, 0xBA]);
    // "01", the clock in three parts with a marker bit behind each, 9 bits of extension, a marker.
    let scr = 0b01 << 46
        | (clock >> 30 & 0x7) << 43
        | 1 << 42
        | (clock >> 15 & 0x7FFF) << 27
        | 1 << 26
        | (clock & 0x7FFF) << 11
        | 1 << 10
        | 1;
    out.extend_from_slice(&u64::to_be_bytes(scr)[2..]);
    // 10.08 Mbit/s in units of 50 bytes per second, two marker bits, no stuffing.
    let mux_rate: u32 = 25_200 << 2 | 0b11;
    out.extend_from_slice(&mux_rate.to_be_bytes()[1..]);
    out.push(0xF8);
}

/// Appends a private stream 1 packet and fills the sector behind it, `unused` bytes.
fn push_pes(payload: &[u8], pts: Option<u64>, unused: usize, out: &mut Vec<u8>) {
    // What is too small for a padding packet becomes stuffing in the header.
    let (stuffing, padding) = if unused < PADDING_HEADER_LEN {
        (unused, 0)
    } else {
        (0, unused)
    };
    let header_data_len = stuffing + if pts.is_some() { PTS_LEN } else { 0 };
    let len = 3 + header_data_len + 1 + payload.len();
    out.extend_from_slice(&[0, 0, 1, 0xBD]);
    push_u16(len, out);
    out.push(0x81);
    out.push(if pts.is_some() { 0x80 } else { 0 });
    out.push(header_data_len as u8);
    if let Some(pts) = pts {
        out.extend_from_slice(&[
            0x21 | (pts >> 29 & 0x0E) as u8,
            (pts >> 22) as u8,
            0x01 | (pts >> 14) as u8,
            (pts >> 7) as u8,
            0x01 | (pts << 1) as u8,
        ]);
    }
    out.resize(out.len() + stuffing, 0xFF);
    out.push(SUBSTREAM_ID);
    out.extend_from_slice(payload);
    if padding > 0 {
        out.extend_from_slice(&[0, 0, 1, 0xBE]);
        push_u16(padding - PADDING_HEADER_LEN, out);
        out.resize(out.len() + padding - PADDING_HEADER_LEN, 0xFF);
    }
}

/// All lengths are below the size of a sector.
fn push_u16(value: usize, out: &mut Vec<u8>) {
    out.extend_from_slice(&(value as u16).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::schema::ids;

    #[test]
    fn a_pack_starts_with_the_clock_and_the_timestamp() {
        // 90 kHz: 0x1_0000_8001 = 4295000065, 47722.22294 s.
        let packs = packs(&[0xAB], 47_722_222_944_445);
        assert_eq!(packs.len(), SECTOR);
        #[rustfmt::skip]
        let start = [
            0, 0, 1, 0xBA, 0x64, 0x00, 0x0C, 0x00, 0x0C, 0x01, 0x01, 0x89, 0xC3, 0xF8,
            0, 0, 1, 0xBD, 0, 10, 0x81, 0x80, 5, 0x29, 0x00, 0x03, 0x00, 0x03, 0x20, 0xAB,
            0, 0, 1, 0xBE,
        ];
        assert_eq!(packs[..start.len()], start);
    }

    #[test]
    fn every_size_fills_whole_sectors() {
        for len in [0, 1, 2012, 2013, 2014, 2018, 2019, 2020, 4042, 4043, 9000] {
            let data: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let packs = packs(&data, 0);
            assert_eq!(packs.len() % SECTOR, 0, "{len}");
            let mut payload = Vec::new();
            for pack in packs.chunks(SECTOR) {
                let pes = &pack[PACK_HEADER_LEN..];
                assert_eq!(pes[..4], [0, 0, 1, 0xBD]);
                let end = PADDING_HEADER_LEN + usize::from(u16::from_be_bytes([pes[4], pes[5]]));
                let start = PES_HEADER_LEN + usize::from(pes[8]);
                assert_eq!(pes[start], SUBSTREAM_ID);
                payload.extend_from_slice(&pes[start + 1..end]);
                let padding = &pes[end..];
                if !padding.is_empty() {
                    assert_eq!(padding[..4], [0, 0, 1, 0xBE]);
                    let len = usize::from(u16::from_be_bytes([padding[4], padding[5]]));
                    assert_eq!(len + PADDING_HEADER_LEN, padding.len());
                }
            }
            assert_eq!(payload, data, "{len}");
        }
    }

    #[test]
    fn the_index_has_one_header_line() {
        let expected = "# VobSub index file, v7 (do not modify this line!)\nsize: 720x480\n\nid: de, index: 0\n";
        assert_eq!(index_start("size: 720x480\r\n", "de"), expected);
        let with_header = format!("{INDEX_HEADER}size: 720x480\n\0");
        assert_eq!(index_start(&with_header, "de"), expected);
        assert_eq!(
            index_line(3_723_045_999_999, 0x1_2800),
            "timestamp: 01:02:03:045, filepos: 000012800\n"
        );
    }

    #[test]
    fn languages_have_two_letters() {
        let langs = Tables::builtin();
        let code = |elements: Vec<Element>| {
            language_code(&Element::master(ids::TRACK_ENTRY, elements), &langs)
        };
        let legacy = |code: &str| Element::text(ids::LANGUAGE, code);
        assert_eq!(code(vec![legacy("ger")]), "de");
        assert_eq!(
            code(vec![
                legacy("ger"),
                Element::text(ids::LANGUAGE_BCP47, "pt-BR")
            ]),
            "pt"
        );
        assert_eq!(code(vec![]), "en");
        assert_eq!(code(vec![legacy("und")]), "--");
    }
}
