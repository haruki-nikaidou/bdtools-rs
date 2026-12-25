//! Values of the Cues element.

use crate::ebml::Element;
use crate::matroska::schema::ids;

/// One CueTrackPositions with the time of its CuePoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cue {
    /// The CueTime in Segment ticks.
    pub time: u64,
    /// The TrackNumber.
    pub track: u64,
    /// The offset of the Cluster from the start of the Segment payload.
    pub cluster_position: u64,
    /// The offset of the block from the start of the Cluster payload.
    pub relative_position: Option<u64>,
    /// The CueDuration in Segment ticks.
    pub duration: Option<u64>,
}

/// All cues in stored order. Entries without a time, a track or a Cluster are left out.
pub fn list(cues: &Element) -> Vec<Cue> {
    let mut list = Vec::new();
    for point in cues.find_all(ids::CUE_POINT) {
        let Some(time) = point.uint_of(ids::CUE_TIME) else {
            continue;
        };
        for positions in point.find_all(ids::CUE_TRACK_POSITIONS) {
            let (Some(track), Some(cluster_position)) = (
                positions.uint_of(ids::CUE_TRACK),
                positions.uint_of(ids::CUE_CLUSTER_POSITION),
            ) else {
                continue;
            };
            list.push(Cue {
                time,
                track,
                cluster_position,
                relative_position: positions.uint_of(ids::CUE_RELATIVE_POSITION),
                duration: positions.uint_of(ids::CUE_DURATION),
            });
        }
    }
    list
}
