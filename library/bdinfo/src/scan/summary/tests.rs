use super::*;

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
