//! Discs with files that are damaged, missing or unreadable.

use super::*;
use crate::report::render;

fn without_partial() -> ScanOptions {
    ScanOptions {
        keep_partial: false,
        ..ScanOptions::default()
    }
}

fn rates_of_chapters(playlist: &PlaylistSummary) -> Vec<bool> {
    let chapters = playlist.chapters.iter();
    chapters.map(|chapter| chapter.avg_rate > 0.0).collect()
}

#[test]
fn an_intact_disc_scans_the_same_with_and_without_a_record_of_failures() {
    let play = PlaylistFile {
        marks: &[(1, 0, 0)],
        ..PlaylistFile::default()
    };
    let disc = disc_with(&[(PLAYLIST, &play.build()), (CLIP, &clip_file(&[VIDEO]))]);
    let strict = strict_scan(&disc, ScanMode::Metadata).unwrap();
    assert_eq!(scan_intact(&disc, ScanMode::Metadata), strict);
}

#[test]
fn unusable_clips_and_playlists_cost_only_what_needs_them() {
    let (good_clip, good) = (clip_file(&[VIDEO]), playlist());
    let second = PlaylistFile {
        clips: &["00001"],
        ..PlaylistFile::default()
    }
    .build();
    let clip_error = "clipinfo 00001.clpi: unknown file type: XXXX0100";
    let missing = "playlist 00001.MPLS: referenced missing clip file: 00001.CLPI";
    let malformed = "playlist 00001.mpls: unknown file type: XXXXjunk";
    for (other_clip, other, expected) in [
        (
            Some(&b"XXXX0100junk"[..]),
            &second[..],
            &[clip_error, missing][..],
        ),
        (None, &second, &[missing]),
        (None, b"XXXXjunk", &[malformed]),
    ] {
        let mut files = vec![
            (PLAYLIST, &good[..]),
            ("BDMV/PLAYLIST/00001.mpls", other),
            (CLIP, &good_clip),
        ];
        files.extend(other_clip.map(|clip| ("BDMV/CLIPINF/00001.clpi", clip)));
        let disc = disc_with(&files);
        let report = scan(&disc, ScanMode::Metadata);
        assert_eq!(playlist_names(&report.disc), ["00000.MPLS"]);
        assert_eq!(texts(&report.errors), expected);
        // Without a record the first failure is the result.
        let error = strict_scan(&disc, ScanMode::Metadata).unwrap_err();
        assert!(expected[0].ends_with(&error.to_string()));
    }
}

const BACKUP_PLAYLIST: &str = "BDMV/BACKUP/PLAYLIST/00000.mpls";

#[test]
fn a_backup_replaces_an_unusable_playlist() {
    let good = playlist();
    let failure = "playlist 00000.mpls: unknown file type: XXXXjunk";
    for (path, backup, names) in [
        (BACKUP_PLAYLIST, &good[..], &["00000.MPLS"][..]),
        ("BDMV/BACKUP/PLAYLIST/00000.MPLS", &good, &["00000.MPLS"]),
        // The failure of the backup is not recorded.
        (BACKUP_PLAYLIST, b"YYYYjunk", &[]),
        ("BDMV/BACKUP/PLAYLIST/00001.mpls", &good, &[]),
    ] {
        let disc = disc_with(&[
            (PLAYLIST, b"XXXXjunk"),
            (path, backup),
            (CLIP, &clip_file(&[VIDEO])),
        ]);
        let report = scan(&disc, ScanMode::Metadata);
        assert_eq!(playlist_names(&report.disc), names);
        assert_eq!(texts(&report.errors), [failure]);
        assert!(strict_scan(&disc, ScanMode::Metadata).is_err());
    }
}

#[test]
fn a_backup_replaces_unusable_clip_information() {
    let disc = disc_with(&[
        (PLAYLIST, &playlist()),
        (CLIP, b"XXXX0100junk"),
        ("BDMV/BACKUP/CLIPINF/00000.clpi", &clip_file(&[VIDEO])),
    ]);
    let report = scan(&disc, ScanMode::Metadata);
    assert_eq!(playlist_names(&report.disc), ["00000.MPLS"]);
    assert_eq!(pids(&report.disc.playlists[0]), [0x1011]);
    assert_eq!(
        texts(&report.errors),
        ["clipinfo 00000.clpi: unknown file type: XXXX0100"]
    );
}

/// The base view as the plain file of a 3D clip.
fn watched_3d_disc(unopenable: &'static [&'static str]) -> WatchedFs {
    let plain = interleaved_file(false);
    WatchedFs::with_unopenable(interleaved_disc(true, &plain), unopenable)
}

#[test]
fn the_plain_file_replaces_an_interleaved_one_that_does_not_open() {
    let bd = scan_intact(&watched_3d_disc(&[]), ScanMode::Full);
    assert_eq!(pids(&bd.playlists[0]), [0x1011, 0x1012]);
    assert_eq!(bd.playlists[0].clips[0].display_name, "00000.SSIF");

    let fs = watched_3d_disc(&["ssif"]);
    let report = scan(&fs, ScanMode::Full);
    // Once in each pass.
    let failure = "stream 00000.ssif: io error: injected io failure";
    assert_eq!(texts(&report.errors), [failure; 2]);
    let playlist = &report.disc.playlists[0];
    assert_eq!(pids(playlist), [0x1011]);
    assert!(playlist.streams[0].bitrate > 0);
    let clip = &playlist.clips[0];
    assert_eq!(clip.display_name, "00000.M2TS");
    assert_eq!(clip.streams.len(), 1);
    assert!(clip.file_seconds > 0.0);

    let error = strict_scan(&fs, ScanMode::Full).unwrap_err();
    assert_eq!(error.to_string(), "io error: injected io failure");
}

#[test]
fn a_clip_without_any_file_that_opens_is_not_measured() {
    let report = scan(&watched_3d_disc(&["ssif", "m2ts"]), ScanMode::Full);
    let interleaved = "stream 00000.ssif: io error: injected io failure";
    let plain = "stream 00000.m2ts: io error: injected io failure";
    let expected = [interleaved, plain, interleaved, plain];
    assert_eq!(texts(&report.errors), expected);
    let playlist = &report.disc.playlists[0];
    assert_eq!(playlist.streams[0].bitrate, 0);
    assert!(playlist.clips[0].streams.is_empty());
    assert!(!playlist.clips[0].measured);
}

/// Two seconds of video per chunk; the second chunk belongs to the second chapter.
fn damaged_file(streams: &[(u8, u16)]) -> Vec<u8> {
    two_chunk_file(streams, &[1, 2, 3], &[46, 47, 48])
}

const AVC_ONLY: &[(u8, u16)] = &[(0x1B, 0x1011)];

#[test]
fn what_was_read_before_a_failure_is_kept() {
    let file = damaged_file(AVC_ONLY);
    let intact = scan_intact(&one_clip_disc(file.clone(), None), ScanMode::Full);
    assert_eq!(rates_of_chapters(&intact.playlists[0]), [true, true]);

    let report = scan(&one_clip_disc(file, Some(CHUNK)), ScanMode::Full);
    // The quick pass ends before the damage.
    let failure = "stream 00000.m2ts: io error: read failed";
    assert_eq!(texts(&report.errors), [failure]);
    let playlist = &report.disc.playlists[0];
    assert_eq!(rates_of_chapters(playlist), [true, false]);
    let times: Vec<_> = playlist
        .chapters
        .iter()
        .map(|chapter| (chapter.time_in, chapter.length))
        .collect();
    assert_eq!(times, [(0.0, 45.0), (45.0, 55.0)]);
    let clip = &playlist.clips[0];
    assert!(clip.file_seconds > 0.0);
    assert!(clip.streams[0].payload_bytes > 0);
    assert!(playlist.streams[0].description.contains("High Profile 4.1"));

    // The file is short as well.
    let short = report.disc.short_stream_files();
    assert_eq!(short.len(), 1);
    assert_eq!(short[0].file(), "00000.M2TS");
}

#[test]
fn what_was_read_before_a_failure_can_be_dropped() {
    let disc = one_clip_disc(damaged_file(AVC_ONLY), Some(CHUNK));
    let kept = scan(&disc, ScanMode::Full);
    let dropped = scan_with(&disc, ScanMode::Full, without_partial());
    assert_eq!(texts(&dropped.errors), texts(&kept.errors));
    let playlist = &dropped.disc.playlists[0];
    assert_eq!(rates_of_chapters(playlist), [false, false]);
    let clip = &playlist.clips[0];
    assert!(!clip.measured);
    assert!(clip.streams.is_empty());
    assert_eq!(clip.file_seconds, 0.0);
    // The playlist has counted already.
    let kept_clip = &kept.disc.playlists[0].clips[0];
    assert!(clip.packet_count > 0);
    assert_eq!(clip.packet_count, kept_clip.packet_count);
    assert_eq!(clip.payload_bytes, kept_clip.payload_bytes);
    assert!(dropped.disc.short_stream_files().is_empty());

    let report = render(&dropped.disc, &dropped.errors);
    let expected = DROPPED_REPORT.replace('\n', "\r\n").replace("<TAB>", "\t");
    assert_eq!(report, expected);
}

#[test]
fn a_scan_without_a_quick_pass_keeps_the_same_part() {
    let disc = one_clip_disc(damaged_file(AVC_ONLY), Some(CHUNK));
    let report = scan_both_ways(&disc, ScanMode::Full);
    assert_eq!(report.errors.len(), 1);
    assert!(report.disc.playlists[0].streams[0].bitrate > 0);
}

#[test]
fn a_failed_quick_pass_keeps_the_codec_detail() {
    // The quick pass looks for the announced audio up to the damage.
    let file = damaged_file(&[(0x1B, 0x1011), (0x81, 0x1100)]);
    let disc = one_clip_disc(file, Some(CHUNK));
    for (options, is_kept) in [(ScanOptions::default(), true), (without_partial(), false)] {
        let report = scan_with(&disc, ScanMode::Full, options);
        assert_eq!(report.errors.len(), 2);
        let playlist = &report.disc.playlists[0];
        let video = &playlist.streams[0];
        assert_eq!(video.description.contains("High Profile 4.1"), is_kept);
        assert_eq!(rates_of_chapters(playlist), [is_kept, false]);
    }
}

#[test]
fn a_file_that_fails_at_once_is_recorded_in_each_pass() {
    let disc = one_clip_disc(vec![0; 400], Some(0));
    let report = scan(&disc, ScanMode::Full);
    let failure = "stream 00000.m2ts: io error: read failed";
    assert_eq!(texts(&report.errors), [failure; 2]);
    let playlist = &report.disc.playlists[0];
    assert_eq!(rates_of_chapters(playlist), [false, false]);
    assert!(playlist.clips[0].streams.is_empty());
    assert!(strict_scan(&disc, ScanMode::Full).is_err());
}

#[test]
fn a_selection_does_not_change_the_selected_playlists() {
    let clips = ["00000", "00001", "00002"];
    let [first, second, third] = clips.map(|stem| Clip::new(stem, damaged_file(AVC_ONLY)));
    let disc = disc_of(
        &[first.with_fault(CHUNK), second, third],
        &[
            ("00000", &["00000"]),
            ("00001", &["00001"]),
            ("00002", &["00002"]),
        ],
    );
    let scan = |stems: Option<&[&str]>| {
        let files = stems.map(|stems| {
            let names = stems.iter().map(|stem| format!("{stem}.M2TS"));
            names.collect::<BTreeSet<_>>()
        });
        let options = ScanOptions::default();
        let observers = ScanObservers::none();
        let report = open_fs(&disc, ScanMode::Full, options, files.as_ref(), observers).unwrap();
        let failure = "stream 00000.m2ts: io error: read failed";
        assert_eq!(texts(&report.errors), [failure]);
        report.disc.playlists
    };
    let whole = scan(None);
    assert_eq!(rates_of_chapters(&whole[0]), [true, false]);
    assert_eq!(rates_of_chapters(&whole[2]), [true, true]);
    assert_eq!(scan(Some(&clips)), whole);
    let subset = scan(Some(&clips[..2]));
    assert_eq!(subset[..2], whole[..2]);
    assert_eq!(rates_of_chapters(&subset[2]), [false, false]);
    assert!(subset[2].clips[0].streams.is_empty());
}

/// Chapters are filled with the frames that there are, wherever these belong.
#[test]
fn a_missing_clip_shifts_the_frames_of_the_next_one() {
    let chapters = |first: Option<usize>, second: Option<usize>| {
        let clip = |stem, fault| Clip {
            fault,
            ..Clip::new(stem, two_chunk_file(AVC_ONLY, &[1, 2, 3], &[]))
        };
        let clips = [clip("00000", first), clip("00001", second)];
        let disc = disc_of(&clips, &[("00000", &["00000", "00001"])]);
        scan(&disc, ScanMode::Full).disc.playlists[0]
            .chapters
            .clone()
    };
    let shifted = chapters(Some(0), None);
    assert_eq!(shifted.len(), 2);
    assert!(shifted[0].avg_rate > 0.0);
    assert_eq!(shifted[0].max_frame_size, 100.0);
    assert_eq!(shifted[0].max_frame_time, 102.0);
    assert!(shifted[1].avg_rate > 0.0);
    assert_eq!(shifted[1].max_frame_time, 103.0);

    let collapsed = chapters(None, Some(0));
    assert!(collapsed[0].avg_rate > shifted[0].avg_rate);
    assert_eq!(collapsed[0].max_frame_time, 2.0);
    assert_eq!(
        (collapsed[1].avg_rate, collapsed[1].max_frame_size),
        (0.0, 0.0)
    );
}

/// Two playlists and everything that sets a flag but encryption.
fn full_disc() -> MemFs {
    let second = PlaylistFile {
        clips: &["00001"],
        ..PlaylistFile::default()
    };
    disc_with(&[
        ("BDSVM/", &[]),
        ("BDMV/index.bdmv", b"INDX0300"),
        (PLAYLIST, &playlist()),
        ("BDMV/PLAYLIST/00001.mpls", &second.build()),
        (CLIP, &clip_file(&[VIDEO, AUDIO])),
        ("BDMV/CLIPINF/00001.clpi", &clip_file(&[VIDEO])),
        (STREAM, &[0; 100]),
        ("BDMV/STREAM/00001.m2ts", &[0; 50]),
        (SSIF, &[0; 10]),
        ("BDMV/META/DL/bdmt_eng.xml", &title_xml("Movie")),
        ("BDMV/BDJO/00000.bdjo", b"x"),
        ("SNP/clip.mnv", b"x"),
    ])
}

#[test]
fn every_failure_is_recorded() {
    let probe = FailingFs::new(full_disc(), usize::MAX);
    let clean = scan_intact(&probe, ScanMode::Full);
    assert_eq!(clean.playlists.len(), 2);
    let mut unrecorded = Vec::new();
    let mut fatal = 0;
    for step in 0..probe.steps() {
        let fs = FailingFs::new(full_disc(), step);
        let options = ScanOptions::default();
        match open_fs(&fs, ScanMode::Full, options, None, ScanObservers::none()) {
            Ok(report) if report.errors.is_empty() => {
                assert_eq!(report.disc, clean);
                unrecorded.push(fs.log()[step].clone());
            }
            Ok(report) => assert_eq!(report.errors.len(), 1 + missing_clips(&report)),
            Err(_) => fatal += 1,
        }
    }
    // Only the search for the AACS key file goes unrecorded, and only the search
    // for the directories of the disc is fatal.
    assert_eq!(unrecorded, ["list_dirs "]);
    assert_eq!(fatal, 8);

    let probe = FailingFs::new(full_disc(), usize::MAX);
    assert_eq!(strict_scan(&probe, ScanMode::Full).unwrap(), clean);
    let fails = |&step: &usize| {
        let fs = FailingFs::new(full_disc(), step);
        strict_scan(&fs, ScanMode::Full).is_err()
    };
    let failures = (0..probe.steps()).filter(fails).count();
    assert_eq!(failures, probe.steps() - 1);
}

/// Playlists that a failure elsewhere has deprived of their clip information.
fn missing_clips(report: &ScanReport) -> usize {
    let errors = report.errors.iter();
    errors
        .filter(|error| matches!(error.reason, BdError::MissingClipFile(_)))
        .count()
}

/// The report of a scan that dropped the damaged file. The playlist still has the
/// bytes it had counted.
const DROPPED_REPORT: &str = r"Disc Label:     DISC
Disc Size:      263,040 bytes
Protection:     AACS
BDInfo:         0.8.0.1

Notes:          

BDINFO HOME:
  Cinema Squid (old)
    http://www.cinemasquid.com/blu-ray/tools/bdinfo
  UniqProject GitHub (new)
    https://github.com/UniqProject/BDInfo

INCLUDES FORUMS REPORT FOR:
  AVS Forum Blu-ray Audio and Video Specifications Thread
    http://www.avsforum.com/avs-vb/showthread.php?t=1155731

WARNING: File errors were encountered during scan:

00000.m2ts<TAB>io error: read failed

********************
PLAYLIST: 00000.MPLS
********************

<--- BEGIN FORUMS PASTE --->
[code]
                                                                                                                      Total        Video                                                                           
Title                                                           Codec   Length    Movie Size        Disc Size         Bitrate      Bitrate      Main Audio Track                          Secondary Audio Track    
-----                                                           ------  -------   --------------    ----------------  -----------  -----------  ------------------                        ---------------------    
00000.MPLS                                                      AVC     00:01:40  960               263,040           0.00 Mbps    0.00 Mbps                                                                       
[/code]

[code]
DISC INFO:
Disc Label:     DISC
Disc Size:      263,040 bytes
Protection:     AACS
BDInfo:         0.8.0.1b

PLAYLIST REPORT:

Name:           00000.MPLS
Length:         00:01:40.000 (h:m:s.ms)
Size:           960 bytes
Total Bitrate:  0.00 Mbps

(*) Indicates included stream hidden by this playlist.

VIDEO:

Codec                   Bitrate             Description     
---------------         -------------       -----------     
* MPEG-4 AVC Video      0 kbps              1080p / 24 fps / 16:9 / High Profile 4.1

FILES:

Name            Time In         Length          Size            Total Bitrate   
--------------- -------------   -------------   -------------   -------------   
00000.M2TS      0:00:00.000     0:01:40.000     960                  2 kbps     

CHAPTERS:

Number          Time In         Length          Avg Video Rate  Max 1-Sec Rate  Max 1-Sec Time  Max 5-Sec Rate  Max 5-Sec Time  Max 10Sec Rate  Max 10Sec Time  Avg Frame Size  Max Frame Size  Max Frame Time  
------          -------------   -------------   --------------  --------------  --------------  --------------  --------------  --------------  --------------  --------------  --------------  --------------  
1               0:00:00.000     0:00:45.000          0 kbps          0 kbps     00:00:00.000         0 kbps     00:00:00.000         0 kbps     00:00:00.000          0 bytes         0 bytes   00:00:00.000    
2               0:00:45.000     0:00:55.000          0 kbps          0 kbps     00:00:00.000         0 kbps     00:00:00.000         0 kbps     00:00:00.000          0 bytes         0 bytes   00:00:00.000    

STREAM DIAGNOSTICS:

File            PID             Type            Codec           Language                Seconds                     Bitrate                  Bytes        Packets       
----------      -------------   -----           ----------      -------------           --------------          ---------------         --------------  -----------     

[/code]
<---- END FORUMS PASTE ---->

QUICK SUMMARY:

Disc Label:     DISC
Disc Size:      263,040 bytes
Protection:     AACS
Playlist:       00000.MPLS
Size:           960 bytes
Length:         00:01:40.000
Total Bitrate:  0.00 Mbps
* Video:        MPEG-4 AVC Video / 0 kbps / 1080p / 24 fps / 16:9 / High Profile 4.1

";
