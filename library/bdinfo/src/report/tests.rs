use super::*;
use crate::error::{BdError, ScanStage};
use crate::scan::{ChapterSummary, ClipStreamTally, ClipSummary, StreamSummary, fixtures};
use crate::stream::{Pid, TsStreamType};

#[test]
fn counted_agrees_the_noun_with_the_count() {
    assert_eq!(counted(0, "error"), "0 errors");
    assert_eq!(counted(1, "error"), "1 error");
    assert_eq!(counted(2, "stream file"), "2 stream files");
}

#[test]
fn a_clean_label_passes_through() {
    assert_eq!(file_name("MY_DISC"), "BDINFO.MY_DISC.txt");
    assert_eq!(file_name("BigBuckBunny"), "BDINFO.BigBuckBunny.txt");
    assert_eq!(file_name("Blu-Ray"), "BDINFO.Blu-Ray.txt");
    assert_eq!(file_name(""), "BDINFO..txt");
}

#[test]
fn illegal_and_control_characters_become_underscores() {
    assert_eq!(file_name(r"J:\"), "BDINFO.J__.txt");
    assert_eq!(file_name("a/b"), "BDINFO.a_b.txt");
    assert_eq!(file_name("x<y>z|?*\""), "BDINFO.x_y_z____.txt");
    assert_eq!(file_name("tab\there"), "BDINFO.tab_here.txt");
    assert_eq!(file_name(r"..\..\x"), "BDINFO..._.._x.txt");
}

/// A stream row without any values.
pub(super) fn stream(pid: u16, stream_type: TsStreamType) -> StreamSummary {
    StreamSummary {
        pid: Pid::new(pid),
        stream_type,
        codec_short_name: String::new(),
        codec_name: String::new(),
        codec_alt_name: "",
        bitrate: 0,
        active_bitrate: 0,
        language_name: String::new(),
        language_code: String::new(),
        description: String::new(),
        full_description: String::new(),
        channel_description: String::new(),
        sample_rate: 0,
        bit_depth: 0,
        channel_count: 0,
        height: 0,
        angle_index: 0,
        is_hidden: false,
        ssif_only: false,
    }
}

/// A measured clip that plays its whole file.
fn clip(name: &str, length: f64, packet_count: u64) -> ClipSummary {
    ClipSummary {
        packet_count,
        packet_seconds: length,
        file_seconds: length,
        ..fixtures::clip(name, length)
    }
}

fn playlist(name: &str, total_length: f64) -> PlaylistSummary {
    fixtures::playlist(name, total_length, Vec::new())
}

fn disc(playlists: Vec<PlaylistSummary>) -> Disc {
    Disc {
        volume_label: "FIXTURE".to_owned(),
        disc_title: None,
        size: 1_000_000_000,
        interleaved_size: 0,
        is_3d: false,
        is_50hz: false,
        is_uhd: false,
        is_aacs_encrypted: false,
        is_bd_plus: false,
        is_bd_java: false,
        is_dbox: false,
        is_psp: false,
        playlists,
    }
}

/// A disc with a stream of each kind, a measured clip and two chapters.
fn full_disc() -> Disc {
    let mut video = stream(4113, TsStreamType::HevcVideo);
    video.codec_short_name = "HEVC".to_owned();
    video.codec_name = "MPEG-H HEVC Video".to_owned();
    video.codec_alt_name = "HEVC";
    video.bitrate = 5_975_000;
    video.description = "2160p / 23.976 fps".to_owned();
    video.full_description = "2160p / 23.976 fps / HDR10".to_owned();

    let mut audio = stream(4352, TsStreamType::DtsHdMasterAudio);
    audio.codec_short_name = "DTS-HD MA".to_owned();
    audio.codec_name = "DTS-HD Master Audio".to_owned();
    audio.codec_alt_name = "DTS-HD Master";
    audio.bitrate = 2_046_000;
    audio.language_name = "Japanese".to_owned();
    audio.language_code = "jpn".to_owned();
    audio.description = "5.1 / 48 kHz / 24-bit".to_owned();
    audio.full_description = "5.1 / 48 kHz /  2046 kbps / 24-bit".to_owned();
    audio.channel_description = "5.1".to_owned();
    audio.sample_rate = 48_000;
    audio.bit_depth = 24;
    audio.channel_count = 5;
    audio.is_hidden = true;

    let mut graphics = stream(4608, TsStreamType::PresentationGraphics);
    graphics.codec_short_name = "PGS".to_owned();
    graphics.codec_name = "Presentation Graphics".to_owned();
    graphics.bitrate = 19_125;
    graphics.language_name = "English".to_owned();
    graphics.language_code = "eng".to_owned();

    let mut text = stream(6144, TsStreamType::Subtitle);
    text.codec_short_name = "TextST".to_owned();
    text.codec_name = "Text Subtitles".to_owned();
    text.bitrate = 1_500;
    text.language_name = "English".to_owned();
    text.language_code = "eng".to_owned();

    let mut main_clip = clip("00001.M2TS", 120.5, 500_000);
    main_clip.streams = vec![
        ClipStreamTally {
            pid: Pid::new(4113),
            stream_type: TsStreamType::HevcVideo,
            codec_short_name: "HEVC".to_owned(),
            payload_bytes: 90_000_000,
            packet_count: 480_000,
        },
        ClipStreamTally {
            pid: Pid::new(4352),
            stream_type: TsStreamType::DtsHdMasterAudio,
            codec_short_name: "DTS-HD MA".to_owned(),
            payload_bytes: 5_000_000,
            packet_count: 30_000,
        },
    ];

    let mut list = playlist("00001.MPLS", 120.5);
    list.chapter_count = 2;
    list.stream_count = 4;
    list.streams = vec![video, audio, graphics, text];
    list.clips = vec![main_clip];
    list.chapters = vec![
        ChapterSummary {
            time_in: 0.0,
            length: 60.25,
            avg_rate: 6_000_000.0,
            max_1sec_rate: 8_000_000.0,
            max_1sec_time: 10.0,
            max_5sec_rate: 7_500_000.0,
            max_5sec_time: 12.0,
            max_10sec_rate: 7_000_000.0,
            max_10sec_time: 15.0,
            avg_frame_size: 31_000.4,
            max_frame_size: 95_000.6,
            max_frame_time: 20.0,
        },
        ChapterSummary {
            time_in: 60.25,
            length: 60.25,
            avg_rate: 0.0,
            max_1sec_rate: 0.0,
            max_1sec_time: 0.0,
            max_5sec_rate: 0.0,
            max_5sec_time: 0.0,
            max_10sec_rate: 0.0,
            max_10sec_time: 0.0,
            avg_frame_size: 0.0,
            max_frame_size: 0.0,
            max_frame_time: 0.0,
        },
    ];

    let mut scanned = disc(vec![list]);
    scanned.disc_title = Some("FIXTURE: THE MOVIE".to_owned());
    scanned.is_uhd = true;
    scanned.is_bd_java = true;
    scanned
}

/// The report of [`full_disc`] with LF line ends.
const FULL_REPORT: &str = r"Disc Title:     FIXTURE: THE MOVIE
Disc Label:     FIXTURE
Disc Size:      1,000,000,000 bytes
Protection:     AACS2
Extras:         Ultra HD, BD-Java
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


********************
PLAYLIST: 00001.MPLS
********************

<--- BEGIN FORUMS PASTE --->
[code]
                                                                                                                      Total        Video                                                                           
Title                                                           Codec   Length    Movie Size        Disc Size         Bitrate      Bitrate      Main Audio Track                          Secondary Audio Track    
-----                                                           ------  -------   --------------    ----------------  -----------  -----------  ------------------                        ---------------------    
00001.MPLS                                                      HEVC    00:02:00  96,000,000        1,000,000,000     6.37 Mbps    5.98 Mbps    DTS-HD Master 5.1 2046 kbps (48kHz/24-bit)                         
[/code]

[code]
DISC INFO:
Disc Title:     FIXTURE: THE MOVIE
Disc Label:     FIXTURE
Disc Size:      1,000,000,000 bytes
Protection:     AACS2
Extras:         Ultra HD, BD-Java
BDInfo:         0.8.0.1b

PLAYLIST REPORT:

Name:           00001.MPLS
Length:         00:02:00.500 (h:m:s.ms)
Size:           96,000,000 bytes
Total Bitrate:  6.37 Mbps

(*) Indicates included stream hidden by this playlist.

VIDEO:

Codec                   Bitrate             Description     
---------------         -------------       -----------     
MPEG-H HEVC Video       5,975 kbps          2160p / 23.976 fps / HDR10

AUDIO:

Codec                           Language        Bitrate         Description     
---------------                 -------------   -------------   -----------     
* DTS-HD Master Audio           Japanese         2046 kbps      5.1 / 48 kHz /  2046 kbps / 24-bit

SUBTITLES:

Codec                           Language        Bitrate         Description     
---------------                 -------------   -------------   -----------     
Presentation Graphics           English         19.12 kbps                      

TEXT:

Codec                           Language        Bitrate         Description     
---------------                 -------------   -------------   -----------     
Text Subtitles                  English          1.50 kbps                      

FILES:

Name            Time In         Length          Size            Total Bitrate   
--------------- -------------   -------------   -------------   -------------   
00001.M2TS      0:00:00.000     0:02:00.500     96,000,000       6,373 kbps     

CHAPTERS:

Number          Time In         Length          Avg Video Rate  Max 1-Sec Rate  Max 1-Sec Time  Max 5-Sec Rate  Max 5-Sec Time  Max 10Sec Rate  Max 10Sec Time  Avg Frame Size  Max Frame Size  Max Frame Time  
------          -------------   -------------   --------------  --------------  --------------  --------------  --------------  --------------  --------------  --------------  --------------  --------------  
1               0:00:00.000     0:01:00.250      6,000 kbps      8,000 kbps     00:00:10.000     7,500 kbps     00:00:12.000     7,000 kbps     00:00:15.000     31,000 bytes    95,001 bytes   00:00:20.000    
2               0:01:00.250     0:01:00.250          0 kbps          0 kbps     00:00:00.000         0 kbps     00:00:00.000         0 kbps     00:00:00.000          0 bytes         0 bytes   00:00:00.000    

STREAM DIAGNOSTICS:

File            PID             Type            Codec           Language                Seconds                     Bitrate                  Bytes        Packets       
----------      -------------   -----           ----------      -------------           --------------          ---------------         --------------  -----------     
00001.M2TS      4113 (0x1011)   0x24            HEVC                                    120.500                   5,975 kbps                90,000,000      480,000     
00001.M2TS      4352 (0x1100)   0x86            DTS-HD MA       jpn (Japanese)          120.500                     332 kbps                 5,000,000       30,000     

[/code]
<---- END FORUMS PASTE ---->

QUICK SUMMARY:

Disc Title:     FIXTURE: THE MOVIE
Disc Label:     FIXTURE
Disc Size:      1,000,000,000 bytes
Protection:     AACS2
Playlist:       00001.MPLS
Size:           96,000,000 bytes
Length:         00:02:00.500
Total Bitrate:  6.37 Mbps
Video:          MPEG-H HEVC Video / 5,975 kbps / 2160p / 23.976 fps / HDR10
* Audio:        Japanese / DTS-HD Master Audio / 5.1 / 48 kHz /  2046 kbps / 24-bit
Subtitle:       English / 19.12 kbps

";

const DIAGNOSTICS_SECTION: &str = r"
STREAM DIAGNOSTICS:

File            PID             Type            Codec           Language                Seconds                     Bitrate                  Bytes        Packets       
----------      -------------   -----           ----------      -------------           --------------          ---------------         --------------  -----------     
00001.M2TS      4113 (0x1011)   0x24            HEVC                                    120.500                   5,975 kbps                90,000,000      480,000     
00001.M2TS      4352 (0x1100)   0x86            DTS-HD MA       jpn (Japanese)          120.500                     332 kbps                 5,000,000       30,000     
";

const QUICK_SUMMARY_SECTION: &str = r"QUICK SUMMARY:

Disc Title:     FIXTURE: THE MOVIE
Disc Label:     FIXTURE
Disc Size:      1,000,000,000 bytes
Protection:     AACS2
Playlist:       00001.MPLS
Size:           96,000,000 bytes
Length:         00:02:00.500
Total Bitrate:  6.37 Mbps
Video:          MPEG-H HEVC Video / 5,975 kbps / 2160p / 23.976 fps / HDR10
* Audio:        Japanese / DTS-HD Master Audio / 5.1 / 48 kHz /  2046 kbps / 24-bit
Subtitle:       English / 19.12 kbps

";

#[test]
fn render_pins_the_full_fixture_report_bytes() {
    assert_eq!(render(&full_disc(), &[]), FULL_REPORT.replace('\n', "\r\n"));
}

#[test]
fn the_default_options_are_the_locked_render() {
    let defaults = RenderOptions::default();
    assert!(defaults.stream_diagnostics);
    assert!(defaults.quick_summary);
    let scanned = full_disc();
    assert_eq!(
        render_with(&scanned, &[0], &[], defaults),
        render(&scanned, &[])
    );
}

#[test]
fn stream_diagnostics_off_omits_exactly_that_section() {
    assert!(FULL_REPORT.contains(DIAGNOSTICS_SECTION));
    let expected = FULL_REPORT
        .replace(DIAGNOSTICS_SECTION, "")
        .replace('\n', "\r\n");
    let options = RenderOptions {
        stream_diagnostics: false,
        quick_summary: true,
    };
    assert_eq!(render_with(&full_disc(), &[0], &[], options), expected);
}

#[test]
fn quick_summary_off_omits_exactly_that_block() {
    assert!(FULL_REPORT.contains(QUICK_SUMMARY_SECTION));
    let expected = FULL_REPORT
        .replace(QUICK_SUMMARY_SECTION, "")
        .replace('\n', "\r\n");
    let options = RenderOptions {
        stream_diagnostics: true,
        quick_summary: false,
    };
    assert_eq!(render_with(&full_disc(), &[0], &[], options), expected);
}

#[test]
fn both_sections_off_omit_both_and_nothing_else() {
    let expected = FULL_REPORT
        .replace(DIAGNOSTICS_SECTION, "")
        .replace(QUICK_SUMMARY_SECTION, "")
        .replace('\n', "\r\n");
    let options = RenderOptions {
        stream_diagnostics: false,
        quick_summary: false,
    };
    assert_eq!(render_with(&full_disc(), &[0], &[], options), expected);
}

#[test]
fn render_with_skips_an_out_of_range_index() {
    let scanned = full_disc();
    let header_only = render_with(&scanned, &[7], &[], RenderOptions::default());
    assert!(header_only.contains("INCLUDES FORUMS REPORT FOR:"));
    assert!(!header_only.contains("PLAYLIST:"));
}

#[test]
fn scan_errors_render_the_warning_block() {
    let errors = [ScanError {
        file: "00001.M2TS".to_owned(),
        stage: ScanStage::StreamFile,
        reason: BdError::StructureNotFound,
    }];
    let rendered = render_with(&disc(Vec::new()), &[], &errors, RenderOptions::default());
    assert!(rendered.contains("WARNING: File errors were encountered during scan:\r\n"));
    assert!(
        rendered.contains(format!("\r\n00001.M2TS\t{}\r\n", BdError::StructureNotFound).as_str())
    );
}

#[test]
fn a_damaged_scan_adds_only_the_warning_block_to_the_pinned_report() {
    let errors = [ScanError {
        file: "00001.M2TS".to_owned(),
        stage: ScanStage::StreamFile,
        reason: BdError::StructureNotFound,
    }];
    let scanned = full_disc();
    let damaged = render(&scanned, &errors);
    let block = format!(
        "WARNING: File errors were encountered during scan:\r\n\r\n00001.M2TS\t{}\r\n",
        BdError::StructureNotFound
    );
    let banner = "\r\n********************";
    let expected = render(&scanned, &[]).replacen(banner, format!("{block}{banner}").as_str(), 1);
    assert_eq!(damaged, expected);
}

#[test]
fn protection_prefers_bd_plus_over_uhd_and_defaults_to_aacs() {
    let mut scanned = disc(Vec::new());
    assert!(render(&scanned, &[]).contains("Protection:     AACS\r\n"));
    scanned.is_uhd = true;
    scanned.is_bd_plus = true;
    assert!(render(&scanned, &[]).contains("Protection:     BD+\r\n"));
}

#[test]
fn an_empty_disc_title_is_skipped_like_a_missing_one() {
    let mut scanned = disc(Vec::new());
    scanned.disc_title = Some(String::new());
    let rendered = render(&scanned, &[]);
    assert!(!rendered.contains("Disc Title:"));
    assert!(!rendered.contains("Extras:"));
}

/// A playlist with one measured clip of 60 s.
fn presented(streams: Vec<StreamSummary>) -> PlaylistSummary {
    let mut list = playlist("00002.MPLS", 60.0);
    list.clips = vec![clip("00002.M2TS", 60.0, 100_000)];
    list.streams = streams;
    list
}

#[test]
fn a_playlist_without_video_or_audio_renders_empty_forums_cells() {
    let scanned = disc(vec![presented(Vec::new())]);
    let rendered = render(&scanned, &[]);
    let prefix = format!("{:<64}{:<8}{:<10}", "00002.MPLS", "", "00:01:00");
    assert!(rendered.contains(&prefix));
    assert!(rendered.contains("19,200,000        1,000,000,000     2.56 Mbps     Mbps"));
    assert!(!rendered.contains("VIDEO:"));
    assert!(!rendered.contains("AUDIO:"));
    assert!(!rendered.contains("SUBTITLES:"));
    assert!(!rendered.contains("TEXT:"));
}

#[test]
fn a_rateless_audio_track_renders_without_kbps_or_khz_suffixes() {
    let mut audio = stream(4352, TsStreamType::LpcmAudio);
    audio.codec_alt_name = "LPCM";
    audio.channel_description = "2.0".to_owned();
    let scanned = disc(vec![presented(vec![audio])]);
    let rendered = render(&scanned, &[]);
    assert!(rendered.contains("LPCM 2.0                                  "));
    assert!(rendered.contains("    0 kbps"));
}

/// A disc with two additional angles, of which only the first has a clip.
fn angled_disc() -> Disc {
    let mut video = stream(4113, TsStreamType::AvcVideo);
    video.codec_name = "MPEG-4 AVC Video".to_owned();
    video.codec_alt_name = "AVC";
    video.bitrate = 24_000_000;
    let mut angle_one = video.clone();
    angle_one.angle_index = 1;
    angle_one.bitrate = 23_000_000;
    angle_one.active_bitrate = 23_500_000;
    let mut angle_two = video.clone();
    angle_two.angle_index = 2;

    let main_clip = clip("00010.M2TS", 30.0, 50_000);
    let mut angle_clip = clip("00011.M2TS", 30.0, 40_000);
    angle_clip.angle_index = 1;

    let mut list = playlist("00010.MPLS", 30.0);
    list.angle_count = 2;
    list.streams = vec![video, angle_one, angle_two];
    list.clips = vec![main_clip, angle_clip];
    disc(vec![list])
}

#[test]
fn an_angled_playlist_reports_per_angle_lines_and_suffixes() {
    let rendered = render(&angled_disc(), &[]);
    assert!(rendered.contains(
        "Angle 1 Length:         00:00:30.000 (h:mm:ss.ms) / 00:00:30.000 (h:mm:ss.ms)\r\n"
    ));
    assert!(rendered.contains("Angle 1 Size:           7,680,000 bytes / 7,680,000 bytes\r\n"));
    assert!(rendered.contains("Angle 1 Total Bitrate:  2.05 Mbps / 2.05 Mbps\r\n"));
    assert!(rendered.contains(
        "Angle 2 Length:         00:00:00.000 (h:mm:ss.ms) / 00:00:30.000 (h:mm:ss.ms)\r\n"
    ));
    assert!(rendered.contains("Angle 2 Size:           0 bytes / 9,600,000 bytes\r\n"));
    assert!(rendered.contains("Angle 2 Total Bitrate:  0.00 Mbps / 2.56 Mbps\r\n"));
    assert!(rendered.contains("All Angles Length:      00:01:00.000 (h:m:s.ms)\r\n"));
    assert!(rendered.contains("All Angles Size:        17,280,000 bytes\r\n"));
    assert!(rendered.contains("All Angles Bitrate:     2.30 Mbps\r\n"));
    assert!(rendered.contains("MPEG-4 AVC Video (1)    23,000 (23500) kbps"));
    assert!(rendered.contains("MPEG-4 AVC Video (2)    24,000 (0) kbps"));
    assert!(rendered.contains("00011.M2TS (1)  "));
}

#[test]
fn a_zero_length_angle_with_bytes_renders_a_zero_rate() {
    let mut scanned = angled_disc();
    let mut broken_clip = clip("00012.M2TS", 0.0, 10_000);
    broken_clip.angle_index = 2;
    for list in &mut scanned.playlists {
        list.clips.push(broken_clip.clone());
    }
    let rendered = render_with(&scanned, &[0], &[], RenderOptions::default());
    assert!(
        rendered.contains("Angle 2 Total Bitrate:  0.00 Mbps"),
        "{rendered}"
    );

    for list in &mut scanned.playlists {
        list.total_length = 0.0;
    }
    let rendered = render_with(&scanned, &[0], &[], RenderOptions::default());
    assert!(
        rendered.contains("Angle 1 Total Bitrate:  2.05 Mbps / 0.00 Mbps"),
        "{rendered}"
    );
}

#[test]
fn a_zero_length_playlist_renders_zero_angle_timeline_rates() {
    let mut scanned = angled_disc();
    for list in &mut scanned.playlists {
        list.total_length = 0.0;
        list.clips.clear();
        list.chapters.clear();
    }
    let rendered = render_with(&scanned, &[0], &[], RenderOptions::default());
    assert!(rendered.contains("Angle 1 Total Bitrate:  0.00 Mbps / 0.00 Mbps\r\n"));
}

#[test]
fn diagnostics_deduplicate_clips_and_skip_unpresented_tallies() {
    let mut video = stream(4113, TsStreamType::AvcVideo);
    video.codec_name = "MPEG-4 AVC Video".to_owned();
    let tally = ClipStreamTally {
        pid: Pid::new(4113),
        stream_type: TsStreamType::AvcVideo,
        codec_short_name: "AVC".to_owned(),
        payload_bytes: 1_000_000,
        packet_count: 6_000,
    };
    let unpresented = ClipStreamTally {
        pid: Pid::new(4400),
        stream_type: TsStreamType::Ac3Audio,
        codec_short_name: "AC3".to_owned(),
        payload_bytes: 1,
        packet_count: 1,
    };
    let mut first = clip("00020.M2TS", 10.0, 10_000);
    first.streams = vec![tally.clone(), unpresented];
    let mut replay = clip("00020.M2TS", 10.0, 10_000);
    replay.streams = vec![tally.clone()];
    let mut empty = clip("00021.M2TS", 10.0, 10_000);
    empty.streams = Vec::new();
    let mut unmeasured = clip("00022.M2TS", 0.0, 0);
    unmeasured.file_seconds = 0.0;
    unmeasured.streams = vec![tally];

    let mut list = playlist("00020.MPLS", 30.0);
    list.streams = vec![video];
    list.clips = vec![first, replay, empty, unmeasured];
    let rendered = render_with(&disc(vec![list]), &[0], &[], RenderOptions::default());

    assert_eq!(rendered.matches("00020.M2TS      4113 (0x1011)").count(), 1);
    assert!(!rendered.contains("4400"));
    assert!(!rendered.contains("00021.M2TS      4113"));
    assert!(rendered.contains("00022.M2TS      4113 (0x1011)   0x1B            AVC"));
    let zero_seconds = format!("{:<24}{:<24}", "", "0");
    assert!(rendered.contains(&zero_seconds));
    assert!(rendered.contains("      0 kbps"));
}

#[test]
fn a_3d_clip_is_named_by_its_ssif_file() {
    let mut list = presented(vec![stream(4113, TsStreamType::AvcVideo)]);
    let mut interleaved = clip("00002.M2TS", 60.0, 100_000);
    interleaved.display_name = "00002.SSIF".to_owned();
    interleaved.streams = vec![ClipStreamTally {
        pid: Pid::new(4113),
        stream_type: TsStreamType::AvcVideo,
        codec_short_name: "AVC".to_owned(),
        payload_bytes: 1_000_000,
        packet_count: 6_000,
    }];
    list.clips = vec![interleaved];
    let scanned = disc(vec![list]);

    let rendered = render(&scanned, &[]);
    assert!(rendered.contains("00002.SSIF      0:00:00.000"));
    assert!(rendered.contains("00002.SSIF      4113 (0x1011)"));
}
