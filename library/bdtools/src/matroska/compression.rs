//! ContentEncodings: how the frames and the CodecPrivate of a track are compressed.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;

const SCOPE_FRAMES: u64 = 1;
const SCOPE_CODEC_PRIVATE: u64 = 2;
const TYPE_COMPRESSION: u64 = 0;
const ALGO_ZLIB: u64 = 0;
const ALGO_HEADER_STRIPPING: u64 = 3;

/// A supported ContentCompAlgo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Algorithm {
    Zlib,
    /// The bytes that every frame starts with and that are not stored.
    HeaderStripping(Vec<u8>),
}

/// One ContentEncoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentEncoding {
    pub algorithm: Algorithm,
    /// It applies to the frames of the track.
    pub frames: bool,
    /// It applies to the CodecPrivate.
    pub codec_private: bool,
}

/// The ContentEncodings of a TrackEntry in the order they were applied when the file was written;
/// empty when the track is stored as it is. Encryption and other compression algorithms are
/// [`Error::Unsupported`].
pub fn content_encodings(entry: &Element) -> Result<Vec<ContentEncoding>, Error> {
    let mut encodings = Vec::new();
    for encodings_element in entry.find_all(ids::CONTENT_ENCODINGS) {
        for encoding in encodings_element.find_all(ids::CONTENT_ENCODING) {
            let order = encoding.uint_of(ids::CONTENT_ENCODING_ORDER).unwrap_or(0);
            encodings.push((order, content_encoding(encoding)?));
        }
    }
    encodings.sort_by_key(|&(order, _)| order);
    Ok(encodings
        .into_iter()
        .map(|(_, encoding)| encoding)
        .collect())
}

fn content_encoding(encoding: &Element) -> Result<ContentEncoding, Error> {
    let kind = encoding
        .uint_of(ids::CONTENT_ENCODING_TYPE)
        .unwrap_or(TYPE_COMPRESSION);
    if kind != TYPE_COMPRESSION || encoding.find(ids::CONTENT_ENCRYPTION).is_some() {
        return Err(Error::Unsupported("encrypted track".into()));
    }
    let scope = encoding
        .uint_of(ids::CONTENT_ENCODING_SCOPE)
        .unwrap_or(SCOPE_FRAMES);
    if scope & !(SCOPE_FRAMES | SCOPE_CODEC_PRIVATE) != 0 {
        return Err(Error::Unsupported(format!(
            "content encoding scope {scope}"
        )));
    }
    let compression = encoding.find(ids::CONTENT_COMPRESSION);
    let algorithm = match compression
        .and_then(|compression| compression.uint_of(ids::CONTENT_COMP_ALGO))
        .unwrap_or(ALGO_ZLIB)
    {
        ALGO_ZLIB => Algorithm::Zlib,
        ALGO_HEADER_STRIPPING => Algorithm::HeaderStripping(
            compression
                .and_then(|compression| compression.binary_of(ids::CONTENT_COMP_SETTINGS))
                .unwrap_or_default()
                .to_vec(),
        ),
        other => {
            return Err(Error::Unsupported(format!(
                "content compression algorithm {other}"
            )));
        }
    };
    Ok(ContentEncoding {
        algorithm,
        frames: scope & SCOPE_FRAMES != 0,
        codec_private: scope & SCOPE_CODEC_PRIVATE != 0,
    })
}

/// Restores the original bytes of a stored frame.
pub fn decode_frame(encodings: &[ContentEncoding], mut frame: Vec<u8>) -> Result<Vec<u8>, Error> {
    for encoding in encodings.iter().rev().filter(|encoding| encoding.frames) {
        frame = decode(&encoding.algorithm, frame)?;
    }
    Ok(frame)
}

/// Restores the original bytes of a stored CodecPrivate.
pub fn decode_codec_private(
    encodings: &[ContentEncoding],
    mut data: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    for encoding in encodings.iter().rev() {
        if encoding.codec_private {
            data = decode(&encoding.algorithm, data)?;
        }
    }
    Ok(data)
}

/// The bytes to store for a frame. A frame that does not start with the bytes that header
/// stripping leaves out is [`Error::Invalid`].
pub fn encode_frame(encodings: &[ContentEncoding], mut frame: Vec<u8>) -> Result<Vec<u8>, Error> {
    for encoding in encodings.iter().filter(|encoding| encoding.frames) {
        frame = encode(&encoding.algorithm, frame)?;
    }
    Ok(frame)
}

fn decode(algorithm: &Algorithm, mut data: Vec<u8>) -> Result<Vec<u8>, Error> {
    match algorithm {
        Algorithm::Zlib => {
            let mut out = Vec::with_capacity(2 * data.len());
            ZlibDecoder::new(data.as_slice())
                .read_to_end(&mut out)
                .map_err(|err| Error::Matroska(format!("damaged zlib data: {err}")))?;
            Ok(out)
        }
        Algorithm::HeaderStripping(header) => {
            data.splice(..0, header.iter().copied());
            Ok(data)
        }
    }
}

fn encode(algorithm: &Algorithm, mut data: Vec<u8>) -> Result<Vec<u8>, Error> {
    match algorithm {
        Algorithm::Zlib => {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&data)?;
            Ok(encoder.finish()?)
        }
        Algorithm::HeaderStripping(header) => {
            if !data.starts_with(header) {
                return Err(Error::Invalid(
                    "a frame does not start with the stripped header".into(),
                ));
            }
            data.drain(..header.len());
            Ok(data)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoding(children: Vec<Element>) -> Element {
        Element::master(ids::CONTENT_ENCODING, children)
    }

    fn entry(encodings: Vec<Element>) -> Element {
        Element::master(
            ids::TRACK_ENTRY,
            vec![Element::master(ids::CONTENT_ENCODINGS, encodings)],
        )
    }

    fn header_stripping(header: &[u8]) -> Element {
        Element::master(
            ids::CONTENT_COMPRESSION,
            vec![
                Element::uint(ids::CONTENT_COMP_ALGO, 3),
                Element::binary(ids::CONTENT_COMP_SETTINGS, header),
            ],
        )
    }

    #[test]
    fn encodings_are_undone_in_reverse_order() {
        // Stored out of order: zlib came second and also covers the CodecPrivate.
        let entry = entry(vec![
            encoding(vec![
                Element::uint(ids::CONTENT_ENCODING_ORDER, 1),
                Element::uint(ids::CONTENT_ENCODING_SCOPE, 3),
            ]),
            encoding(vec![header_stripping(&[0x0B, 0x77])]),
        ]);
        let encodings = content_encodings(&entry).unwrap();
        let frame = [&[0x0B, 0x77][..], &[5; 100]].concat();
        let stored = encode_frame(&encodings, frame.clone()).unwrap();
        // Zlib is the outer layer: its header is visible.
        assert_eq!(stored[0], 0x78);
        assert_eq!(decode_frame(&encodings, stored.clone()).unwrap(), frame);
        assert_eq!(
            decode_codec_private(&encodings, stored).unwrap(),
            frame[2..]
        );
    }

    #[test]
    fn a_frame_without_the_stripped_header_is_refused() {
        let encodings = content_encodings(&entry(vec![encoding(vec![header_stripping(b"ab")])]));
        assert!(encode_frame(&encodings.unwrap(), b"xb".to_vec()).is_err());
    }

    #[test]
    fn damaged_zlib_data_is_an_error() {
        let encodings = content_encodings(&entry(vec![encoding(vec![])])).unwrap();
        let mut stored = encode_frame(&encodings, vec![7; 50]).unwrap();
        stored.truncate(stored.len() - 5);
        assert!(decode_frame(&encodings, stored).is_err());
    }

    #[test]
    fn encryption_and_other_algorithms_are_unsupported() {
        let bzip2 = Element::master(
            ids::CONTENT_COMPRESSION,
            vec![Element::uint(ids::CONTENT_COMP_ALGO, 1)],
        );
        let encryption = Element::master(ids::CONTENT_ENCRYPTION, vec![]);
        for children in [
            vec![Element::uint(ids::CONTENT_ENCODING_TYPE, 1), encryption],
            vec![bzip2],
        ] {
            let result = content_encodings(&entry(vec![encoding(children)]));
            assert!(matches!(result, Err(Error::Unsupported(_))));
        }
    }
}
