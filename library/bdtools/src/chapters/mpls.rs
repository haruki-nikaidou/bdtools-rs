//! Chapters of Blu-ray playlists.

use bdinfo::mpls::Playlist;

/// The magic bytes of a playlist file.
pub(super) const MAGIC: &[u8] = b"MPLS";

/// The kind of mark that starts a chapter.
const ENTRY_MARK: u8 = 1;

/// Discs often end with a mark right in front of the end that is not a real chapter; this is the
/// longest such chapter, in ticks.
const MAX_FINAL_CHAPTER: u64 = 5 * 45_000;

/// The chapter starts on the timeline of the whole playlist in nanoseconds, in ascending order.
/// A last chapter that begins within 5 seconds of the end is dropped unless `keep_last` is set.
pub fn chapter_times(playlist: &Playlist, keep_last: bool) -> Vec<u64> {
    // The item offsets, followed by the end of the playlist.
    let mut offsets = vec![0];
    let mut end = 0;
    for item in &playlist.items {
        end += u64::from(item.out_time.saturating_sub(item.in_time));
        offsets.push(end);
    }
    let mut ticks = Vec::with_capacity(playlist.marks.len());
    for mark in &playlist.marks {
        let index = usize::from(mark.play_item);
        // A damaged playlist may have marks for items that do not exist.
        if let Some(item) = playlist.items.get(index)
            && mark.kind == ENTRY_MARK
        {
            let position = u64::from(mark.time) + offsets[index];
            ticks.push(position.saturating_sub(u64::from(item.in_time)));
        }
    }
    ticks.sort_unstable();
    if !keep_last {
        ticks.pop_if(|last| *last + MAX_FINAL_CHAPTER >= end);
    }
    ticks.into_iter().map(ticks_to_ns).collect()
}

/// 45 kHz ticks to nanoseconds. All play items together last less than 2^47 ticks, so nothing
/// overflows.
fn ticks_to_ns(ticks: u64) -> u64 {
    (u128::from(ticks) * 200_000 / 9) as u64
}

#[cfg(test)]
mod tests {
    use bdinfo::mpls::{ClipCodec, ClipRef, Mark, PlayItem, StnTable};

    use super::*;

    const SECOND: u32 = 45_000;

    fn playlist(items: &[(u32, u32)], marks: &[(u8, u16, u32)]) -> Playlist {
        let item = |&(in_time, out_time): &(u32, u32)| PlayItem {
            clip: ClipRef {
                stem: "00001".to_owned(),
                codec: ClipCodec::M2ts,
            },
            angles: Vec::new(),
            is_multi_angle: false,
            connection_condition: 1,
            stc_id: 0,
            in_time,
            out_time,
            streams: StnTable::default(),
        };
        let mark = |&(kind, play_item, time): &(u8, u16, u32)| Mark {
            kind,
            play_item,
            time,
            entry_es_pid: 0xFFFF,
            duration: 0,
        };
        Playlist {
            name: "00000.MPLS".to_owned(),
            version: *b"0200",
            items: items.iter().map(item).collect(),
            sub_paths: Vec::new(),
            marks: marks.iter().map(mark).collect(),
            mvc_base_view_r: false,
        }
    }

    #[test]
    fn marks_are_placed_on_the_common_timeline() {
        let playlist = playlist(
            &[(10 * SECOND, 20 * SECOND), (SECOND, 31 * SECOND)],
            &[
                (1, 1, SECOND + 1),
                (1, 0, 10 * SECOND),
                (2, 0, 12 * SECOND),
                (1, 0, 15 * SECOND),
                (1, 2, 15 * SECOND),
            ],
        );
        assert_eq!(
            chapter_times(&playlist, false),
            [0, 5_000_000_000, 10_000_022_222]
        );
    }

    #[test]
    fn a_chapter_at_the_very_end_is_dropped() {
        for (time, is_kept) in [(5 * SECOND, false), (5 * SECOND - 1, true)] {
            let playlist = playlist(&[(0, 10 * SECOND)], &[(1, 0, 0), (1, 0, time)]);
            let expected = if is_kept { 2 } else { 1 };
            assert_eq!(chapter_times(&playlist, false).len(), expected, "{time}");
            assert_eq!(chapter_times(&playlist, true).len(), 2);
        }
    }

    #[test]
    fn an_empty_playlist_has_no_chapters() {
        assert!(chapter_times(&playlist(&[], &[(1, 0, 0)]), false).is_empty());
    }
}
