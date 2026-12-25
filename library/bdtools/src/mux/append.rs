//! Appending inputs: which track goes on in which one, and whether it can.

use super::options::MergeJob;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::track;
use crate::matroska::writer::Frame;

/// The chain of every input. An appended input is in the chain of the one before it.
pub(super) fn chains(job: &MergeJob) -> Result<Vec<usize>, Error> {
    let mut chains: Vec<usize> = Vec::with_capacity(job.inputs.len());
    for input in &job.inputs {
        let chain = match (chains.last(), input.append) {
            (None, true) => {
                return Err(Error::Invalid(
                    "the first input cannot be appended: there is nothing before it".into(),
                ));
            }
            (None, false) => 0,
            (Some(&last), true) => last,
            (Some(&last), false) => last + 1,
        };
        chains.push(chain);
    }
    for mapping in &job.append_to {
        let (src, dst) = (mapping.src_input, mapping.dst_input);
        let is_appended = job.inputs.get(src).is_some_and(|input| input.append);
        if !is_appended {
            return Err(Error::Invalid(format!(
                "track {} of input {src} cannot be mapped: the input is not appended",
                mapping.src_tid
            )));
        }
        if dst >= src || chains[dst] != chains[src] {
            return Err(Error::Invalid(format!(
                "input {src} is not appended to input {dst}"
            )));
        }
    }
    Ok(chains)
}

/// The input and the track ID that a track of an appended input goes on.
pub(super) fn destination(job: &MergeJob, input: usize, tid: u64) -> (usize, u64) {
    let mut mappings = job.append_to.iter();
    let mapping = mappings.find(|mapping| (mapping.src_input, mapping.src_tid) == (input, tid));
    mapping.map_or((input - 1, tid), |mapping| {
        (mapping.dst_input, mapping.dst_tid)
    })
}

/// How the settings of the codec go on in an appended track.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Settings {
    Same,
    /// They differ from those in the TrackEntry, so they have to be in the frames.
    InFrames(ParameterSets),
}

/// Compares the TrackEntry of an appended track with the one it goes on. The error is the reason
/// why that is not possible. `changed` tells that a track in between had other settings, which are
/// in effect until they are replaced.
pub(super) fn compare(dst: &Element, src: &Element, changed: bool) -> Result<Settings, String> {
    let codec = track::codec_id(dst);
    if codec != track::codec_id(src) {
        return Err("the codecs differ".to_owned());
    }
    if track::pixel_dimensions(dst) != track::pixel_dimensions(src) {
        return Err("the sizes of the pictures differ".to_owned());
    }
    if track::sampling_frequency(dst) != track::sampling_frequency(src) {
        return Err("the sampling frequencies differ".to_owned());
    }
    if track::channels(dst) != track::channels(src) {
        return Err("the numbers of channels differ".to_owned());
    }
    let (dst, src) = (track::codec_private(dst), track::codec_private(src));
    if dst == src && !changed {
        return Ok(Settings::Same);
    }
    let codec = match codec {
        "V_MPEG4/ISO/AVC" => Codec::Avc,
        "V_MPEGH/ISO/HEVC" => Codec::Hevc,
        _ => return Err("the settings of the codec (CodecPrivate) differ".to_owned()),
    };
    let parse = |private: Option<&[u8]>| private.and_then(|private| codec.parse(private));
    let (Some(dst), Some(src)) = (parse(dst), parse(src)) else {
        return Err("the settings of the codec (CodecPrivate) are damaged".to_owned());
    };
    Ok(Settings::InFrames(ParameterSets {
        nals: src.nals,
        codec,
        src_width: src.width,
        dst_width: dst.width,
    }))
}

/// The settings of an appended AVC or HEVC track. They go in front of its keyframes, so that a
/// decoder has them wherever it starts.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ParameterSets {
    nals: Vec<Vec<u8>>,
    codec: Codec,
    /// The number of bytes in front of a NAL unit that give its length.
    src_width: usize,
    dst_width: usize,
}

impl ParameterSets {
    /// Puts the settings into a keyframe and adjusts the lengths of the NAL units.
    pub fn apply(&self, frame: &mut Frame) -> Result<(), Error> {
        if !frame.keyframe && self.src_width == self.dst_width {
            return Ok(());
        }
        let nals = split_nals(&frame.data, self.src_width);
        let data = nals.and_then(|nals| {
            let mut nals = nals.as_slice();
            let mut data = Vec::with_capacity(frame.data.len());
            if frame.keyframe {
                if let Some((first, rest)) = nals.split_first()
                    && self.codec.is_delimiter(first)
                {
                    push_nal(&mut data, first, self.dst_width)?;
                    nals = rest;
                }
                for nal in &self.nals {
                    push_nal(&mut data, nal, self.dst_width)?;
                }
            }
            for nal in nals {
                push_nal(&mut data, nal, self.dst_width)?;
            }
            Some(data)
        });
        frame.data = data.ok_or_else(|| {
            Error::Invalid("a frame of an appended video track cannot be adjusted".to_owned())
        })?;
        Ok(())
    }
}

/// A codec whose settings can be in the frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    Avc,
    Hevc,
}

impl Codec {
    /// Reads the CodecPrivate.
    fn parse(self, private: &[u8]) -> Option<Configuration> {
        match self {
            Self::Avc => parse_avcc(private),
            Self::Hevc => parse_hvcc(private),
        }
    }

    /// Whether a NAL unit is an access unit delimiter, which has to stay the first one.
    fn is_delimiter(self, nal: &[u8]) -> bool {
        nal.first().is_some_and(|byte| match self {
            Self::Avc => byte & 0x1F == 9,
            Self::Hevc => byte >> 1 & 0x3F == 35,
        })
    }
}

fn split_nals(mut data: &[u8], width: usize) -> Option<Vec<&[u8]>> {
    let mut nals = Vec::new();
    while !data.is_empty() {
        let len = take(&mut data, width)?;
        let len = len
            .iter()
            .fold(0, |len, &byte| len << 8 | usize::from(byte));
        nals.push(take(&mut data, len)?);
    }
    Some(nals)
}

/// Appends a NAL unit with its length; `None` when the length does not fit.
fn push_nal(out: &mut Vec<u8>, nal: &[u8], width: usize) -> Option<()> {
    let len = u32::try_from(nal.len()).ok()?.to_be_bytes();
    let (unused, len) = len.split_at(len.len() - width);
    if unused.iter().any(|&byte| byte != 0) {
        return None;
    }
    out.extend_from_slice(len);
    out.extend_from_slice(nal);
    Some(())
}

/// What an avcC or hvcC record says.
struct Configuration {
    width: usize,
    nals: Vec<Vec<u8>>,
}

/// Reads an AVCDecoderConfigurationRecord (ISO/IEC 14496-15, 5.3.3.1).
fn parse_avcc(mut data: &[u8]) -> Option<Configuration> {
    let head = take(&mut data, 6)?;
    let mut nals = Vec::new();
    for _ in 0..head[5] & 0x1F {
        nals.push(take_nal(&mut data)?);
    }
    for _ in 0..take(&mut data, 1)?[0] {
        nals.push(take_nal(&mut data)?);
    }
    Some(Configuration {
        width: usize::from(head[4] & 3) + 1,
        nals,
    })
}

/// Reads an HEVCDecoderConfigurationRecord (ISO/IEC 14496-15, 8.3.3.1).
fn parse_hvcc(mut data: &[u8]) -> Option<Configuration> {
    let head = take(&mut data, 23)?;
    let mut nals = Vec::new();
    for _ in 0..head[22] {
        let array = take(&mut data, 3)?;
        for _ in 0..u16::from_be_bytes([array[1], array[2]]) {
            nals.push(take_nal(&mut data)?);
        }
    }
    Some(Configuration {
        width: usize::from(head[21] & 3) + 1,
        nals,
    })
}

fn take_nal(data: &mut &[u8]) -> Option<Vec<u8>> {
    let len = take(data, 2)?;
    let len = u16::from_be_bytes([len[0], len[1]]);
    take(data, usize::from(len)).map(<[u8]>::to_vec)
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    data.split_off(..len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::schema::ids;
    use crate::mux::options::{AppendMapping, InputSpec};

    const AVC: &str = "V_MPEG4/ISO/AVC";
    const HEVC: &str = "V_MPEGH/ISO/HEVC";

    fn job(appended: &[bool], append_to: &[(usize, u64, usize, u64)]) -> MergeJob {
        let inputs = appended.iter().map(|&append| InputSpec {
            append,
            ..InputSpec::default()
        });
        let mappings = append_to
            .iter()
            .map(|&(src_input, src_tid, dst_input, dst_tid)| AppendMapping {
                src_input,
                src_tid,
                dst_input,
                dst_tid,
            });
        MergeJob {
            inputs: inputs.collect(),
            append_to: mappings.collect(),
            ..MergeJob::default()
        }
    }

    #[test]
    fn appended_inputs_form_chains() {
        let all = [false, true, true, false, true];
        assert_eq!(chains(&job(&all, &[])).unwrap(), [0, 0, 0, 1, 1]);
        assert!(chains(&job(&[], &[])).unwrap().is_empty());
        assert!(chains(&job(&[true], &[])).is_err());
        let mapped = job(&all, &[(2, 1, 1, 5), (2, 0, 0, 3)]);
        assert!(chains(&mapped).is_ok());
        assert_eq!(destination(&mapped, 2, 1), (1, 5));
        assert_eq!(destination(&mapped, 2, 0), (0, 3));
        assert_eq!(destination(&mapped, 2, 7), (1, 7));
        // Not appended, no such input, another chain, a later input.
        for mapping in [(3, 0, 2, 0), (9, 0, 0, 0), (4, 0, 0, 0), (1, 0, 2, 0)] {
            assert!(chains(&job(&all, &[mapping])).is_err(), "{mapping:?}");
        }
    }

    fn video(codec: &str, width: u64, private: &[u8]) -> Element {
        let size = [(ids::PIXEL_WIDTH, width), (ids::PIXEL_HEIGHT, 2)];
        let size = size.map(|(id, value)| Element::uint(id, value));
        Element::master(
            ids::TRACK_ENTRY,
            vec![
                Element::text(ids::CODEC_ID, codec),
                Element::binary(ids::CODEC_PRIVATE, private),
                Element::master(ids::VIDEO, size.to_vec()),
            ],
        )
    }

    fn frame(keyframe: bool, data: &[u8]) -> Frame {
        Frame {
            track: 0,
            timestamp: 0,
            duration: None,
            keyframe,
            discardable: false,
            data: data.to_vec(),
            additions: Vec::new(),
            discard_padding: None,
            codec_state: None,
        }
    }

    /// One SPS (`67 sps`), one PPS (`68 01`) and lengths of `width` bytes.
    fn avcc(width: u8, sps: u8) -> Vec<u8> {
        vec![
            1,
            77,
            0,
            30,
            0xFC | (width - 1),
            0xE1,
            0,
            2,
            0x67,
            sps,
            1,
            0,
            2,
            0x68,
            1,
        ]
    }

    #[test]
    fn tracks_must_be_alike() {
        let dst = video("V_VP9", 2, &[1]);
        assert_eq!(compare(&dst, &dst, false), Ok(Settings::Same));
        for (src, reason) in [
            (video("V_VP8", 2, &[1]), "codecs"),
            (video("V_VP9", 4, &[1]), "pictures"),
            (video("V_VP9", 2, &[2]), "CodecPrivate"),
        ] {
            let error = compare(&dst, &src, false).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        let audio = |frequency, channels| {
            let audio = vec![
                Element::float(ids::SAMPLING_FREQUENCY, frequency),
                Element::uint(ids::CHANNELS, channels),
            ];
            Element::master(ids::TRACK_ENTRY, vec![Element::master(ids::AUDIO, audio)])
        };
        let dst = audio(48000.0, 2);
        assert!(compare(&dst, &audio(48000.0, 2), false).is_ok());
        assert!(compare(&dst, &audio(44100.0, 2), false).is_err());
        assert!(compare(&dst, &audio(48000.0, 6), false).is_err());
        // Damaged settings.
        let damaged = video(AVC, 2, &avcc(4, 1)[..9]);
        assert!(compare(&video(AVC, 2, &avcc(4, 1)), &damaged, false).is_err());
    }

    fn sets(dst: &Element, src: &Element, changed: bool) -> ParameterSets {
        match compare(dst, src, changed) {
            Ok(Settings::InFrames(sets)) => sets,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn other_settings_go_in_front_of_keyframes() {
        let dst = video(AVC, 2, &avcc(4, 1));
        let sets = sets(&dst, &video(AVC, 2, &avcc(2, 7)), false);
        let apply = |keyframe, data: &[u8]| {
            let mut frame = frame(keyframe, data);
            sets.apply(&mut frame).map(|()| frame.data)
        };
        // The lengths get the width of the first track.
        assert_eq!(apply(false, &[0, 1, 0x41]).unwrap(), [0, 0, 0, 1, 0x41]);
        assert_eq!(
            apply(true, &[0, 1, 0x65]).unwrap(),
            [0, 0, 0, 2, 0x67, 7, 0, 0, 0, 2, 0x68, 1, 0, 0, 0, 1, 0x65]
        );
        // An access unit delimiter stays in front.
        assert_eq!(
            apply(true, &[0, 1, 9, 0, 1, 0x65]).unwrap(),
            [
                0, 0, 0, 1, 9, 0, 0, 0, 2, 0x67, 7, 0, 0, 0, 2, 0x68, 1, 0, 0, 0, 1, 0x65
            ]
        );
        assert!(apply(true, &[0, 5, 0x65]).is_err());
    }

    #[test]
    fn the_first_settings_are_repeated_after_other_ones() {
        let dst = video(AVC, 2, &avcc(4, 1));
        assert_eq!(compare(&dst, &dst, false), Ok(Settings::Same));
        let sets = sets(&dst, &dst, true);
        assert_eq!(sets.nals, [[0x67, 1], [0x68, 1]]);
        let mut delta = frame(false, &[9, 9]);
        sets.apply(&mut delta).unwrap();
        assert_eq!(delta.data, [9, 9]);
    }

    #[test]
    fn hevc_settings_have_arrays() {
        let hvcc = |vps: u8| {
            let mut data = vec![0; 21];
            data.extend([3, 2, 0x20, 0, 1, 0, 2, 0x40, vps, 0x22, 0, 2]);
            data.extend([0, 1, 0x44, 0, 1, 0x45]);
            data
        };
        let sets = sets(&video(HEVC, 2, &hvcc(1)), &video(HEVC, 2, &hvcc(2)), false);
        assert_eq!(sets.nals, [vec![0x40, 2], vec![0x44], vec![0x45]]);
        assert_eq!((sets.src_width, sets.dst_width), (4, 4));
        let mut key = frame(true, &[0, 0, 0, 1, 0x46, 0, 0, 0, 1, 0x26]);
        sets.apply(&mut key).unwrap();
        assert_eq!(key.data[..11], [0, 0, 0, 1, 0x46, 0, 0, 0, 2, 0x40, 2]);
    }
}
