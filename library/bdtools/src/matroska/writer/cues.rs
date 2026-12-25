//! Which blocks get a cue, and the Cues element. Nothing here does IO.

use super::CueMode;
use super::cluster::{PendingBlock, Track};
use crate::ebml::Element;
use crate::matroska::cues::Cue;
use crate::matroska::schema::ids;
use crate::matroska::track::TrackKind;

/// The cues for the blocks of one Cluster. `offsets` are the places of the blocks in the payload
/// of the Cluster, `cluster_position` is the place of the Cluster in the payload of the Segment.
pub(super) fn cluster_cues(
    blocks: &[PendingBlock],
    offsets: &[u64],
    tracks: &[Track],
    cluster_position: u64,
    timestamp_scale: u64,
) -> Vec<Cue> {
    let is_first = |index: usize, track: usize| {
        blocks
            .iter()
            .position(|block| block.track == track)
            .is_some_and(|first| first == index)
    };
    let mut cues = Vec::new();
    for (index, (block, &offset)) in blocks.iter().zip(offsets).enumerate() {
        let track = &tracks[block.track];
        let cued = match track.cue_mode {
            CueMode::None => false,
            CueMode::Keyframes => block.keyframe,
            CueMode::All => true,
            CueMode::FirstPerCluster => is_first(index, block.track),
        };
        if !cued {
            continue;
        }
        cues.push(Cue {
            time: block.tick,
            track: track.number,
            cluster_position,
            relative_position: Some(offset),
            duration: match track.kind {
                TrackKind::Subtitle => block.duration(timestamp_scale),
                TrackKind::Video | TrackKind::Audio | TrackKind::Button => None,
            },
        });
    }
    cues
}

/// The Cues element with one CuePoint per cue, ordered by time.
pub(super) fn cues_element(mut cues: Vec<Cue>) -> Element {
    cues.sort_by_key(|cue| cue.time);
    Element::master(ids::CUES, cues.iter().map(cue_point).collect())
}

fn cue_point(cue: &Cue) -> Element {
    let mut positions = vec![
        Element::uint(ids::CUE_TRACK, cue.track),
        Element::uint(ids::CUE_CLUSTER_POSITION, cue.cluster_position),
    ];
    let optional = [
        (ids::CUE_RELATIVE_POSITION, cue.relative_position),
        (ids::CUE_DURATION, cue.duration),
    ];
    for (id, value) in optional {
        positions.extend(value.map(|value| Element::uint(id, value)));
    }
    Element::master(
        ids::CUE_POINT,
        vec![
            Element::uint(ids::CUE_TIME, cue.time),
            Element::master(ids::CUE_TRACK_POSITIONS, positions),
        ],
    )
}
