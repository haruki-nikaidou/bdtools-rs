//! AV1. What is stored follows `libavformat/av1.c` of FFmpeg (LGPL-2.1-or-later).

use std::io::Cursor;

use bytes::Bytes;
use scuffle_av1::seq::SequenceHeaderObu;
use scuffle_av1::{AV1CodecConfigurationRecord, ObuHeader, ObuType};

use super::{
    AvPacket, Codec, Output, Packetizer, PacketizerOptions, SideData, boxed, entry, invalid,
};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;

pub(super) fn create(
    info: &AvStreamInfo,
    opts: &PacketizerOptions,
) -> Result<Box<dyn Packetizer>, Error> {
    let mut out = Output::incomplete(info, entry::video(info, opts, "V_AV1"));
    look_for_headers(&info.extradata, &mut out)?;
    boxed(out, Av1)
}

struct Av1;

impl Codec for Av1 {
    fn push(&mut self, mut packet: AvPacket, out: &mut Output) -> Result<(), Error> {
        if !out.ready {
            if let Some(extradata) = packet.side_data(SideData::NewExtraData) {
                look_for_headers(extradata, out)?;
            }
            look_for_headers(&packet.data, out)?;
        }
        packet.data = stored_units(packet.data)?;
        if !packet.data.is_empty() {
            out.push(packet);
        }
        Ok(())
    }
}

/// Completes the entry when `data` is a configuration record or units with a sequence header.
fn look_for_headers(data: &[u8], out: &mut Output) -> Result<(), Error> {
    if out.ready {
        return Ok(());
    }
    let record = if data.first().is_some_and(|byte| byte & 0x80 != 0) {
        Some(data.to_vec())
    } else {
        configuration_record(data)?
    };
    if let Some(record) = record {
        out.set_private(record);
        out.ready = true;
    }
    Ok(())
}

/// An OBU, "open bitstream unit".
struct Unit<'a> {
    header: ObuHeader,
    header_len: usize,
    /// The unit with its header.
    data: &'a [u8],
}

impl Unit<'_> {
    /// Appends the unit; every stored unit needs a size field, but the last one in a packet may
    /// lack it.
    fn write(&self, out: &mut Vec<u8>) {
        const HAS_SIZE: u8 = 0x02;
        if self.header.size.is_some() {
            out.extend_from_slice(self.data);
            return;
        }
        let (header, payload) = self.data.split_at(self.header_len);
        out.push(header[0] | HAS_SIZE);
        out.extend_from_slice(&header[1..]);
        // leb128()
        let mut len = payload.len();
        while len >= 0x80 {
            out.push((len & 0x7F) as u8 | 0x80);
            len >>= 7;
        }
        out.push(len as u8);
        out.extend_from_slice(payload);
    }

    /// Matroska leaves out units without a meaning for one track and redundant ones.
    fn is_stored(&self) -> bool {
        !matches!(
            self.header.obu_type,
            ObuType::TemporalDelimiter
                | ObuType::RedundantFrameHeader
                | ObuType::TileList
                | ObuType::Padding
        )
    }
}

fn units(mut data: &[u8]) -> impl Iterator<Item = Result<Unit<'_>, Error>> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let unit = first_unit(data);
        data = unit.as_ref().map_or(&[], |unit| &data[unit.data.len()..]);
        Some(unit.ok_or_else(|| invalid("AV1 unit")))
    })
}

fn first_unit(data: &[u8]) -> Option<Unit<'_>> {
    let mut cursor = Cursor::new(data);
    let header = ObuHeader::parse(&mut cursor).ok()?;
    let header_len = usize::try_from(cursor.position()).ok()?;
    let len = match header.size {
        Some(size) => header_len.checked_add(usize::try_from(size).ok()?)?,
        None => data.len(),
    };
    Some(Unit {
        header,
        header_len,
        data: data.get(..len)?,
    })
}

/// The units of a packet that belong into the file.
fn stored_units(data: Vec<u8>) -> Result<Vec<u8>, Error> {
    let mut changed = false;
    for unit in units(&data) {
        let unit = unit?;
        changed |= !unit.is_stored() || unit.header.size.is_none();
    }
    if !changed {
        return Ok(data);
    }
    let mut out = Vec::with_capacity(data.len() + 8);
    for unit in units(&data) {
        let unit = unit?;
        if unit.is_stored() {
            unit.write(&mut out);
        }
    }
    Ok(out)
}

/// The `AV1CodecConfigurationRecord` with the sequence header and the metadata of the units;
/// `None` when they have no sequence header.
fn configuration_record(data: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    let mut sequence = None;
    let mut sequence_unit = Vec::new();
    let mut metadata = Vec::new();
    for unit in units(data) {
        let unit = unit?;
        match unit.header.obu_type {
            ObuType::SequenceHeader if sequence.is_none() => {
                let mut payload = Cursor::new(&unit.data[unit.header_len..]);
                let header = SequenceHeaderObu::parse(unit.header, &mut payload)
                    .map_err(|_| invalid("AV1 sequence header"))?;
                sequence = Some(header);
                unit.write(&mut sequence_unit);
            }
            ObuType::Metadata => unit.write(&mut metadata),
            _ => {}
        }
    }
    let Some(sequence) = sequence else {
        return Ok(None);
    };
    let level = sequence
        .operating_points
        .first()
        .ok_or_else(|| invalid("AV1 sequence header"))?;
    let color = &sequence.color_config;
    sequence_unit.extend_from_slice(&metadata);
    let record = AV1CodecConfigurationRecord {
        seq_profile: sequence.seq_profile,
        seq_level_idx_0: level.seq_level_idx,
        seq_tier_0: level.seq_tier,
        high_bitdepth: color.bit_depth > 8,
        twelve_bit: color.bit_depth == 12,
        monochrome: color.mono_chrome,
        chroma_subsampling_x: color.subsampling_x,
        chroma_subsampling_y: color.subsampling_y,
        chroma_sample_position: color.chroma_sample_position,
        hdr_wcg_idc: 0,
        initial_presentation_delay_minus_one: None,
        config_obu: Bytes::from(sequence_unit),
    };
    let mut out = Vec::new();
    record.mux(&mut out)?;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::track;
    use crate::packetizer::testing::{packet, video_info};
    use ffmpeg_next::codec::Id;

    /// The sequence header of libaom for 320x240 with 8 bits.
    const SEQUENCE: [u8; 13] = [
        0x0A, 0x0B, 0x00, 0x00, 0x00, 0x04, 0x3C, 0xFF, 0xBC, 0xDA, 0xF9, 0x00, 0x40,
    ];
    const DELIMITER: [u8; 2] = [0x12, 0];
    const METADATA: [u8; 4] = [0x2A, 2, 1, 0x80];
    const FRAME: [u8; 5] = [0x32, 3, 7, 8, 9];
    const PADDING: [u8; 3] = [0x7A, 1, 0x80];

    fn create_with(extradata: Vec<u8>) -> Box<dyn Packetizer> {
        let mut info = video_info(Id::AV1);
        info.extradata = extradata;
        create(&info, &PacketizerOptions::default()).unwrap()
    }

    fn private(packetizer: &dyn Packetizer) -> Option<Vec<u8>> {
        let entry = packetizer.entry()?;
        track::codec_private(&entry).map(<[u8]>::to_vec)
    }

    #[test]
    fn the_record_is_built_from_the_sequence_header() {
        let packetizer = create_with([&SEQUENCE[..], &METADATA].concat());
        let expected = [&[0x81, 0, 0x0C, 0][..], &SEQUENCE, &METADATA].concat();
        assert_eq!(private(&*packetizer), Some(expected.clone()));
        assert_eq!(private(&*create_with(expected.clone())), Some(expected));
    }

    #[test]
    fn delimiters_and_padding_are_left_out() {
        let mut packetizer = create_with(Vec::new());
        assert_eq!(packetizer.entry(), None);
        let data = [&DELIMITER[..], &SEQUENCE, &PADDING, &FRAME].concat();
        packetizer.push(packet(data, 0)).unwrap();
        assert!(private(&*packetizer).is_some());
        let expected = [&SEQUENCE[..], &FRAME].concat();
        assert_eq!(packetizer.pop().unwrap().1.data, expected);

        packetizer.push(packet(DELIMITER, 40)).unwrap();
        assert_eq!(packetizer.pop(), None);
    }

    #[test]
    fn a_missing_size_field_is_added() {
        let mut packetizer = create_with(SEQUENCE.to_vec());
        // A frame with an extension header; the last unit goes to the end of the packet.
        let payload = vec![5; 200];
        let data = [&FRAME[..], &[0x34, 0x08], &payload].concat();
        packetizer.push(packet(data, 0)).unwrap();
        let expected = [&FRAME[..], &[0x36, 0x08, 0xC8, 0x01], &payload].concat();
        assert_eq!(packetizer.pop().unwrap().1.data, expected);
    }

    #[test]
    fn broken_units_are_an_error() {
        let mut packetizer = create_with(SEQUENCE.to_vec());
        assert!(packetizer.push(packet([0x32, 9, 1], 0)).is_err());
        assert!(packetizer.push(packet([0xFF], 0)).is_err());
        let mut info = video_info(Id::AV1);
        info.extradata = vec![0x0A, 1, 0];
        assert!(create(&info, &PacketizerOptions::default()).is_err());
    }
}
