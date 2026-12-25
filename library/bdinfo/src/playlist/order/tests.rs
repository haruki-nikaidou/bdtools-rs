use super::*;
use crate::scan::fixtures;

fn playlist(name: &str, total_length: f64, has_loops: bool, clips: &[&str]) -> PlaylistSummary {
    PlaylistSummary {
        has_loops,
        ..fixtures::playlist(name, total_length, fixtures::clips(clips, total_length))
    }
}

fn names(playlists: &[PlaylistSummary], order: &[usize]) -> Vec<String> {
    order.iter().map(|&i| playlists[i].name.clone()).collect()
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

#[test]
fn orders_groups_by_first_appearance_of_a_shared_clip() {
    let playlists = [
        playlist("A.MPLS", 100.0, false, &["X.M2TS", "Y.M2TS"]),
        playlist("B.MPLS", 50.0, false, &["Y.M2TS"]),
        playlist("C.MPLS", 70.0, false, &["Z.M2TS"]),
    ];
    let order = presentation_order(&playlists, &PlaylistFilter::default());
    assert_eq!(names(&playlists, &order), ["A.MPLS", "B.MPLS", "C.MPLS"]);
    let groups = presentation_groups(&playlists, &PlaylistFilter::default());
    assert_eq!(groups, [vec![0, 1], vec![2]]);
}

#[test]
fn groups_chain_through_a_shared_member() {
    // D has a clip in common with B only.
    let playlists = [
        playlist("A.MPLS", 100.0, false, &["X.M2TS", "Y.M2TS"]),
        playlist("B.MPLS", 50.0, false, &["Y.M2TS", "W.M2TS"]),
        playlist("C.MPLS", 70.0, false, &["Z.M2TS"]),
        playlist("D.MPLS", 30.0, false, &["W.M2TS"]),
    ];
    let order = presentation_order(&playlists, &PlaylistFilter::default());
    assert_eq!(
        names(&playlists, &order),
        ["A.MPLS", "B.MPLS", "D.MPLS", "C.MPLS"]
    );
}

#[test]
fn equal_lengths_fall_back_to_ordinal_names() {
    let playlists = [
        playlist("00010.MPLS", 60.0, false, &["B.M2TS"]),
        playlist("00002.MPLS", 60.0, false, &["A.M2TS"]),
        playlist("00001.MPLS", 30.0, false, &["C.M2TS"]),
    ];
    let order = presentation_order(&playlists, &PlaylistFilter::default());
    assert_eq!(
        names(&playlists, &order),
        ["00002.MPLS", "00010.MPLS", "00001.MPLS"]
    );
}

#[test]
fn short_filter_drops_below_the_threshold_only() {
    let playlists = [
        playlist("SHORT.MPLS", 19.999, false, &["A.M2TS"]),
        playlist("EDGE.MPLS", 20.0, false, &["B.M2TS"]),
    ];
    let order = presentation_order(&playlists, &PlaylistFilter::default());
    assert_eq!(names(&playlists, &order), ["EDGE.MPLS"]);

    let keep_short = PlaylistFilter {
        filter_short_playlists: false,
        ..PlaylistFilter::default()
    };
    assert_eq!(presentation_order(&playlists, &keep_short).len(), 2);
}

#[test]
fn looping_filter_is_independent_of_the_short_filter() {
    let playlists = [
        playlist("LOOP.MPLS", 100.0, true, &["A.M2TS"]),
        playlist("PLAIN.MPLS", 90.0, false, &["B.M2TS"]),
    ];
    let order = presentation_order(&playlists, &PlaylistFilter::default());
    assert_eq!(names(&playlists, &order), ["PLAIN.MPLS"]);

    let keep_loops = PlaylistFilter {
        filter_looping_playlists: false,
        ..PlaylistFilter::default()
    };
    let order = presentation_order(&playlists, &keep_loops);
    assert_eq!(names(&playlists, &order), ["LOOP.MPLS", "PLAIN.MPLS"]);

    let playlists = [
        playlist("TINY.MPLS", 1.0, true, &["A.M2TS"]),
        playlist("B.MPLS", 2.0, false, &[]),
    ];
    let order = presentation_order(&playlists, &PlaylistFilter::everything());
    assert_eq!(order.len(), 2);
}

#[test]
fn empty_input_yields_an_empty_order() {
    assert!(presentation_order(&[], &PlaylistFilter::default()).is_empty());
    assert!(presentation_groups(&[], &PlaylistFilter::default()).is_empty());
}

#[test]
fn table_rows_pair_each_playlist_with_its_group_number() {
    let playlists = [
        playlist("A.MPLS", 100.0, false, &["X.M2TS", "Y.M2TS"]),
        playlist("B.MPLS", 50.0, false, &["Y.M2TS"]),
        playlist("C.MPLS", 70.0, false, &["Z.M2TS"]),
        playlist("D.MPLS", 5.0, false, &["W.M2TS"]),
    ];
    assert_eq!(
        table_rows(&playlists, &PlaylistFilter::default()),
        [(1, 0), (1, 1), (2, 2)]
    );
    assert!(table_rows(&[], &PlaylistFilter::default()).is_empty());
}

#[test]
fn table_rows_follow_the_given_filter() {
    let playlists = [
        playlist("00001.MPLS", 3600.0, true, &["X.M2TS"]),
        playlist("00002.MPLS", 5.0, false, &["Y.M2TS"]),
        playlist("00003.MPLS", 60.0, false, &["Z.M2TS"]),
    ];
    assert_eq!(table_rows(&playlists, &PlaylistFilter::default()), [(1, 2)]);
    let keep_loops = PlaylistFilter {
        filter_looping_playlists: false,
        ..PlaylistFilter::default()
    };
    assert_eq!(table_rows(&playlists, &keep_loops), [(1, 0), (2, 2)]);
    let keep_short = PlaylistFilter {
        filter_short_playlists: false,
        ..PlaylistFilter::default()
    };
    assert_eq!(table_rows(&playlists, &keep_short), [(1, 2), (2, 1)]);
    assert_eq!(
        table_rows(&playlists, &PlaylistFilter::everything()).len(),
        3
    );
}

#[test]
fn the_selection_table_spells_the_classic_columns() {
    // The first playlist has an interleaved size, the second a plain and a
    // measured one, the third none.
    let mut a = playlist("00001.MPLS", 3665.0, false, &["X.M2TS", "Y.M2TS"]);
    a.interleaved_file_size = 1_234_567;
    a.file_size = 5;
    let mut b = playlist("00002.MPLS", 65.0, false, &["Y.M2TS"]);
    b.file_size = 1_000;
    b.clips[0].packet_count = 10;
    let c = playlist("00003.MPLS", 30.0, false, &["Z.M2TS"]);
    let playlists = [a, b, c];
    let rows = table_rows(&playlists, &PlaylistFilter::default());
    assert_eq!(rows, [(1, 0), (1, 1), (2, 2)]);
    assert_eq!(
        selection_table(&playlists, &rows),
        "#   Group  Playlist File  Length    Estimated Bytes Measured Bytes  \n\
         \n\
         1   1      00001.MPLS     01:01:05  1,234,567       -               \n\
         2   1      00002.MPLS     00:01:05  1,000           1,920           \n\
         3   2      00003.MPLS     00:00:30  -               -               \n"
    );
    // An index out of range gives no row.
    assert_eq!(
        selection_table(&playlists, &[(1, 9)]),
        "#   Group  Playlist File  Length    Estimated Bytes Measured Bytes  \n\n"
    );
}

#[test]
fn sizes_are_grouped_by_thousands() {
    assert_eq!(grouped(0), "0");
    assert_eq!(grouped(7), "7");
    assert_eq!(grouped(1_000), "1,000");
    assert_eq!(grouped(1_234_567), "1,234,567");
    assert_eq!(grouped(u64::MAX), "18,446,744,073,709,551,615");
}

#[test]
fn the_seconds_resolution_spelling_reads_a_playlist_length() {
    assert_eq!(clock_time(0.0), "00:00:00");
    assert_eq!(clock_time(100.0), "00:01:40");
    assert_eq!(clock_time(3661.0), "01:01:01");
    assert_eq!(clock_time(93_600.0 + 65.0), "02:01:05");
    assert_eq!(clock_time(-5.0), "00:00:00");
    assert_eq!(clock_time(90_061.0), "01:01:01");
}

fn selection_disc() -> [PlaylistSummary; 3] {
    [
        playlist("00000.MPLS", 100.0, false, &["A.M2TS"]),
        playlist("00001.MPLS", 50.0, false, &["A.M2TS"]),
        playlist("00002.MPLS", 70.0, false, &["B.M2TS", "C.M2TS"]),
    ]
}

#[test]
fn stream_files_union_the_selected_clips_once() {
    let files = |selection: &[&str]| -> Vec<String> {
        selection_stream_files(&selection_disc(), &owned(selection))
            .into_iter()
            .collect()
    };
    assert_eq!(files(&["00002.MPLS"]), ["B.M2TS", "C.M2TS"]);
    assert_eq!(
        files(&["00000.MPLS", "00001.MPLS", "99999.MPLS"]),
        ["A.M2TS"]
    );
    assert!(files(&[]).is_empty());
}

#[test]
fn selection_order_repeats_a_pick_and_skips_an_unknown_name() {
    let order = |selection: &[&str]| selection_order(&selection_disc(), &owned(selection));
    assert_eq!(
        order(&["00002.MPLS", "00000.MPLS", "00002.MPLS"]),
        [2, 0, 2]
    );
    assert!(order(&["99999.MPLS"]).is_empty());
}

#[test]
fn playlist_names_normalize_to_the_model_spelling() {
    assert_eq!(normalize_playlist_name("00800"), "00800.MPLS");
    assert_eq!(normalize_playlist_name("00800.mpls"), "00800.MPLS");
    assert_eq!(normalize_playlist_name("00800.MPLS"), "00800.MPLS");
    assert_eq!(normalize_playlist_name("feature.m2ts"), "FEATURE.M2TS");
}

#[test]
fn named_selection_normalizes_dedupes_and_keeps_order() {
    let select = |requested: &[&str]| named_selection(&selection_disc(), &owned(requested));
    assert_eq!(
        select(&["00002", "00000.mpls", "99999", "00002"]),
        ["00002.MPLS", "00000.MPLS"]
    );
    assert!(select(&["X"]).is_empty());
    assert!(select(&[]).is_empty());
}

#[test]
fn presentation_cmp_orders_longest_first_then_by_name() {
    let long = playlist("00010.MPLS", 100.0, false, &[]);
    let short = playlist("00001.MPLS", 50.0, false, &[]);
    let tie = playlist("00020.MPLS", 100.0, false, &[]);
    assert_eq!(presentation_cmp(&long, &short), Ordering::Less);
    assert_eq!(presentation_cmp(&short, &long), Ordering::Greater);
    assert_eq!(presentation_cmp(&long, &tie), Ordering::Less);
    let nan = playlist("00005.MPLS", f64::NAN, false, &[]);
    assert_eq!(presentation_cmp(&nan, &long), Ordering::Less);
    assert_eq!(presentation_cmp(&nan, &nan), Ordering::Equal);
}

#[test]
fn classify_names_the_matching_rules_short_first() {
    let classify = |length, has_loops| {
        PlaylistFilter::default().classify(&playlist("A.MPLS", length, has_loops, &[]))
    };
    assert_eq!(
        classify(5.0, true),
        [HiddenRule::Short, HiddenRule::Looping]
    );
    assert_eq!(classify(5.0, false), [HiddenRule::Short]);
    assert_eq!(classify(100.0, true), [HiddenRule::Looping]);
    assert!(classify(100.0, false).is_empty());
    assert!(classify(20.0, false).is_empty());
}

#[test]
fn classify_reads_the_threshold_but_not_the_switches() {
    let off = PlaylistFilter {
        filter_short_playlists: false,
        filter_looping_playlists: false,
        ..PlaylistFilter::default()
    };
    assert_eq!(
        off.classify(&playlist("A.MPLS", 5.0, true, &[])),
        [HiddenRule::Short, HiddenRule::Looping]
    );
    let raised = PlaylistFilter {
        short_playlist_seconds: 60.0,
        ..PlaylistFilter::default()
    };
    assert_eq!(
        raised.classify(&playlist("B.MPLS", 50.0, false, &[])),
        [HiddenRule::Short]
    );
}

#[test]
fn the_threshold_ceiling_is_one_day_and_zero_disables_the_short_rule() {
    assert_eq!(MAX_SHORT_PLAYLIST_SECONDS, 86_400);
    let ceiling = PlaylistFilter {
        short_playlist_seconds: f64::from(MAX_SHORT_PLAYLIST_SECONDS),
        ..PlaylistFilter::default()
    };
    assert_eq!(
        ceiling.classify(&playlist("A.MPLS", 86_399.0, false, &[])),
        [HiddenRule::Short]
    );
    let off = PlaylistFilter {
        short_playlist_seconds: 0.0,
        ..PlaylistFilter::default()
    };
    assert!(
        off.classify(&playlist("B.MPLS", 0.0, false, &[]))
            .is_empty()
    );
}

#[test]
fn labels_are_the_printed_rule_names() {
    assert_eq!(HiddenRule::Short.label(), "short");
    assert_eq!(HiddenRule::Looping.label(), "looping");
}

fn hidden_names<'a>(
    playlists: &'a [PlaylistSummary],
    filter: &PlaylistFilter,
) -> Vec<(&'a str, Vec<HiddenRule>)> {
    hidden_by(playlists, filter)
        .into_iter()
        .map(|(playlist, rules)| (playlist.name.as_str(), rules))
        .collect()
}

#[test]
fn hidden_by_pairs_each_withheld_playlist_with_the_rules_that_dropped_it() {
    let playlists = [
        playlist("00001.MPLS", 5765.0, true, &["A.M2TS"]),
        playlist("00013.MPLS", 3600.0, false, &["B.M2TS"]),
        playlist("00090.MPLS", 5.0, true, &["C.M2TS"]),
        playlist("00091.MPLS", 10.0, false, &["D.M2TS"]),
    ];
    assert_eq!(
        hidden_names(&playlists, &PlaylistFilter::default()),
        [
            ("00001.MPLS", vec![HiddenRule::Looping]),
            ("00091.MPLS", vec![HiddenRule::Short]),
            ("00090.MPLS", vec![HiddenRule::Short, HiddenRule::Looping]),
        ]
    );
    assert_eq!(table_rows(&playlists, &PlaylistFilter::default()), [(1, 1)]);
}

#[test]
fn hidden_by_names_only_the_rules_whose_switch_is_on() {
    let playlists = [playlist("00090.MPLS", 5.0, true, &["C.M2TS"])];
    let looping_only = PlaylistFilter {
        filter_short_playlists: false,
        ..PlaylistFilter::default()
    };
    assert_eq!(
        hidden_names(&playlists, &looping_only),
        [("00090.MPLS", vec![HiddenRule::Looping])]
    );
    let short_only = PlaylistFilter {
        filter_looping_playlists: false,
        ..PlaylistFilter::default()
    };
    assert_eq!(
        hidden_names(&playlists, &short_only),
        [("00090.MPLS", vec![HiddenRule::Short])]
    );
}

#[test]
fn hidden_by_withholds_nothing_when_no_rule_matches_or_is_on() {
    let playlists = [
        playlist("00001.MPLS", 5765.0, true, &["A.M2TS"]),
        playlist("00090.MPLS", 5.0, false, &["C.M2TS"]),
    ];
    assert!(hidden_by(&playlists, &PlaylistFilter::everything()).is_empty());
    let edge = [playlist("00014.MPLS", 20.0, false, &["E.M2TS"])];
    assert!(hidden_by(&edge, &PlaylistFilter::default()).is_empty());
    assert!(hidden_by(&[], &PlaylistFilter::default()).is_empty());
}
