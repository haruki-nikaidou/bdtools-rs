//! H.264 / AVC.

use super::nal::{self, BitReader, ParameterSets};
use super::order::H264Order;
use super::{AvPacket, Codec, Output, Packetizer, PacketizerOptions, boxed, entry, invalid};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

pub(super) const SPS: u8 = 7;
pub(super) const PPS: u8 = 8;
const SPS_EXTENSION: u8 = 13;

pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::video(info, opts, "V_MPEG4/ISO/AVC");
    if info.extradata.first() == Some(&1) {
        // The packets already have length fields, of the size that the record says.
        let mut out = Output::new(info, entry);
        out.set_private(info.extradata.clone());
        return boxed(out, H264::default());
    }
    let mut out = Output::incomplete(info, entry);
    let mut sets = ParameterSets::default();
    look_for_headers(&mut sets, &info.extradata, &mut out)?;
    let mut order = H264Order::default();
    order.read(&info.extradata);
    let sets = Some(sets);
    boxed(out, H264 { sets, order })
}

#[derive(Default)]
struct H264 {
    /// The parameter sets found so far; `None` when the stream is not a byte stream.
    sets: Option<ParameterSets>,
    order: H264Order,
}

impl Codec for H264 {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        let mut picture = None;
        if let Some(sets) = &mut self.sets {
            if !out.ready {
                look_for_headers(sets, &packet.data, out)?;
            }
            if out.is_reordering(&packet) {
                picture = self.order.read(&packet.data);
            }
            packet.data = nal::to_length_prefixed(&packet.data, is_stored);
        }
        if !packet.data.is_empty() {
            out.push_picture(packet, picture);
        }
        Ok(())
    }
}

/// Completes the entry when `data` brings the last missing parameter set.
fn look_for_headers(sets: &mut ParameterSets, data: &[u8], out: &mut Output) -> Result<(), Error> {
    sets.collect(data, |unit| {
        matches!(unit_type(unit), SPS | PPS | SPS_EXTENSION)
    });
    let has = |wanted| sets.units().any(|unit| unit_type(unit) == wanted);
    if has(SPS) && has(PPS) {
        let record = configuration_record(sets).ok_or_else(|| invalid("H.264 parameter sets"))?;
        out.set_private(record);
        out.ready = true;
    }
    Ok(())
}

pub(super) fn unit_type(unit: &[u8]) -> u8 {
    unit[0] & 0x1F
}

/// Matroska leaves out access unit delimiters, the ends of sequences and streams, and filler
/// data.
fn is_stored(unit: &[u8]) -> bool {
    !matches!(unit_type(unit), 9..=12)
}

/// The `AVCDecoderConfigurationRecord` of ISO/IEC 14496-15 for units with 4 length bytes.
fn configuration_record(sets: &ParameterSets) -> Option<Vec<u8>> {
    let of_type = |wanted| sets.units().filter(move |unit| unit_type(unit) == wanted);
    let sps = of_type(SPS).next()?;
    let &[_, profile, compatibility, level] = sps.first_chunk()?;
    let mut record = vec![1, profile, compatibility, level, 0xFF];
    let mut append = |wanted, limit: usize, reserved: u8| {
        let count = of_type(wanted).count();
        record.push(reserved | u8::try_from(count).ok().filter(|_| count <= limit)?);
        of_type(wanted).try_for_each(|unit| nal::write_short_unit(&mut record, unit))
    };
    append(SPS, 0x1F, 0xE0)?;
    append(PPS, 0xFF, 0)?;
    if !matches!(profile, 66 | 77 | 88) {
        let format = SampleFormat::read(&mut BitReader::new(&nal::unescape(sps)))?;
        record.push(0xFC | format.chroma_format);
        record.push(0xF8 | format.luma_depth);
        record.push(0xF8 | format.chroma_depth);
        let count = of_type(SPS_EXTENSION).count();
        record.push(u8::try_from(count).ok()?);
        of_type(SPS_EXTENSION).try_for_each(|unit| nal::write_short_unit(&mut record, unit))?;
    }
    Some(record)
}

/// The start of a sequence parameter set.
pub(super) struct SampleFormat {
    pub sps_id: u32,
    /// Whether the profile has more fields than the first ones.
    pub is_high_profile: bool,
    pub chroma_format: u8,
    pub separate_planes: bool,
    /// Bits per sample above 8.
    luma_depth: u8,
    chroma_depth: u8,
}

impl SampleFormat {
    /// Reads up to the bit depths of a unit without emulation prevention bytes.
    pub(super) fn read(reader: &mut BitReader<'_>) -> Option<Self> {
        reader.skip(8)?;
        let profile = reader.byte(8)?;
        reader.skip(16)?;
        let mut format = Self {
            sps_id: reader.ue()?,
            is_high_profile: matches!(
                profile,
                44 | 83 | 86 | 100 | 110 | 118 | 122 | 128 | 134 | 138 | 139 | 244
            ),
            // Only high profiles can have something else than 4:2:0 with 8 bits.
            chroma_format: 1,
            separate_planes: false,
            luma_depth: 0,
            chroma_depth: 0,
        };
        if format.is_high_profile {
            let small = |value: u32, max| u8::try_from(value).ok().filter(|&value| value <= max);
            format.chroma_format = small(reader.ue()?, 3)?;
            format.separate_planes = format.chroma_format == 3 && reader.flag()?;
            format.luma_depth = small(reader.ue()?, 7)?;
            format.chroma_depth = small(reader.ue()?, 7)?;
        }
        Some(format)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::schema::ids;
    use crate::matroska::track;
    use crate::packetizer::testing::{annexb, packet, video_info};
    use ffmpeg_next::codec::Id;

    /// From x264: High profile, 320x240.
    const HIGH_SPS: [u8; 23] = [
        0x67, 0x64, 0x00, 0x0D, 0xAC, 0xD9, 0x41, 0x41, 0xFB, 0x01, 0x10, 0x00, 0x00, 0x3E, 0x90,
        0x00, 0x0B, 0xB8, 0x00, 0xF1, 0x42, 0x99, 0x60,
    ];
    const HIGH_PPS: [u8; 6] = [0x68, 0xEB, 0xE3, 0xCB, 0x22, 0xC0];

    fn create_with(extradata: Vec<u8>) -> Box<dyn Packetizer> {
        let mut info = video_info(Id::H264);
        info.extradata = extradata;
        create(&info, &PacketizerOptions::default()).unwrap()
    }

    fn private(packetizer: &dyn Packetizer) -> Option<Vec<u8>> {
        let entry = packetizer.entry()?;
        track::codec_private(&entry).map(<[u8]>::to_vec)
    }

    #[test]
    fn the_record_is_built_from_the_parameter_sets() {
        let packetizer = create_with(annexb(&[&HIGH_SPS, &HIGH_PPS]));
        let expected = [
            &[1, 0x64, 0, 0x0D, 0xFF, 0xE1, 0, 23][..],
            &HIGH_SPS,
            &[1, 0, 6],
            &HIGH_PPS,
            &[0xFD, 0xF8, 0xF8, 0],
        ]
        .concat();
        assert_eq!(private(&*packetizer), Some(expected));
        assert_eq!(packetizer.codec_id(), "V_MPEG4/ISO/AVC");
    }

    #[test]
    fn the_baseline_record_has_no_sample_format() {
        let sps = [0x67, 0x42, 0xC0, 0x1E, 0xD9];
        let packetizer = create_with(annexb(&[&sps, &[0x68, 0xCB], &sps, &[0x68, 0xCC]]));
        let expected = [
            1, 0x42, 0xC0, 0x1E, 0xFF, 0xE1, 0, 5, 0x67, 0x42, 0xC0, 0x1E, 0xD9, 2, 0, 2, 0x68,
            0xCB, 0, 2, 0x68, 0xCC,
        ];
        assert_eq!(private(&*packetizer), Some(expected.to_vec()));
    }

    #[test]
    fn sample_formats_other_than_the_usual_one_are_stored() {
        // High 4:2:2, then ue: id 0, chroma 2, luma 2, chroma depth 2.
        let sps = [0x67, 122, 0, 30, 0b1011_0110, 0b1110_0000];
        let sets = annexb(&[&sps, &[0x68, 1], &[0x6D, 5]]);
        let packetizer = create_with(sets);
        let record = private(&*packetizer).unwrap();
        assert!(record.ends_with(&[0xFE, 0xFA, 0xFA, 1, 0, 2, 0x6D, 5]));
    }

    #[test]
    fn headers_may_come_with_the_first_packet() {
        let mut packetizer = create_with(Vec::new());
        assert_eq!(packetizer.entry(), None);
        let data = annexb(&[&[9, 0xF0], &HIGH_SPS, &HIGH_PPS, &[0x65, 1, 2], &[12, 0xFF]]);
        packetizer.push(packet(data, 0)).unwrap();
        assert!(packetizer.entry().is_some());
        let (_, frame) = packetizer.pop().unwrap();
        // The delimiter and the filler data are gone.
        let expected = [
            &[0, 0, 0, 23][..],
            &HIGH_SPS,
            &[0, 0, 0, 6],
            &HIGH_PPS,
            &[0, 0, 0, 3, 0x65, 1, 2],
        ]
        .concat();
        assert_eq!(frame.data, expected);
        assert!(frame.keyframe);

        packetizer.push(packet(annexb(&[&[9, 0xF0]]), 40)).unwrap();
        assert_eq!(packetizer.pop(), None);
    }

    #[test]
    fn a_stream_with_a_record_is_not_changed() {
        let record = vec![1, 0x42, 0xC0, 0x1E, 0xFD, 0xE0, 0];
        let mut packetizer = create_with(record.clone());
        assert_eq!(private(&*packetizer), Some(record));
        // Units with a length field of 2 bytes; the first one is a delimiter.
        let data = vec![0, 2, 9, 0xF0, 0, 2, 0x65, 1];
        packetizer.push(packet(data.clone(), 0)).unwrap();
        assert_eq!(packetizer.pop().unwrap().1.data, data);
    }

    #[test]
    fn broken_parameter_sets_are_an_error() {
        let mut info = video_info(Id::H264);
        info.extradata = annexb(&[&[0x67, 100, 0, 30], &[0x68, 1]]);
        assert!(create(&info, &PacketizerOptions::default()).is_err());
        info.extradata = annexb(&[&[0x67], &[0x68]]);
        assert!(create(&info, &PacketizerOptions::default()).is_err());
    }

    #[test]
    fn the_entry_describes_the_video() {
        let packetizer = create_with(annexb(&[&HIGH_SPS, &HIGH_PPS]));
        let entry = packetizer.entry().unwrap();
        assert_eq!(track::pixel_dimensions(&entry), Some((320, 240)));
        assert_eq!(entry.uint_of(ids::DEFAULT_DURATION), Some(41_708_333));
    }
}
