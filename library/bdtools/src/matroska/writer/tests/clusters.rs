//! Where Clusters end, and what points at their blocks.

use super::*;
use crate::matroska::writer::cluster::{Fill, closes_before};

#[test]
fn clusters_end_at_the_limits() {
    let fill = Fill {
        min_tick: 1000,
        max_tick: 2000,
        blocks: 3,
        payload: 4095,
    };
    let next = NextFrame {
        tick: 1500,
        starts_block: true,
        primary_video_keyframe: false,
    };
    let opts = WriterOptions {
        cluster_max_ns: u64::MAX,
        ..options()
    };
    let closes = |fill, next, opts: &WriterOptions| closes_before(&fill, &next, opts);
    assert!(!closes(fill, next, &opts));

    // The offsets have to fit into 16 bits, also those of the frames that are already there.
    let at = |tick| NextFrame { tick, ..next };
    assert!(!closes(fill, at(1000 + 32_767), &opts));
    assert!(closes(fill, at(1000 + 32_768), &opts));
    let late = Fill {
        min_tick: 40_000,
        max_tick: 40_010,
        ..fill
    };
    assert!(!closes(late, at(40_010 - 32_767), &opts));
    assert!(closes(late, at(40_010 - 32_768), &opts));

    let short = WriterOptions {
        cluster_max_ns: 1500 * SCALE,
        ..options()
    };
    assert!(!closes(fill, at(2500), &short));
    assert!(closes(fill, at(2501), &short));
    assert!(!closes(fill, at(500), &short));
    assert!(closes(fill, at(499), &short));

    let few = |cluster_max_blocks| WriterOptions {
        cluster_max_blocks,
        ..options()
    };
    assert!(!closes(fill, next, &few(4)));
    assert!(closes(fill, next, &few(3)));
    let laced = NextFrame {
        starts_block: false,
        ..next
    };
    assert!(!closes(fill, laced, &few(3)));

    let keyframe = NextFrame {
        primary_video_keyframe: true,
        ..next
    };
    let full = Fill {
        payload: 4096,
        ..fill
    };
    assert!(!closes(fill, keyframe, &opts));
    assert!(closes(full, keyframe, &opts));
    assert!(!closes(full, next, &opts));
}

#[test]
fn the_writer_applies_the_cluster_limits() {
    // The offset limit, with frames that go back in time.
    let opts = WriterOptions {
        cluster_max_ns: u64::MAX,
        ..options()
    };
    let times = [40_000, 7_233, 7_232, 40_000];
    let frames = times.map(|ms| frame(0, ms, 1));
    let file = mux(opts, vec![audio()], &frames);
    assert_eq!(
        file.clusters(),
        [vec![40_000, 7_233], vec![7_232], vec![40_000]]
    );

    let opts = WriterOptions {
        cluster_max_blocks: 2,
        ..options()
    };
    let frames = [0, 1, 2, 3, 4].map(|ms| frame(0, ms, 1));
    let file = mux(opts, vec![audio()], &frames);
    assert_eq!(file.clusters(), [vec![0, 1], vec![2, 3], vec![4]]);

    // Only a keyframe of the primary video track starts a new Cluster.
    let tracks = || {
        let second = OutTrack {
            primary_video: false,
            ..out_track(4, TrackKind::Video, "V_VP9")
        };
        vec![video(), second]
    };
    for (size, expected) in [
        (4095, vec![vec![0, 1, 2]]),
        (4096, vec![vec![0, 1], vec![2]]),
    ] {
        let frames = [frame(0, 0, size), frame(1, 1, 0), frame(0, 2, 1)];
        let file = mux(options(), tracks(), &frames);
        assert_eq!(file.clusters(), expected, "{size}");
    }
}

#[test]
fn frames_out_of_order_never_get_negative_offsets() {
    // I P B B, where the open GOP starts in front of its keyframe.
    let frames = [
        frame(0, 200, 10),
        delta_frame(0, 120, 10),
        delta_frame(0, 160, 10),
        frame(1, 90, 10),
        delta_frame(0, 320, 10),
    ];
    let file = mux(options(), vec![video(), audio()], &frames);
    assert_eq!(file.frames(), frames);
    let cluster = file.records[0].cluster_pos as usize;
    let cluster = decode_element(&file.data[cluster..], 0).unwrap();
    assert_eq!(cluster.uint_of(ids::TIMESTAMP), Some(90));
    let offsets: Vec<i16> = file
        .records
        .iter()
        .map(|record| file.block_header(record).1)
        .collect();
    assert_eq!(offsets, [110, 30, 70, 0, 230]);
}

/// Two seconds of video with a keyframe every 400 ms, audio and subtitles.
fn mixed_frames() -> Vec<Frame> {
    let mut frames = Vec::new();
    for i in 0..50 {
        let ms = 40 * i;
        frames.push(Frame {
            keyframe: i % 10 == 0,
            ..frame(0, ms, 700)
        });
        frames.push(frame(1, ms, 100));
        frames.push(frame(1, ms + 20, 100));
        if i % 8 == 0 {
            frames.push(Frame {
                duration: Some(300 * SCALE),
                ..frame(2, ms, 20)
            });
        }
    }
    frames
}

#[test]
fn cues_point_at_the_blocks_their_mode_selects() {
    let modes = [
        (CueMode::None, 0),
        (CueMode::Keyframes, 5),
        (CueMode::All, 50),
        (CueMode::FirstPerCluster, 5),
    ];
    for (mode, expected) in modes {
        let video = OutTrack {
            cue_mode: mode,
            ..video()
        };
        let file = mux(
            options(),
            vec![video, laced(LacingMode::Auto), subtitle()],
            &mixed_frames(),
        );
        assert_eq!(file.clusters().len(), 5);
        let cues = file.cues();
        assert!(cues.is_sorted_by_key(|cue| cue.time));
        for cue in &cues {
            let block = file.cued_block(cue);
            assert_eq!(cue.track, block.track);
            assert_eq!(cue.time * SCALE, block.timestamp as u64);
            // Only the cues of subtitles have a duration.
            assert_eq!(cue.duration, (cue.track == 3).then_some(300));
        }
        let of_track = |number| cues.iter().filter(move |cue| cue.track == number);
        assert_eq!(of_track(1).count(), expected, "{mode:?}");
        assert_eq!(of_track(2).count(), 0);
        assert_eq!(of_track(3).count(), 7);
        match mode {
            CueMode::Keyframes => {
                assert!(of_track(1).all(|cue| file.cued_block(cue).keyframe));
            }
            CueMode::FirstPerCluster => {
                for (cue, blocks) in of_track(1).zip(file.clusters()) {
                    assert_eq!(cue.time as i64, blocks[0]);
                }
            }
            CueMode::None | CueMode::All => {}
        }
    }
}

#[test]
fn cues_can_be_left_out() {
    let opts = WriterOptions {
        write_cues: false,
        ..options()
    };
    let file = mux(opts, vec![video()], &[frame(0, 0, 1)]);
    assert_eq!(file.get(ids::CUES), None);
    assert_eq!(file.seek_target(ids::CUES), None);
}

#[test]
fn a_second_seek_head_lists_the_clusters() {
    let opts = WriterOptions {
        clusters_in_seek_head: true,
        ..options()
    };
    let tracks = || vec![video(), audio(), subtitle()];
    let file = mux(opts.clone(), tracks(), &mixed_frames());
    assert_eq!(file.ids().last(), Some(&ids::SEEK_HEAD));
    let second = file.seek_target(ids::SEEK_HEAD).unwrap();
    let clusters: Vec<(ElementId, u64)> = file
        .all(ids::CLUSTER)
        .iter()
        .map(|cluster| (ids::CLUSTER, cluster.pos))
        .collect();
    assert_eq!(clusters.len(), 5);
    assert_eq!(file.seek_targets(second), clusters);
    // No Clusters, no second SeekHead.
    assert_eq!(mux(opts, tracks(), &[]).seek_target(ids::SEEK_HEAD), None);
}
