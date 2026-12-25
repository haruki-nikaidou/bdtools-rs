use super::*;
use crate::stream::{TsAudioStream, TsGraphicsStream, TsTextStream, TsVideoFormat, TsVideoStream};
use crate::ts::{TsStreamDiagnostics, TsStreamFile};

fn clip(angle_index: i32, time_in: f64, length: f64, packets: u64) -> ClipSummary {
    ClipSummary {
        angle_index,
        relative_time_in: time_in,
        packet_count: packets,
        ..fixtures::clip("00000.M2TS", length)
    }
}

fn playlist(total_length: f64, angle_count: usize, clips: Vec<ClipSummary>) -> PlaylistSummary {
    PlaylistSummary {
        angle_count,
        ..fixtures::playlist("00000.MPLS", total_length, clips)
    }
}

/// A disc without playlists on which every feature flag is `flag`.
fn disc(flag: bool) -> Disc {
    Disc {
        volume_label: "DISC".to_owned(),
        disc_title: None,
        size: 1000,
        interleaved_size: 500,
        is_3d: flag,
        is_50hz: flag,
        is_uhd: flag,
        is_aacs_encrypted: flag,
        is_bd_plus: flag,
        is_bd_java: flag,
        is_dbox: flag,
        is_psp: flag,
        playlists: Vec::new(),
    }
}

#[test]
fn extra_features_have_a_fixed_order() {
    assert_eq!(
        disc(true).extra_features(),
        [
            "Ultra HD",
            "BD-Java",
            "50Hz Content",
            "Blu-ray 3D",
            "D-BOX Motion Code",
            "PSP Digital Copy"
        ]
    );
    assert!(disc(false).extra_features().is_empty());
}

#[test]
fn full_size_includes_the_interleaved_files() {
    assert_eq!(disc(false).full_size(), 1500);
}

#[test]
fn estimated_bytes_prefer_the_interleaved_size_then_the_m2ts_size() {
    let sizes = |interleaved, m2ts| {
        let clip = ClipSummary {
            file_size: m2ts,
            interleaved_file_size: interleaved,
            ..clip(0, 0.0, 0.0, 0)
        };
        let playlist = PlaylistSummary {
            file_size: m2ts,
            interleaved_file_size: interleaved,
            ..playlist(0.0, 0, Vec::new())
        };
        (playlist.estimated_bytes(), clip.estimated_bytes())
    };
    assert_eq!(sizes(2000, 500), (Some(2000), Some(2000)));
    assert_eq!(sizes(0, 500), (Some(500), Some(500)));
    assert_eq!(sizes(0, 0), (None, None));
}

#[test]
fn clip_packet_size_and_bit_rate_derive_from_the_tallies() {
    let mut clip = clip(0, 0.0, 10.0, 6);
    clip.packet_seconds = 4.0;
    assert_eq!(clip.packet_size(), 1152); // 6 packets × 192
    assert_eq!(clip.packet_bit_rate(), 2304); // 1152 × 8 / 4.0

    clip.packet_seconds = 0.0;
    assert_eq!(clip.packet_bit_rate(), 0);

    // 100 × 192 × 8 / 7 s = 21 942.857…
    clip.packet_count = 100;
    clip.packet_seconds = 7.0;
    assert_eq!(clip.packet_bit_rate(), 21_943);
}

#[test]
fn rate_over_guards_the_zero_duration() {
    assert_eq!(rate_over(1152, 4.0), 2304);
    assert_eq!(rate_over(1152, 0.0), 0);
    assert_eq!(rate_over(1152, -1.0), 0);
}

#[test]
fn playlist_totals_split_main_and_angle_clips() {
    // Angle 1 replaces the clip at t=0; angle 2 has no clips.
    let angled = playlist(
        100.0,
        2,
        vec![
            clip(0, 0.0, 40.0, 10),
            clip(1, 0.0, 40.0, 30),
            clip(0, 40.0, 60.0, 20),
        ],
    );
    assert_eq!(angled.total_packet_size(), 30 * 192);
    assert_eq!(angled.total_angle_packet_size(), 60 * 192);
    assert_eq!(angled.total_angle_length().to_bits(), 140.0_f64.to_bits());
    // 30 × 192 × 8 / 100 s = 460.8
    assert_eq!(angled.total_bit_rate(), 461);
    // 60 × 192 × 8 / 140 s = 658.28…
    assert_eq!(angled.total_angle_bit_rate(), 658);

    assert_eq!(
        angled.angle_totals(),
        [
            AngleTotals {
                length: 40.0,
                packet_size: 30 * 192,
                timeline_packet_size: 50 * 192,
            },
            AngleTotals {
                length: 0.0,
                packet_size: 0,
                timeline_packet_size: 30 * 192,
            },
        ]
    );

    assert!(playlist(100.0, 0, Vec::new()).angle_totals().is_empty());
}

#[test]
fn angle_totals_stop_at_the_widest_angle_table_a_playlist_can_declare() {
    let clips = vec![clip(0, 0.0, 40.0, 10), clip(1, 0.0, 40.0, 30)];
    let count = |angles| playlist(100.0, angles, clips.clone()).angle_totals().len();
    assert_eq!(count(253), 253);
    assert_eq!(count(254), 254);
    assert_eq!(count(255), 254);
    assert_eq!(count(usize::MAX), 254);
}

fn video(pid: u16, stream_type: TsStreamType) -> TsVideoStream {
    let mut stream = TsVideoStream::default();
    stream.base.pid = Pid::new(pid);
    stream.base.stream_type = stream_type;
    stream
}

fn audio(pid: u16, stream_type: TsStreamType) -> TsAudioStream {
    let mut stream = TsAudioStream::default();
    stream.base.pid = Pid::new(pid);
    stream.base.stream_type = stream_type;
    stream
}

fn graphics(pid: u16) -> TsGraphicsStream {
    let mut stream = TsGraphicsStream::default();
    stream.base.pid = Pid::new(pid);
    stream.base.stream_type = TsStreamType::PresentationGraphics;
    stream
}

#[test]
fn a_row_has_the_fields_of_its_kind() {
    let mut avc = video(0x1011, TsStreamType::AvcVideo);
    avc.height = 1080;
    let row = stream_row(&TsStream::Video(avc), None);
    assert_eq!(row.pid, Pid::new(0x1011));
    assert_eq!(row.height, 1080);
    assert_eq!(row.stream_type.name(), "AVC_VIDEO");
    assert_eq!(row.codec_short_name, "AVC");
    assert_eq!(row.codec_name, "MPEG-4 AVC Video");
    assert_eq!(row.codec_alt_name, "AVC");
    assert_eq!(row.channel_description, "");
    assert_eq!(
        (row.sample_rate, row.bit_depth, row.channel_count),
        (0, 0, 0)
    );
    assert_eq!(row.angle_index, 0);
    assert_eq!(row.language_code, "");

    let mut lpcm = audio(0x1100, TsStreamType::LpcmAudio);
    lpcm.base.set_language_code("jpn");
    lpcm.channel_count = 2;
    lpcm.sample_rate = 48_000;
    lpcm.bit_depth = 16;
    let row = stream_row(&TsStream::Audio(lpcm), None);
    assert_eq!(row.height, 0);
    assert_eq!(row.codec_short_name, "LPCM");
    assert_eq!(row.codec_alt_name, "LPCM");
    assert_eq!(row.language_code, "jpn");
    assert_eq!(row.language_name, "Japanese");
    assert_eq!(row.channel_description, "2.0");
    assert_eq!(
        (row.sample_rate, row.bit_depth, row.channel_count),
        (48_000, 16, 2)
    );

    let row = stream_row(&TsStream::Graphics(graphics(0x1200)), None);
    assert_eq!(row.codec_short_name, "PGS");
    assert_eq!(row.codec_alt_name, "PGS");
    assert_eq!(row.description, "");

    let mut text = TsTextStream::default();
    text.base.stream_type = TsStreamType::Subtitle;
    text.base.set_language_code("eng");
    let row = stream_row(&TsStream::Text(text), None);
    assert_eq!(row.codec_short_name, "SUB");
    assert_eq!(row.codec_name, "Subtitle");
    assert_eq!(row.codec_alt_name, "SUB");
    assert_eq!(row.language_name, "English");
    assert_eq!(row.language_code, "eng");
}

#[test]
fn the_full_description_has_the_measured_rate() {
    let mut lpcm = audio(0x1100, TsStreamType::LpcmAudio);
    lpcm.channel_count = 2;
    lpcm.sample_rate = 48_000;
    lpcm.bit_depth = 16;
    lpcm.base.bit_rate = 512_000;
    let row = |measured| {
        let mut counted = lpcm.clone();
        counted.base.bit_rate = measured;
        stream_row(
            &TsStream::Audio(lpcm.clone()),
            Some(&TsStream::Audio(counted)),
        )
    };
    assert_eq!(row(256_000).bitrate, 256_000);
    assert_eq!(
        row(256_000).full_description,
        lpcm.description_with_bit_rate(256_000)
    );
    assert_ne!(row(256_000).full_description, row(256_000).description);
    assert_eq!(row(0).full_description, lpcm.description());
}

#[test]
fn video_with_25_or_50_frames_is_50hz() {
    let is_50hz = |rate| {
        let mut stream = video(0x1011, TsStreamType::AvcVideo);
        stream.set_frame_rate(rate);
        has_50hz_video(&BTreeMap::from([
            (0x1011, TsStream::Video(stream)),
            (
                0x1100,
                TsStream::Audio(audio(0x1100, TsStreamType::Ac3Audio)),
            ),
        ]))
    };
    assert!(is_50hz(TsFrameRate::Framerate25));
    assert!(is_50hz(TsFrameRate::Framerate50));
    assert!(!is_50hz(TsFrameRate::Framerate24));
}

/// The rows of `playlist`, whose reference clip has the information file `streams`
/// and, if it was read, the stream file `scanned`.
fn rows(
    playlist: ScanPlaylist,
    streams: &BTreeMap<u16, TsStream>,
    scanned: Option<BTreeMap<u16, TsStream>>,
) -> Vec<StreamSummary> {
    let playlist = ScanPlaylist {
        stream_clips: vec![scan_clip("00000.M2TS")],
        ..playlist
    };
    let mut files = DiscFiles::default();
    files.clips.insert(
        "00000.CLPI".to_owned(),
        metadata::ScanClipInfo {
            name: "00000.CLPI".to_owned(),
            streams: streams.clone(),
        },
    );
    let scanned = scanned.into_iter().map(|streams| {
        let mut file = TsStreamFile::new("00000.m2ts");
        file.streams = streams;
        (file.name.clone(), file)
    });
    let scanned = scanned.collect();
    let candidates = metadata::clip_candidates(&playlist, &files, &scanned).unwrap();
    stream_rows(&playlist, &candidates[0])
}

fn scan_clip(name: &str) -> ScanClip {
    ScanClip {
        name: name.to_owned(),
        ..ScanClip::default()
    }
}

/// A clip with 1080p video and English audio.
fn clip_streams() -> BTreeMap<u16, TsStream> {
    let mut avc = video(0x1011, TsStreamType::AvcVideo);
    avc.set_video_format(TsVideoFormat::Videoformat1080p);
    let mut ac3 = audio(0x1100, TsStreamType::Ac3Audio);
    ac3.base.set_language_code("eng");
    BTreeMap::from([
        (0x1011, TsStream::Video(avc)),
        (0x1100, TsStream::Audio(ac3)),
    ])
}

/// PID, angle and both rates of each row.
fn rates(rows: &[StreamSummary]) -> Vec<(u16, usize, i64, i64)> {
    rows.iter()
        .map(|row| {
            (
                row.pid.get(),
                row.angle_index,
                row.bitrate,
                row.active_bitrate,
            )
        })
        .collect()
}

#[test]
fn every_angle_has_a_video_row_with_its_own_rates() {
    let streams = clip_streams();
    let unmeasured = |angle_count| ScanPlaylist {
        angle_count,
        ..ScanPlaylist::default()
    };
    let list = rows(unmeasured(0), &streams, None);
    assert_eq!(rates(&list), [(0x1011, 0, 0, 0), (0x1100, 0, 0, 0)]);
    assert_eq!(list[1].language_name, "English");
    assert_eq!(
        rates(&rows(unmeasured(2), &streams, None)),
        [
            (0x1011, 0, 0, 0),
            (0x1011, 1, 0, 0),
            (0x1011, 2, 0, 0),
            (0x1100, 0, 0, 0)
        ]
    );

    let with_rates = |video: (i64, i64), audio| {
        let mut streams = clip_streams();
        let base = streams.get_mut(&0x1011).unwrap().base_mut();
        (base.bit_rate, base.active_bit_rate) = video;
        streams.get_mut(&0x1100).unwrap().base_mut().bit_rate = audio;
        streams
    };
    let measured = ScanPlaylist {
        streams: with_rates((26_030_000, 26_031_000), 640_000),
        angle_streams: vec![with_rates((26_120_000, 26_121_000), 0)],
        ..unmeasured(2)
    };
    assert_eq!(
        rates(&rows(measured, &streams, None)),
        [
            (0x1011, 0, 26_030_000, 26_031_000),
            (0x1011, 1, 26_120_000, 26_121_000),
            // Nothing was counted for the second angle.
            (0x1011, 2, 0, 0),
            (0x1100, 0, 640_000, 0),
        ]
    );
}

#[test]
fn rows_describe_what_was_scanned_of_the_listed_streams() {
    let mut avc = video(0x1011, TsStreamType::AvcVideo);
    avc.encoding_profile = Some("High Profile 4.1".to_owned());
    let scanned = BTreeMap::from([
        (0x1011, TsStream::Video(avc)),
        (
            0x1999,
            TsStream::Audio(audio(0x1999, TsStreamType::Ac3Audio)),
        ),
    ]);
    let rows = rows(ScanPlaylist::default(), &clip_streams(), Some(scanned));
    assert_eq!(rows.len(), 2);
    assert!(rows[0].description.contains("High Profile 4.1"));
}

#[test]
fn captions_come_from_the_streams_of_the_playlist() {
    let streams = BTreeMap::from([(0x1200, TsStream::Graphics(graphics(0x1200)))]);
    let counted = TsGraphicsStream {
        captions: 837,
        width: 1920,
        height: 1080,
        ..graphics(0x1200)
    };
    let playlist = ScanPlaylist {
        streams: BTreeMap::from([(0x1200, TsStream::Graphics(counted))]),
        ..ScanPlaylist::default()
    };
    let list = rows(playlist, &streams, None);
    assert_eq!(list[0].description, "1920x1080 / 837 Captions");
    let list = rows(ScanPlaylist::default(), &streams, None);
    assert_eq!(list[0].description, "");
}

#[test]
fn a_dependent_view_that_only_the_playlist_has_is_marked() {
    let base_view = || {
        let avc = video(0x1011, TsStreamType::AvcVideo);
        BTreeMap::from([(0x1011, TsStream::Video(avc))])
    };
    let mvc = |bit_rate| {
        let mut mvc = video(MVC_PID, TsStreamType::MvcVideo);
        mvc.base.bit_rate = bit_rate;
        TsStream::Video(mvc)
    };
    let mut playlist = ScanPlaylist {
        streams: base_view(),
        ..ScanPlaylist::default()
    };
    playlist.streams.insert(MVC_PID, mvc(7_579_000));

    let list = rows(playlist.clone(), &base_view(), None);
    assert_eq!(
        rates(&list),
        [(0x1011, 0, 0, 0), (MVC_PID, 0, 7_579_000, 0)]
    );
    assert_eq!(list[1].stream_type.name(), "MVC_VIDEO");
    assert_eq!(list[1].codec_short_name, "MVC");
    assert_eq!(list[1].codec_name, "MPEG-4 MVC Video");
    assert_eq!(list[1].description, "");
    let flags = |list: &[StreamSummary]| -> Vec<_> {
        list.iter()
            .map(|row| (row.ssif_only, row.is_hidden))
            .collect()
    };
    // The playlist does not declare the base view either.
    assert_eq!(flags(&list), [(false, true), (true, false)]);

    // Listed by the clip information, it is a stream like any other.
    let mut listed = base_view();
    listed.insert(MVC_PID, mvc(0));
    let list = rows(playlist, &listed, None);
    assert_eq!(flags(&list), [(false, true), (false, true)]);
}

#[test]
fn chapters_are_measured_by_the_first_video_stream() {
    let frame = |marker, tag: Option<&str>| TsStreamDiagnostics {
        bytes: 1000,
        packets: 1,
        marker,
        interval: 1.0,
        tag: tag.map(str::to_owned),
    };
    let mut file = TsStreamFile::new("00000.m2ts");
    let frames = vec![frame(1.0, Some("I")), frame(2.0, None)];
    file.stream_diagnostics.insert(0x1011, frames);
    let measured = BTreeMap::from([(file.name.clone(), file)]);
    let mut playlist = ScanPlaylist {
        chapters: vec![0.0],
        // The audio has the lower PID.
        streams: BTreeMap::from([
            (
                0x1010,
                TsStream::Audio(audio(0x1010, TsStreamType::Ac3Audio)),
            ),
            (
                0x1011,
                TsStream::Video(video(0x1011, TsStreamType::AvcVideo)),
            ),
        ]),
        // The second clip was not measured.
        stream_clips: vec![scan_clip("00000.M2TS"), scan_clip("00001.M2TS")],
        ..ScanPlaylist::default()
    };
    let chapters = |playlist: &ScanPlaylist| {
        summarize_chapters(playlist, &measured, 4.0)
            .iter()
            .map(|chapter| (chapter.length, chapter.avg_rate, chapter.avg_frame_size))
            .collect::<Vec<_>>()
    };
    assert_eq!(chapters(&playlist), [(4.0, 4000.0, 2000.0)]);
    playlist.streams.remove(&0x1011);
    assert_eq!(chapters(&playlist), [(4.0, 0.0, 0.0)]);
}

#[test]
fn a_clip_has_the_counts_of_the_streams_that_exist() {
    let mut ac3 = audio(0x1100, TsStreamType::Ac3Audio);
    ac3.base.payload_bytes = 64;
    ac3.base.packet_count = 2;
    let ac3 = TsStream::Audio(ac3);
    let mut file = TsStreamFile::new("00000.m2ts");
    file.stream_order = vec![0x1011, 0x1100];
    file.streams = BTreeMap::from([(0x1100, ac3.clone())]);
    let measured = BTreeMap::from([(file.name.clone(), file)]);
    let files = DiscFiles {
        stream_sizes: BTreeMap::from([("00000.M2TS".to_owned(), 4096)]),
        interleaved_sizes: BTreeMap::from([("00000.SSIF".to_owned(), 8192)]),
        clips: BTreeMap::new(),
    };
    let playlist = ScanPlaylist {
        streams: BTreeMap::from([(0x1100, ac3)]),
        ..ScanPlaylist::default()
    };
    let clip = summarize_clip(&scan_clip("00000.M2TS"), &playlist, &files, &measured);
    assert_eq!((clip.file_size, clip.interleaved_file_size), (4096, 8192));
    assert_eq!(
        clip.streams,
        [ClipStreamTally {
            pid: Pid::new(0x1100),
            stream_type: TsStreamType::Ac3Audio,
            codec_short_name: "AC3".to_owned(),
            payload_bytes: 64,
            packet_count: 2,
        }]
    );
}
