use std::collections::BTreeMap;

use super::*;
use crate::scan::metadata::ScanClip;
use crate::stream::TsVideoStream;

/// A playlist with `clips` of (file, angle, packets).
fn playlist(name: &str, clips: &[(&str, i32, u64)]) -> ScanPlaylist {
    let clips = clips
        .iter()
        .map(|&(file, angle_index, packet_count)| ScanClip {
            name: file.to_owned(),
            angle_index,
            packet_count,
            ..ScanClip::default()
        });
    ScanPlaylist {
        name: name.to_owned(),
        stream_clips: clips.collect(),
        ..ScanPlaylist::default()
    }
}

fn video(bit_rate: i64, active_bit_rate: i64) -> TsStream {
    let mut stream = TsVideoStream::default();
    stream.base.bit_rate = bit_rate;
    stream.base.active_bit_rate = active_bit_rate;
    TsStream::Video(stream)
}

#[test]
fn covers_only_the_playlists_that_play_the_file() {
    let playlists = [
        playlist("00000.MPLS", &[("00011.M2TS", 0, 10)]),
        playlist("00001.MPLS", &[("00022.M2TS", 0, 20)]),
        playlist(
            "00002.MPLS",
            &[("00033.M2TS", 0, 30), ("00011.M2TS", 0, 40)],
        ),
    ];
    let taken = snapshot("00011.M2TS", &playlists);
    assert_eq!(taken.file, "00011.M2TS");
    let names: Vec<&str> = taken
        .playlists
        .iter()
        .map(|playlist| playlist.name.as_str())
        .collect();
    assert_eq!(names, ["00000.MPLS", "00002.MPLS"]);
    assert!(snapshot("00099.M2TS", &playlists).playlists.is_empty());
}

#[test]
fn lists_the_bytes_of_all_clips_and_angles() {
    let clips = [
        ("00033.M2TS", 0, 5),
        ("00011.M2TS", 0, 10),
        ("00011.M2TS", 1, 3),
    ];
    let taken = snapshot("00011.M2TS", &[playlist("00000.MPLS", &clips)]);
    let measured = &taken.playlists[0];
    let clip = |name: &str, angle_index, measured_bytes| MeasuredClip {
        name: name.to_owned(),
        angle_index,
        measured_bytes,
    };
    assert_eq!(
        measured.clips,
        [
            clip("00033.M2TS", 0, 5 * 192),
            clip("00011.M2TS", 0, 10 * 192),
            clip("00011.M2TS", 1, 3 * 192),
        ]
    );
    assert_eq!(measured.measured_bytes, 18 * 192);
    // The disc scan has not chosen the streams yet.
    assert!(measured.streams.is_empty());
}

#[test]
fn lists_the_rates_of_the_main_streams_and_of_every_angle() {
    let mut playlist = playlist("00000.MPLS", &[("00011.M2TS", 0, 10)]);
    playlist.streams = BTreeMap::from([(0x1011, video(7, 8)), (0x1100, video(5, 6))]);
    playlist.angle_streams = vec![BTreeMap::from([(0x1011, video(3, 4))])];
    let taken = snapshot("00011.M2TS", &[playlist]);
    let stream = |pid, angle_index, bitrate, active_bitrate| MeasuredStream {
        pid: Pid::new(pid),
        angle_index,
        bitrate,
        active_bitrate,
    };
    assert_eq!(
        taken.playlists[0].streams,
        [
            stream(0x1011, 0, 7, 8),
            stream(0x1100, 0, 5, 6),
            stream(0x1011, 1, 3, 4),
        ]
    );
}
