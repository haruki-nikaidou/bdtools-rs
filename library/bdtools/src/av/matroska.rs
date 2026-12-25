//! How the Matroska demuxer of FFmpeg numbers its streams.

use crate::ebml::Element;
use crate::matroska::schema::ids;
use crate::matroska::track;

const METADATA_TRACK: u64 = 33;

/// The index of the libavformat stream of every TrackEntry in `tracks`; `None` for the entries
/// that the demuxer leaves out.
///
/// The demuxer adds a stream for each entry it accepts, in order, and does not tell the
/// TrackNumber. The rules are those of `matroska_parse_tracks` in libavformat/matroskadec.c.
pub fn stream_indices(tracks: &Element) -> Vec<Option<usize>> {
    let mut next = 0;
    let mut indices = Vec::new();
    for entry in track::entries(tracks) {
        let prefixes: &[char] = match entry.uint_of(ids::TRACK_TYPE) {
            Some(1) => &['V'],
            Some(2) => &['A'],
            Some(17 | METADATA_TRACK) => &['S', 'D'],
            _ => &[],
        };
        let is_stream = track::codec_id(entry).starts_with(prefixes);
        indices.push(is_stream.then_some(next));
        next += usize::from(is_stream);
    }
    indices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_the_demuxer_skips_have_no_stream() {
        let entry = |track_type, codec_id| {
            Element::master(
                ids::TRACK_ENTRY,
                vec![
                    Element::uint(ids::TRACK_TYPE, track_type),
                    Element::text(ids::CODEC_ID, codec_id),
                ],
            )
        };
        let tracks = Element::master(
            ids::TRACKS,
            vec![
                entry(18, "B_VOBBTN"),
                entry(1, "V_VP9"),
                entry(2, "V_VP9"),
                entry(1, ""),
                entry(17, "S_TEXT/UTF8"),
                entry(33, "D_WEBVTT/METADATA"),
                entry(2, "A_UNKNOWN"),
            ],
        );
        assert_eq!(
            stream_indices(&tracks),
            [None, Some(0), None, None, Some(1), Some(2), Some(3)]
        );
    }
}
