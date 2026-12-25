use super::super::packets::{pes_dts, pes_pts};
use super::super::testing::{
    AC3, AUDIO_PID, AVC, AVC_PARAMETERS, FILE_NAME, MVC, VIDEO_PID, audio, clip, empty_playlist,
    probe_units, stream_file, video, video_playlist,
};
use super::super::{ScanPass, TsStreamFile};
use super::*;
use crate::stream::TsAudioStream;

const VIDEO: &[(u8, u16)] = &[(AVC, VIDEO_PID)];

/// Units of the video stream at `times`, in ticks.
fn video_units(times: &[u64], data: &[u8]) -> Vec<(u16, Vec<u8>)> {
    let times = times.iter();
    times
        .map(|&time| (VIDEO_PID, pes_dts(0xE0, time, time, data)))
        .collect()
}

#[test]
fn a_window_reaches_from_one_video_time_to_the_next() {
    let mut playlist = video_playlist();
    let units = video_units(&[90_000, 180_000, 270_000], &[0xAA; 100]);
    let probe = probe_units(VIDEO, &units, &mut playlist);

    // The first time closes no window, and behind the last one no packet follows.
    assert_eq!(probe.file.length, 1.0);
    let base = probe.file.streams[&VIDEO_PID].base();
    assert_eq!((base.payload_bytes, base.packet_count), (200, 3));
    assert_eq!(base.packet_seconds, 2.0);
    let frame = |packets, marker| TsStreamDiagnostics {
        bytes: 100,
        packets,
        marker,
        interval: 1.0,
        tag: None,
    };
    assert_eq!(
        probe.file.stream_diagnostics[&VIDEO_PID],
        [frame(2, 2.0), frame(1, 3.0)]
    );

    // The packets of the tables count for the clip.
    let clip = &playlist.stream_clips[0];
    assert_eq!((clip.payload_bytes, clip.packet_count), (200, 5));
    assert_eq!(clip.packet_seconds, 4.0);

    let base = playlist.streams[&VIDEO_PID].base();
    assert_eq!((base.payload_bytes, base.packet_count), (200, 3));
    assert_eq!(base.active_bit_rate, 800); // over 2 s of the stream
    assert_eq!(base.bit_rate, 400); // over 4 s of the clip
    assert_eq!(playlist.streams[&AUDIO_PID].base().bit_rate, 0); // not variable
}

#[test]
fn a_file_without_decoding_times_has_no_length() {
    let units = [90_000, 180_000].map(|time| (VIDEO_PID, pes_pts(0xE0, time, &[0x5A; 64])));
    let probe = probe_units(VIDEO, &units, &mut video_playlist());
    assert_eq!(probe.file.length, 0.0);
    assert_eq!(probe.file.streams[&VIDEO_PID].base().payload_bytes, 64);
}

#[test]
fn frames_have_the_tag_of_the_unit_before() {
    let mut units = video_units(&[90_000], &[0x00, 0x00, 0x01, 0x09, 0x10]);
    units.extend(video_units(&[180_000, 270_000], &[0xAA; 5]));
    let probe = probe_units(VIDEO, &units, &mut video_playlist());
    let frames = &probe.file.stream_diagnostics[&VIDEO_PID];
    let tags: Vec<Option<&str>> = frames.iter().map(|frame| frame.tag.as_deref()).collect();
    assert_eq!(tags, [Some("I"), None]);
}

#[test]
fn the_rate_of_the_core_is_taken_off_truehd() {
    for (core_bit_rate, expected) in [(Some(640_000), -640_000), (None, 0)] {
        let mut stream = audio(TsStreamType::Ac3TrueHdAudio);
        stream.core_stream = core_bit_rate.map(|bit_rate| {
            let mut core = TsAudioStream::default();
            core.base.bit_rate = bit_rate;
            Box::new(core)
        });
        let mut playlist = video_playlist();
        playlist.streams.insert(AUDIO_PID, TsStream::Audio(stream));
        let mut units = vec![(AUDIO_PID, pes_pts(0xC0, 90_000, &[0xAA; 100]))];
        units.extend(video_units(&[90_000, 180_000, 270_000], &[0xAA; 100]));
        probe_units(
            &[(AVC, VIDEO_PID), (0x83, AUDIO_PID)],
            &units,
            &mut playlist,
        );
        let base = playlist.streams[&AUDIO_PID].base();
        assert_eq!(base.active_bit_rate, expected);
        assert_eq!(base.payload_bytes, 100);
    }
}

#[test]
fn only_the_stream_whose_time_it_is_closes_its_window() {
    let mut units = video_units(&[90_000, 180_000], &[0; 30]);
    units.insert(1, (0x1012, pes_dts(0xE0, 90_000, 90_000, &[0; 30])));
    let probe = probe_units(
        &[(AVC, VIDEO_PID), (AVC, 0x1012)],
        &units,
        &mut empty_playlist(),
    );
    let samples = |pid| probe.file.stream_diagnostics[&pid].len();
    // Only the end of the file closes the other one's.
    assert_eq!((samples(VIDEO_PID), samples(0x1012)), (1, 1));
    assert_eq!(probe.file.stream_diagnostics[&0x1012][0].marker, 2.0);
}

#[test]
fn clips_count_what_lies_in_their_time() {
    let mut playlist = ScanPlaylist {
        stream_clips: vec![
            clip(5.0, 100.0),
            clip(50.0, 60.0),
            ScanClip {
                name: "00001.M2TS".to_owned(),
                ..clip(5.0, 100.0)
            },
        ],
        ..video_playlist()
    };
    let units = video_units(&[900_000, 990_000], &[0xAB; 40]);
    probe_units(VIDEO, &units, &mut playlist);
    let bytes: Vec<u64> = playlist
        .stream_clips
        .iter()
        .map(|clip| clip.payload_bytes)
        .collect();
    assert_eq!(bytes, [40, 0, 0]);
}

#[test]
fn time_zero_lies_in_every_clip() {
    let mut playlist = ScanPlaylist {
        stream_clips: vec![clip(5.0, 100.0)],
        ..video_playlist()
    };
    let units = video_units(&[90_000, 0], &[0xAB; 40]);
    probe_units(VIDEO, &units, &mut playlist);
    assert_eq!(playlist.stream_clips[0].payload_bytes, 40);
}

#[test]
fn a_clip_counts_for_the_streams_of_its_angle() {
    let angle_clip = |angle_index| ScanClip {
        angle_index,
        ..clip(0.0, 1000.0)
    };
    for (angles, in_main, in_angle) in [
        (vec![0, 1], 40, 40),
        (vec![1], 0, 40),
        (vec![2], 40, 0), // no such angle
    ] {
        let mut playlist = ScanPlaylist {
            stream_clips: angles.into_iter().map(angle_clip).collect(),
            angle_streams: vec![BTreeMap::from([(VIDEO_PID, video(VIDEO_PID, true))])],
            ..video_playlist()
        };
        let units = video_units(&[90_000, 180_000], &[0; 40]);
        probe_units(VIDEO, &units, &mut playlist);
        let main = playlist.streams[&VIDEO_PID].base();
        let angle = playlist.angle_streams[0][&VIDEO_PID].base();
        assert_eq!(
            (main.payload_bytes, angle.payload_bytes),
            (in_main, in_angle)
        );
        // Rates are over the seconds of the main clips, 3 of them here.
        let has_main_clip = playlist.stream_clips[0].angle_index == 0;
        let bit_rate = if has_main_clip { 107 } else { 0 };
        assert_eq!((main.bit_rate, angle.bit_rate), (bit_rate, bit_rate));
    }
}

/// Runs `test` on a demuxer that has counted 100 bytes for each of `pids`, all of
/// them video streams.
fn with_windows(
    pids: &[u16],
    playlist: &mut ScanPlaylist,
    test: impl FnOnce(&mut Demuxer<'_>),
) -> TsStreamFile {
    let mut file = TsStreamFile::new(FILE_NAME);
    let mut demuxer = Demuxer::new(&mut file, std::slice::from_mut(playlist), ScanPass::Full);
    for &pid in pids {
        demuxer.file.streams.insert(pid, video(pid, false));
        let state = demuxer.states.entry(pid).or_default();
        state.kind = StreamKind::Video;
        state.window_packets = 1;
        state.window_bytes = 100;
    }
    test(&mut demuxer);
    file
}

#[test]
fn the_seconds_of_a_clip_start_at_its_beginning() {
    let mut playlist = ScanPlaylist {
        stream_clips: vec![clip(0.5, 1000.5)],
        ..video_playlist()
    };
    with_windows(&[VIDEO_PID], &mut playlist, |demuxer| {
        demuxer.close_windows(VIDEO_PID, 90_000, 45_000);
    });
    assert_eq!(playlist.stream_clips[0].packet_seconds, 1.0);
}

#[test]
fn without_seconds_the_bit_rate_stays() {
    let mut playlist = video_playlist();
    playlist.stream_clips[0].time_in = 500.0;
    let base = playlist.streams.get_mut(&VIDEO_PID).unwrap().base_mut();
    base.payload_bytes = 100;
    base.bit_rate = 1234;
    with_windows(&[VIDEO_PID], &mut playlist, |demuxer| {
        demuxer.close_windows(VIDEO_PID, 90_000, 45_000);
    });
    assert_eq!(playlist.streams[&VIDEO_PID].base().bit_rate, 1234);
}

#[test]
fn the_last_windows_close_at_the_latest_time_of_all_video_streams() {
    let file = with_windows(&[VIDEO_PID, 0x1012], &mut video_playlist(), |demuxer| {
        for (pid, previous_time) in [(VIDEO_PID, 45_000), (0x1012, 30_000)] {
            let state = demuxer.states.get_mut(&pid).unwrap();
            state.latest_pts = 90_000;
            state.previous_time = previous_time;
        }
        demuxer.finish();
    });
    // The second time is not later, so the interval stays that of the first.
    for pid in [VIDEO_PID, 0x1012] {
        let frame = &file.stream_diagnostics[&pid][0];
        assert_eq!((frame.marker, frame.interval), (1.0, 0.5));
    }
}

#[test]
fn the_views_of_an_interleaved_file_are_told_apart() {
    let mut units = Vec::new();
    for time in [90_000, 180_000, 270_000] {
        units.push((VIDEO_PID, pes_dts(0xE0, time, time, &[0xAA; 60])));
        units.push((0x1012, pes_dts(0xE0, time, time, &[0xBB; 40])));
    }
    let streams = [(AVC, VIDEO_PID), (MVC, 0x1012)];
    let probe = probe_units(&streams, &units, &mut empty_playlist());
    assert_eq!(probe.stream_type(VIDEO_PID), Some(TsStreamType::AvcVideo));
    assert_eq!(probe.stream_type(0x1012), Some(TsStreamType::MvcVideo));
    assert_eq!(probe.stored(), [(VIDEO_PID, 60), (0x1012, 40)].repeat(3));
}

#[test]
fn late_codec_detail_reaches_the_playlist_with_its_rates() {
    // The parameter set makes the stream one of variable rate only in the last
    // chunk, whose only window was closed before.
    let mut playlist = video_playlist();
    playlist.streams.insert(VIDEO_PID, video(VIDEO_PID, false));
    let mut units = video_units(&[90_000, 180_000], &[0xAA; 100]);
    units.extend(video_units(&[270_000], &AVC_PARAMETERS));
    let content = stream_file(&[(AVC, VIDEO_PID), (AC3, AUDIO_PID)], &units);
    let mut file = TsStreamFile::new(FILE_NAME);
    file.backfill_detail = true;
    let mut demuxer = Demuxer::new(
        &mut file,
        std::slice::from_mut(&mut playlist),
        ScanPass::Full,
    );
    assert!(!demuxer.parse(&content));
    let base = playlist.streams[&VIDEO_PID].base();
    assert!(base.is_vbr);
    assert_eq!(base.bit_rate, 400); // 200 bytes over 4 s
}
