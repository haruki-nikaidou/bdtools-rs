//! Scans of whole synthetic discs.

mod damage;
mod observers;

use super::testing::*;
use super::*;
use crate::disc::testing::{FailingFs, aligned_unit, disc_with, title_xml};
use crate::playlist::order::PlaylistFilter;
use crate::stream::Pid;
use crate::ts::packets::{packet, pes_pts, tables};
use crate::vfs::MemFs;

fn scan(fs: &dyn DiscFs, mode: ScanMode) -> ScanReport {
    scan_with(fs, mode, ScanOptions::default())
}

fn scan_with(fs: &dyn DiscFs, mode: ScanMode, options: ScanOptions) -> ScanReport {
    open_fs(fs, mode, options, None, ScanObservers::none()).unwrap()
}

/// Scans a disc that must not have any failure.
fn scan_intact(fs: &dyn DiscFs, mode: ScanMode) -> Disc {
    let report = scan(fs, mode);
    assert_eq!(texts(&report.errors), [""; 0]);
    report.disc
}

/// A scan that ends with the first failure.
fn strict_scan(fs: &dyn DiscFs, mode: ScanMode) -> Result<Disc, BdError> {
    let options = ScanOptions::default();
    let observers = ScanObservers::none();
    scan_disc(fs, mode, options, None, observers, &mut Sink::strict())
}

fn texts(errors: &[ScanError]) -> Vec<String> {
    errors.iter().map(ToString::to_string).collect()
}

fn playlist_names(disc: &Disc) -> Vec<&str> {
    let playlists = disc.playlists.iter();
    playlists.map(|playlist| playlist.name.as_str()).collect()
}

fn pids(playlist: &PlaylistSummary) -> Vec<u16> {
    let streams = playlist.streams.iter();
    streams.map(|stream| stream.pid.get()).collect()
}

fn stream(playlist: &PlaylistSummary, pid: u16) -> &StreamSummary {
    let mut streams = playlist.streams.iter();
    streams.find(|stream| stream.pid == Pid::new(pid)).unwrap()
}

/// A playlist of the clip 00000, 100 s long.
fn playlist() -> Vec<u8> {
    PlaylistFile::default().build()
}

const PLAYLIST: &str = "BDMV/PLAYLIST/00000.mpls";
const CLIP: &str = "BDMV/CLIPINF/00000.clpi";
const STREAM: &str = "BDMV/STREAM/00000.m2ts";
const SSIF: &str = "BDMV/STREAM/SSIF/00000.ssif";

#[test]
fn a_disc_with_everything() {
    let clip = clip_file(&[
        (0x1011, 0x1B, [0x63, 0x30, 0, 0]), // 1080p, 25 fps
        AUDIO,
        (0x1200, 0x90, [b'e', b'n', b'g', 0]),
        (0x1A00, 0x92, [0, b'f', b'r', b'a']),
    ]);
    let play = PlaylistFile {
        in_time: 2_700_000,
        marks: &[(1, 0, 2_700_000)],
        ..PlaylistFile::default()
    }
    .build();
    let title = title_xml("Movie");
    let index = b"INDX0300\0\0";
    let size = index.len() + play.len() + clip.len() + 1000 + title.len() + 3;
    let disc = disc_with(&[
        ("BDSVM/", &[]),
        ("BDMV/index.bdmv", index),
        (PLAYLIST, &play),
        (CLIP, &clip),
        (STREAM, &[0; 1000]),
        (SSIF, &[0; 500]),
        ("BDMV/META/DL/bdmt_eng.xml", &title),
        ("BDMV/BDJO/00000.bdjo", b"x"),
        ("SNP/clip.mnv", b"x"),
        ("FilmIndex.xml", b"x"),
    ]);

    let bd = scan_intact(&disc, ScanMode::Metadata);
    assert_eq!(bd.volume_label, "DISC");
    assert_eq!(bd.disc_title.as_deref(), Some("Movie"));
    assert_eq!((bd.size, bd.interleaved_size), (size as u64, 500));
    assert!(bd.is_bd_plus);
    assert!(!bd.is_aacs_encrypted);
    assert_eq!(bd.extra_features().len(), 6);
    assert_eq!(bd.presentation_order(&PlaylistFilter::default()), [0]);
    assert_eq!(playlist_names(&bd), ["00000.MPLS"]);
    let playlist = &bd.playlists[0];
    assert_eq!(playlist.total_length, 40.0);
    assert_eq!(playlist.file_size, 1000);
    assert_eq!(playlist.interleaved_file_size, 500);
    assert_eq!(playlist.chapter_count, 1);
    assert_eq!(playlist.stream_count, 4);
    assert_eq!(playlist.clips.len(), 1);
    let clip = &playlist.clips[0];
    assert_eq!((clip.file_size, clip.interleaved_file_size), (1000, 500));

    // The stream file has no packets.
    let bd = scan_intact(&disc, ScanMode::Full);
    let playlist = &bd.playlists[0];
    assert_eq!(playlist.stream_count, 4);
    assert_eq!(pids(playlist), [0x1011, 0x1100, 0x1200, 0x1A00]);
    assert_eq!(playlist.streams[0].stream_type.name(), "AVC_VIDEO");
    assert_eq!(playlist.chapters.len(), 1);
    let chapter = &playlist.chapters[0];
    assert_eq!(
        (chapter.time_in, chapter.length, chapter.avg_rate),
        (0.0, 40.0, 0.0)
    );
}

#[test]
fn a_disc_without_stream_files() {
    let disc = disc_with(&[
        ("BDMV/BDJO/", &[]),
        ("BDMV/STREAM/SSIF/", &[]),
        (PLAYLIST, &playlist()),
        (CLIP, &clip_file(&[VIDEO])),
    ]);
    let bd = scan_intact(&disc, ScanMode::Metadata);
    assert!(bd.extra_features().is_empty());
    let playlist = &bd.playlists[0];
    assert_eq!(playlist.total_length, 100.0);
    assert_eq!((playlist.file_size, playlist.interleaved_file_size), (0, 0));
    let clip = &playlist.clips[0];
    assert_eq!((clip.file_size, clip.interleaved_file_size), (0, 0));
    assert_eq!((playlist.chapter_count, playlist.stream_count), (0, 1));
}

#[test]
fn a_disc_without_a_stream_directory_can_be_measured() {
    let disc = disc_with(&[(PLAYLIST, &playlist()), (CLIP, &clip_file(&[VIDEO]))]);
    let bd = scan_intact(&disc, ScanMode::Full);
    assert_eq!(bd.playlists[0].stream_count, 1);
    assert_eq!(bd.playlists[0].file_size, 0);
    assert!(!bd.playlists[0].clips[0].measured);
}

#[test]
fn a_disc_without_playlists() {
    let disc = disc_with(&[
        ("BDMV/PLAYLIST/", &[]),
        ("BDMV/CLIPINF/", &[]),
        ("BDMV/MovieObject.bdmv", b"x"),
    ]);
    let bd = scan_intact(&disc, ScanMode::Metadata);
    assert_eq!(bd.size, 1);
    assert_eq!(bd.disc_title, None);
    assert!(bd.playlists.is_empty());
}

#[test]
fn a_playlist_without_clips_has_no_streams() {
    let empty = PlaylistFile {
        clips: &[],
        ..PlaylistFile::default()
    };
    let disc = disc_with(&[("BDMV/CLIPINF/", &[]), (PLAYLIST, &empty.build())]);
    let bd = scan_intact(&disc, ScanMode::Metadata);
    let playlist = &bd.playlists[0];
    assert_eq!(playlist.stream_count, 0);
    assert!(playlist.streams.is_empty());
    assert_eq!(playlist.total_length.to_bits(), 0.0_f64.to_bits());
    assert!(!bd.is_50hz);
}

#[test]
fn streams_that_the_playlist_does_not_declare_are_hidden() {
    let french = (0x1101, 0x81, [0x61, b'f', b'r', b'a']);
    let hidden = |entries: &[_]| {
        let play = PlaylistFile {
            audio: &[0x1100],
            ..PlaylistFile::default()
        };
        let disc = disc_with(&[(PLAYLIST, &play.build()), (CLIP, &clip_file(entries))]);
        let bd = scan_intact(&disc, ScanMode::Metadata);
        let playlist = &bd.playlists[0];
        let mut hidden = pids(playlist);
        hidden.retain(|&pid| stream(playlist, pid).is_hidden);
        assert_eq!(playlist.has_hidden_streams(), !hidden.is_empty());
        hidden
    };
    assert_eq!(hidden(&[VIDEO, AUDIO, french]), [0x1011, 0x1101]);
    assert_eq!(hidden(&[AUDIO]), [0; 0]);
}

#[test]
fn a_playlist_that_repeats_a_clip_loops() {
    let of = |clips| {
        let file = PlaylistFile {
            clips,
            ..PlaylistFile::default()
        };
        file.build()
    };
    let clip = clip_file(&[AUDIO]);
    let bd = scan_intact(
        &disc_with(&[
            (PLAYLIST, &of(&["00000", "00000"])),
            ("BDMV/PLAYLIST/00001.mpls", &of(&["00000", "00001"])),
            (CLIP, &clip),
            ("BDMV/CLIPINF/00001.clpi", &clip),
        ]),
        ScanMode::Metadata,
    );
    let loops: Vec<bool> = bd.playlists.iter().map(|p| p.has_loops).collect();
    assert_eq!(loops, [true, false]);
    assert_eq!(bd.playlists[0].total_length, 200.0);
    assert_eq!(bd.presentation_order(&PlaylistFilter::default()), [1]);
    let everything = PlaylistFilter::everything();
    assert_eq!(bd.presentation_order(&everything), [0, 1]);
}

#[test]
fn further_angles_add_neither_length_nor_a_need_for_clip_information() {
    let play = PlaylistFile {
        in_time: 2_700_000,
        angles: &["00010", "00021"],
        ..PlaylistFile::default()
    };
    let disc = disc_with(&[
        (PLAYLIST, &play.build()),
        (CLIP, &clip_file(&[VIDEO, AUDIO])),
        (STREAM, &[0; 100]),
    ]);
    let bd = scan_intact(&disc, ScanMode::Metadata);
    let playlist = &bd.playlists[0];
    assert_eq!(playlist.total_length, 40.0);
    assert_eq!(playlist.file_size, 100);
    // Three times the video and once the audio.
    assert_eq!(playlist.stream_count, 4);
}

/// A disc of 100 s whose stream file has an audio unit, three video frames and,
/// unknown to the clip information, a graphics stream.
fn measurable_disc() -> MemFs {
    let mut file = tables(&[(0x1B, 0x1011), (0x81, 0x1100), (0x90, 0x1200)]);
    file.extend(packet(0x1100, true, &pes_pts(0xC0, 90_000, &[0xBB; 100])));
    file.extend([1, 2, 3].into_iter().flat_map(frame));
    disc_with(&[
        (PLAYLIST, &playlist()),
        (CLIP, &clip_file(&[VIDEO, AUDIO])),
        (STREAM, &file),
    ])
}

#[test]
fn a_full_scan_measures_clips_streams_and_totals() {
    let bd = scan_intact(&measurable_disc(), ScanMode::Full);
    let playlist = &bd.playlists[0];
    // 200 bytes of video over the 4 s of the clip and over the 2 s with data.
    let video = &playlist.streams[0];
    assert_eq!((video.bitrate, video.active_bitrate), (400, 800));
    assert!(video.description.contains("High Profile 4.1"));
    assert_eq!(playlist.streams[1].bitrate, 0);

    assert_eq!(playlist.clips.len(), 1);
    let clip = &playlist.clips[0];
    assert_eq!(clip.name, "00000.M2TS");
    assert_eq!(clip.display_name, "00000.M2TS");
    assert_eq!(clip.angle_index, 0);
    assert_eq!((clip.relative_time_in, clip.length), (0.0, 100.0));
    assert_eq!(clip.file_seconds, 1.0);
    assert_eq!(clip.payload_bytes, 300);
    assert_eq!(clip.packet_count, 6);
    assert_eq!(clip.packet_seconds, 4.0);
    assert_eq!(clip.packet_size(), 1152);
    assert_eq!(clip.packet_bit_rate(), 2304);
    let counts: Vec<_> = clip
        .streams
        .iter()
        .map(|stream| (stream.pid.get(), stream.payload_bytes, stream.packet_count))
        .collect();
    assert_eq!(counts, [(0x1011, 200, 3), (0x1100, 100, 1)]);

    assert_eq!(playlist.angle_count, 0);
    assert_eq!(playlist.total_packet_size(), 1152);
    assert_eq!(playlist.total_angle_packet_size(), 1152);
    assert_eq!(playlist.total_bit_rate(), 92);
    assert!(playlist.angle_totals().is_empty());
}

#[test]
fn the_mode_decides_what_is_known_of_a_stream() {
    let disc = measurable_disc();
    for (mode, has_detail, bitrate, size) in [
        (ScanMode::Metadata, false, 0, 0),
        (ScanMode::Codecs, true, 0, 0),
        (ScanMode::Full, true, 400, 1152),
    ] {
        let bd = scan_intact(&disc, mode);
        let playlist = &bd.playlists[0];
        let video = &playlist.streams[0];
        assert_eq!(video.description.contains("High Profile 4.1"), has_detail);
        assert_eq!(video.bitrate, bitrate);
        assert_eq!(video.active_bitrate, 2 * bitrate);
        assert_eq!(playlist.total_packet_size(), size);
        assert_eq!(playlist.clips[0].measured, mode == ScanMode::Full);
        assert_eq!(playlist.clips[0].payload_bytes > 0, mode == ScanMode::Full);
    }
}

#[test]
fn a_short_stream_file_is_only_noticed_when_it_is_measured() {
    let disc = |out_time| {
        let play = PlaylistFile {
            out_time,
            ..PlaylistFile::default()
        };
        disc_with(&[
            (PLAYLIST, &play.build()),
            (CLIP, &clip_file(&[VIDEO])),
            (STREAM, &video_file(&[1, 2, 3])),
        ])
    };
    let notices = |bd: &Disc| -> Vec<String> {
        let files = bd.short_stream_files();
        files.iter().map(ShortStreamFile::notice).collect()
    };
    let short = disc(4_500_000);
    assert_eq!(
        notices(&scan_intact(&short, ScanMode::Full)),
        ["00000.M2TS is shorter than declared: measured 4.0 s of 100.0 s (96.0 s missing)"]
    );
    // The same file is as long as it should be for a playlist of 4 s.
    let whole = scan_intact(&disc(180_000), ScanMode::Full);
    assert_eq!(notices(&whole), [""; 0]);
    for mode in [ScanMode::Metadata, ScanMode::Codecs] {
        assert_eq!(notices(&scan_intact(&short, mode)), [""; 0]);
    }
    let nothing = BTreeSet::new();
    let options = ScanOptions::default();
    let observers = ScanObservers::none();
    let report = open_fs(&short, ScanMode::Full, options, Some(&nothing), observers).unwrap();
    assert_eq!(notices(&report.disc), [""; 0]);
}

#[test]
fn a_stream_file_without_content_is_short() {
    for data in [&[][..], &[0xFF; 4096]] {
        let disc = disc_with(&[
            (PLAYLIST, &playlist()),
            (CLIP, &clip_file(&[VIDEO])),
            (STREAM, data),
        ]);
        let bd = scan_intact(&disc, ScanMode::Full);
        let clip = &bd.playlists[0].clips[0];
        assert!(clip.measured);
        assert!(clip.streams.is_empty());
        let short = bd.short_stream_files();
        assert_eq!(short.len(), 1);
        assert_eq!(
            short[0].notice(),
            "00000.M2TS is shorter than declared: \
             measured 0.0 s of 100.0 s (100.0 s missing)"
        );
    }
}

#[test]
fn fmts_files_are_stream_files() {
    let play = PlaylistFile {
        codec: *b"FMTS",
        ..PlaylistFile::default()
    };
    let disc = disc_with(&[
        (PLAYLIST, &play.build()),
        (CLIP, &clip_file(&[VIDEO])),
        ("BDMV/STREAM/00000.fmts", &[0; 200]),
    ]);
    let bd = scan_intact(&disc, ScanMode::Full);
    assert_eq!(bd.playlists[0].clips[0].name, "00000.FMTS");
    assert_eq!(bd.playlists[0].file_size, 200);
}

/// The interleaved file of a clip with or without a dependent view.
fn interleaved_file(has_mvc: bool) -> Vec<u8> {
    let entries = [(0x1B, 0x1011), (0x20, 0x1012)];
    let mut file = tables(&entries[..1 + usize::from(has_mvc)]);
    file.extend(frame(1));
    if has_mvc {
        file.extend(packet(0x1012, true, &pes_pts(0xE1, 90_000, &[0xCC; 50])));
    }
    file.extend([2, 3].into_iter().flat_map(frame));
    file
}

/// A 3D disc whose plain stream file has the content `plain`.
fn interleaved_disc(has_mvc: bool, plain: &[u8]) -> MemFs {
    disc_with(&[
        (PLAYLIST, &playlist()),
        (CLIP, &clip_file(&[VIDEO])),
        (STREAM, plain),
        (SSIF, &interleaved_file(has_mvc)),
    ])
}

#[test]
fn the_dependent_view_comes_from_the_interleaved_file() {
    let bd = scan_intact(&interleaved_disc(true, &[0; 192]), ScanMode::Full);
    let playlist = &bd.playlists[0];
    assert_eq!(pids(playlist), [0x1011, 0x1012]);
    assert_eq!(playlist.stream_count, 1);
    let mvc = stream(playlist, 0x1012);
    assert_eq!(mvc.stream_type.name(), "MVC_VIDEO");
    assert_eq!(mvc.codec_name, "MPEG-4 MVC Video");
    assert_eq!(mvc.description, "");
    assert!(mvc.ssif_only && !mvc.is_hidden);
    assert!(mvc.bitrate > 0);
    let clip = &playlist.clips[0];
    assert_eq!(clip.name, "00000.M2TS");
    assert_eq!(clip.display_name, "00000.SSIF");
    let counts: Vec<_> = clip
        .streams
        .iter()
        .map(|stream| (stream.pid.get(), stream.payload_bytes, stream.packet_count))
        .collect();
    assert_eq!(counts, [(0x1011, 200, 3), (0x1012, 50, 1)]);
}

/// Scans with and without the quick pass, which must not make a difference.
fn scan_both_ways(fs: &dyn DiscFs, mode: ScanMode) -> ScanReport {
    let with = scan(fs, mode);
    let options = ScanOptions {
        skip_quick_pass: true,
        ..ScanOptions::default()
    };
    let without = scan_with(fs, mode, options);
    assert_eq!(without.disc, with.disc);
    without
}

#[test]
fn a_scan_without_a_quick_pass_finds_the_dependent_view() {
    let disc = interleaved_disc(true, &[0; 192]);
    for mode in [ScanMode::Full, ScanMode::Codecs] {
        let bd = scan_both_ways(&disc, mode).disc;
        let mvc = stream(&bd.playlists[0], 0x1012);
        assert!(mvc.ssif_only);
        assert_eq!(mvc.bitrate > 0, mode == ScanMode::Full);
    }
    // An interleaved file does not have to have one.
    let bd = scan_both_ways(&interleaved_disc(false, &[0; 192]), ScanMode::Full).disc;
    assert_eq!(pids(&bd.playlists[0]), [0x1011]);
}

#[test]
fn a_scan_without_a_quick_pass_serves_every_playlist_of_a_clip() {
    let bd = scan_both_ways(&shared_clip_disc(), ScanMode::Full).disc;
    assert_eq!(bd.playlists.len(), 3);
    for playlist in &bd.playlists {
        assert!(playlist.streams.iter().any(|stream| stream.bitrate > 0));
    }
}

#[test]
fn only_the_quick_pass_reads_small_chunks() {
    let fs = WatchedFs::new(one_clip_disc(video_file(&[1, 2, 3]), None));
    let mut options = ScanOptions::default();
    scan_with(&fs, ScanMode::Full, options);
    let reads = fs.take_reads();
    assert!(reads.contains(&16_384));
    assert!(reads.contains(&262_144));

    options.skip_quick_pass = true;
    scan_with(&fs, ScanMode::Full, options);
    let reads = fs.take_reads();
    assert_eq!(reads[0], 262_144);
    assert!(reads.iter().all(|&size| size > 16_384), "{reads:?}");
}

#[test]
fn a_given_verdict_on_encryption_saves_the_reads() {
    let mut disc = one_clip_disc(video_file(&[1]), None);
    disc.add_file(&["AACS"], "Unit_Key_RO.inf", *b"key");
    let fs = WatchedFs::new(disc);
    let scan = |mode, aacs_encrypted| {
        let options = ScanOptions {
            aacs_encrypted,
            ..ScanOptions::default()
        };
        let disc = scan_with(&fs, mode, options).disc;
        (disc.is_aacs_encrypted, fs.take_reads().is_empty())
    };
    assert_eq!(scan(ScanMode::Metadata, None), (false, false));
    assert_eq!(scan(ScanMode::Metadata, Some(true)), (true, true));
    assert_eq!(scan(ScanMode::Metadata, Some(false)), (false, true));
    assert_eq!(scan(ScanMode::Codecs, Some(false)), (false, false));
}

#[test]
fn an_encrypted_disc_is_scanned_all_the_same() {
    let mut disc = one_clip_disc(aligned_unit(&[0]).repeat(2), None);
    disc.add_file(&["AACS"], "Unit_Key_RO.inf", []);
    for mode in [ScanMode::Metadata, ScanMode::Codecs, ScanMode::Full] {
        let bd = scan_intact(&disc, mode);
        assert!(bd.is_aacs_encrypted);
        assert_eq!(playlist_names(&bd), ["00000.MPLS"]);
        assert_eq!(bd.playlists[0].clips[0].measured, mode == ScanMode::Full);
    }
}
