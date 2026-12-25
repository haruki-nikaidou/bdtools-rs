//! What to read for a playlist, and where it goes on the timeline of the output.

use std::collections::{BTreeMap, BTreeSet};

use bdinfo::mpls::{ClipCodec, ClipRef, PlayItem, Playlist, StnStream, SubPath};

use crate::chapters::mpls::chapter_times;

/// The `SubPath_type` of text subtitles.
const TEXT_SUBTITLES: u8 = 4;

/// A part of a clip on the main path. All times are nanoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub clip: ClipRef,
    /// Where the part starts and ends, on the clock of the clip.
    pub in_ns: i64,
    pub out_ns: i64,
    /// Where the part starts in the output.
    pub offset_ns: i64,
}

/// A clip with text subtitles that runs beside the main path. All times are nanoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextStItem {
    pub clip: ClipRef,
    /// The part to read, on the clock of the clip.
    pub in_ns: i64,
    pub out_ns: i64,
    /// Added to a time on the clock of the clip, this gives the time in the output.
    pub shift_ns: i64,
}

/// Everything about a playlist that the reader needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistPlan {
    pub items: Vec<PlanItem>,
    pub duration_ns: u64,
    pub chapters_ns: Vec<u64>,
    /// ISO 639-2 codes by PID.
    pub languages: BTreeMap<u16, String>,
    pub textst: Vec<TextStItem>,
}

/// Works out the plan for a playlist. `angle` counts from 1; an item without that angle uses its
/// first one.
pub fn plan(playlist: &Playlist, angle: u8, keep_last_chapter: bool) -> PlaylistPlan {
    let mut items = Vec::with_capacity(playlist.items.len());
    let mut offset = 0;
    for item in &playlist.items {
        // A damaged item may end before it starts.
        let end = item.out_time.max(item.in_time);
        items.push(PlanItem {
            clip: clip_of_angle(item, angle).clone(),
            in_ns: ticks_to_ns(item.in_time.into()),
            out_ns: ticks_to_ns(end.into()),
            // Added up in ticks, so that the rounding does not add up, too.
            offset_ns: ticks_to_ns(offset),
        });
        offset += i64::from(end - item.in_time);
    }
    let textst = playlist
        .sub_paths
        .iter()
        .filter_map(|path| text_subtitles(path, &items))
        .collect();
    PlaylistPlan {
        items,
        duration_ns: ticks_to_ns(offset).unsigned_abs(),
        chapters_ns: chapter_times(playlist, keep_last_chapter),
        languages: languages(playlist),
        textst,
    }
}

/// The name of the stream file of a clip.
pub fn clip_file_name(clip: &ClipRef) -> String {
    let extension = match clip.codec {
        ClipCodec::M2ts => "m2ts",
        ClipCodec::Fmts => "fmts",
    };
    format!("{}.{extension}", clip.stem)
}

fn clip_of_angle(item: &PlayItem, angle: u8) -> &ClipRef {
    let other = usize::from(angle).checked_sub(2);
    other
        .and_then(|index| item.angles.get(index))
        .unwrap_or(&item.clip)
}

/// 45 kHz ticks to nanoseconds, rounded down.
fn ticks_to_ns(ticks: i64) -> i64 {
    (i128::from(ticks) * 200_000 / 9) as i64
}

fn text_subtitles(path: &SubPath, items: &[PlanItem]) -> Option<TextStItem> {
    if path.kind != TEXT_SUBTITLES {
        return None;
    }
    let subtitles = path.items.first()?;
    // A damaged playlist may name a play item that does not exist.
    let main = items.get(usize::from(subtitles.sync_play_item))?;
    let in_ns = ticks_to_ns(subtitles.in_time.into());
    let sync_ns = ticks_to_ns(subtitles.sync_start_pts.into());
    Some(TextStItem {
        clip: subtitles.clip.clone(),
        in_ns,
        out_ns: ticks_to_ns(subtitles.out_time.into()),
        shift_ns: sync_ns - main.in_ns + main.offset_ns - in_ns,
    })
}

/// The first play item that lists a PID decides about its language.
fn languages(playlist: &Playlist) -> BTreeMap<u16, String> {
    let mut seen = BTreeSet::new();
    let mut languages = BTreeMap::new();
    for item in &playlist.items {
        let table = &item.streams;
        let lists: [&[StnStream]; 6] = [
            &table.video,
            &table.audio,
            &table.pg,
            &table.ig,
            &table.secondary_audio,
            &table.secondary_video,
        ];
        for stream in lists.into_iter().flatten() {
            if seen.insert(stream.pid)
                && let Some(language) = &stream.language
            {
                languages.insert(stream.pid, language.clone());
            }
        }
    }
    languages
}

#[cfg(test)]
mod tests {
    use bdinfo::mpls::{self, Mark, StnTable, SubPlayItem};

    use super::*;

    const SECOND: u32 = 45_000;
    const NS: i64 = 1_000_000_000;

    fn clip(stem: &str) -> ClipRef {
        ClipRef {
            stem: stem.to_owned(),
            codec: ClipCodec::M2ts,
        }
    }

    fn item(stem: &str, in_time: u32, out_time: u32) -> PlayItem {
        PlayItem {
            clip: clip(stem),
            angles: Vec::new(),
            is_multi_angle: false,
            connection_condition: 1,
            stc_id: 0,
            in_time,
            out_time,
            streams: StnTable::default(),
        }
    }

    fn playlist(items: Vec<PlayItem>) -> Playlist {
        Playlist {
            name: "00000.MPLS".to_owned(),
            version: *b"0200",
            items,
            sub_paths: Vec::new(),
            marks: Vec::new(),
            mvc_base_view_r: false,
        }
    }

    fn stream(pid: u16, language: Option<&str>) -> StnStream {
        StnStream {
            pid,
            sub_path_id: None,
            sub_clip_id: None,
            coding_type: 0x81,
            format: 0,
            rate: 0,
            char_code: 0,
            language: language.map(str::to_owned),
        }
    }

    fn stems(plan: &PlaylistPlan) -> Vec<&str> {
        let items = plan.items.iter();
        items.map(|item| item.clip.stem.as_str()).collect()
    }

    #[test]
    fn ticks_are_converted_exactly_and_rounded_down() {
        for (ticks, ns) in [
            (0, 0),
            (1, 22_222),
            (2, 44_444),
            (5, 111_111),
            (9, 200_000),
            (45_000, NS),
            (45_001, NS + 22_222),
            (0x7FFF_FFFF, 47_721_858_822_222),
        ] {
            assert_eq!(ticks_to_ns(ticks), ns, "{ticks}");
        }
    }

    #[test]
    fn items_follow_each_other_without_adding_up_rounding() {
        let plan = plan(
            &playlist(vec![
                item("00001", 10 * SECOND, 12 * SECOND + 1),
                item("00002", 7, 8),
                item("00003", 0, 1),
                // Damaged: it ends before it starts.
                item("00004", 5 * SECOND, 4 * SECOND),
                item("00005", SECOND, 2 * SECOND),
            ]),
            1,
            false,
        );
        let items = plan.items.iter();
        let times: Vec<_> = items
            .map(|item| (item.in_ns, item.out_ns, item.offset_ns))
            .collect();
        assert_eq!(
            times,
            [
                (10 * NS, 12 * NS + 22_222, 0),
                (155_555, 177_777, 2 * NS + 22_222),
                (0, 22_222, 2 * NS + 44_444),
                // Three ticks are 66,666.7 ns.
                (5 * NS, 5 * NS, 2 * NS + 66_666),
                (NS, 2 * NS, 2 * NS + 66_666),
            ]
        );
        assert_eq!(plan.duration_ns, 3_000_066_666);
    }

    #[test]
    fn an_item_without_the_angle_uses_its_first_one() {
        let mut multi = item("00001", 0, 1);
        multi.is_multi_angle = true;
        multi.angles = vec![clip("00011"), clip("00021")];
        let playlist = playlist(vec![multi, item("00002", 0, 1)]);
        for (angle, expected) in [
            (0, "00001"),
            (1, "00001"),
            (2, "00011"),
            (3, "00021"),
            (4, "00001"),
        ] {
            assert_eq!(stems(&plan(&playlist, angle, false)), [expected, "00002"]);
        }
    }

    #[test]
    fn the_first_item_with_a_pid_decides_its_language() {
        let mut first = item("00001", 0, 1);
        first.streams.audio = vec![stream(0x1100, Some("jpn")), stream(0x1101, None)];
        let mut second = item("00002", 0, 1);
        second.streams.audio = vec![stream(0x1100, Some("eng")), stream(0x1101, Some("eng"))];
        second.streams.pg = vec![stream(0x1200, Some("deu"))];
        second.streams.secondary_audio = vec![stream(0x1A00, Some("fra"))];
        let plan = plan(&playlist(vec![first, second]), 1, false);
        let languages: Vec<_> = plan.languages.iter().collect();
        assert_eq!(
            languages,
            [
                (&0x1100, &"jpn".to_owned()),
                (&0x1200, &"deu".to_owned()),
                (&0x1A00, &"fra".to_owned()),
            ]
        );
    }

    #[test]
    fn text_subtitles_are_moved_to_their_play_item() {
        let subtitles = |sync_play_item, sync_start_pts| SubPlayItem {
            clip: clip("00100"),
            in_time: 100 * SECOND,
            out_time: 110 * SECOND,
            sync_play_item,
            sync_start_pts,
        };
        let path = |kind, items| SubPath {
            kind,
            is_repeat: false,
            items,
        };
        let mut playlist = playlist(vec![
            item("00001", 10 * SECOND, 40 * SECOND),
            item("00002", 5 * SECOND, 25 * SECOND),
        ]);
        playlist.sub_paths = vec![
            path(5, vec![subtitles(0, 0)]),
            path(4, Vec::new()),
            path(4, vec![subtitles(2, 0)]),
            // Only the first item counts.
            path(4, vec![subtitles(1, 7 * SECOND), subtitles(0, 0)]),
        ];
        let plan = plan(&playlist, 1, false);
        let [item] = &plan.textst[..] else {
            panic!("{} items", plan.textst.len());
        };
        assert_eq!(item.clip.stem, "00100");
        assert_eq!((item.in_ns, item.out_ns), (100 * NS, 110 * NS));
        // The first subtitle appears 2 s into the second item, which starts at 30 s.
        assert_eq!(item.in_ns + item.shift_ns, 32 * NS);
        assert_eq!(item.shift_ns, -68 * NS);
    }

    #[test]
    fn a_chapter_at_the_end_is_kept_on_request() {
        let mut playlist = playlist(vec![item("00001", 0, 60 * SECOND)]);
        for time in [0, 30 * SECOND, 56 * SECOND] {
            playlist.marks.push(Mark {
                kind: 1,
                play_item: 0,
                time,
                entry_es_pid: 0xFFFF,
                duration: 0,
            });
        }
        let seconds = |keep| {
            let plan = plan(&playlist, 1, keep);
            plan.chapters_ns
                .iter()
                .map(|ns| ns / 1_000_000_000)
                .collect::<Vec<_>>()
        };
        assert_eq!(seconds(false), [0, 30]);
        assert_eq!(seconds(true), [0, 30, 56]);
    }

    #[test]
    fn real_playlists_are_planned() {
        let fixture = |disc: &str, name: &str| {
            let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../bdinfo/tests/fixtures");
            let path = format!("{fixtures}/{disc}/BDMV/PLAYLIST/{name}");
            let playlist = mpls::parse(name, &std::fs::read(path).unwrap()).unwrap();
            plan(&playlist, 1, false)
        };
        // The numbers mkvmerge gives for the same files.
        let bunny = fixture("BigBuckBunny", "00000.mpls");
        assert_eq!(bunny.duration_ns, 30_113_400_000);
        assert_eq!(bunny.chapters_ns, [0]);
        let long = fixture("MultiPlaylist", "00002.mpls");
        assert_eq!(stems(&long), ["00033", "00011"]);
        assert_eq!(long.duration_ns, 1_660_000_000_000);
        assert_eq!(long.items[1].offset_ns, 20 * NS);
        let seconds = [0, 10, 20, 620, 1220, 1520].map(|second| second * 1_000_000_000);
        assert_eq!(long.chapters_ns, seconds);
    }
}
