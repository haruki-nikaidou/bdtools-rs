use std::io::{Cursor, Read};

use super::super::tests::playlist;
use super::*;

/// Fails at every read.
struct BrokenInput;

impl Read for BrokenInput {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("broken input"))
    }
}

/// The picks from a table with two rows, and what was printed.
fn pick(input: &str) -> (Vec<usize>, String) {
    let mut output = Vec::new();
    let picks = pick_rows(2, &mut Cursor::new(input), &mut output);
    (picks, String::from_utf8(output).expect("UTF-8"))
}

#[test]
fn rows_are_picked_until_q() {
    let (picks, output) = pick("x\n3\n2\n 1 \n0\n2\nq\n1\n");
    assert_eq!(picks, [2, 1, 2]);
    assert_eq!(
        output,
        "Select (q when finished): Invalid Input!\n\
         Select (q when finished): Invalid Selection!\n\
         Select (q when finished): \nAdded 2\n\
         Select (q when finished): \nAdded 1\n\
         Select (q when finished): Invalid Selection!\n\
         Select (q when finished): \nAdded 2\n\
         Select (q when finished): "
    );
}

#[test]
fn the_end_of_the_input_ends_the_picking() {
    assert_eq!(pick("").0, [0; 0]);
    assert_eq!(pick("1\n2").0, [1, 2]);
    let mut input = std::io::BufReader::new(BrokenInput);
    assert_eq!(pick_rows(2, &mut input, &mut Vec::new()), [0; 0]);
}

#[test]
fn picks_become_names_in_their_order() {
    let playlists = [
        playlist("00001.MPLS", 60.0, &["A.M2TS"]),
        playlist("00002.MPLS", 90.0, &["B.M2TS"]),
    ];
    let rows = table_rows(&playlists, &PlaylistFilter::default());
    assert_eq!(rows, [(1, 1), (2, 0)]);
    assert_eq!(
        row_names(&playlists, &rows, &[2, 1, 2]),
        ["00001.MPLS", "00002.MPLS", "00001.MPLS"]
    );
}

#[test]
fn a_stream_file_is_named_once() {
    let playlists = [
        playlist("A.MPLS", 60.0, &["X.M2TS", "Y.M2TS"]),
        playlist("B.MPLS", 60.0, &["Y.M2TS", "Z.M2TS"]),
    ];
    let selection = ["A.MPLS", "B.MPLS", "GONE.MPLS"].map(str::to_owned);
    assert_eq!(
        preamble(&playlists, &selection),
        "Preparing to analyze the following:\n\
         A.MPLS --> X.M2TS + Y.M2TS\n\
         B.MPLS --> Z.M2TS\n"
    );
}

#[test]
fn hints_name_what_each_rule_leaves_out() {
    let mut long_loop = playlist("00001.MPLS", 5765.0, &["A.M2TS"]);
    long_loop.has_loops = true;
    let mut short_loop = playlist("00090.MPLS", 5.0, &["C.M2TS"]);
    short_loop.has_loops = true;
    let playlists = [
        long_loop,
        playlist("00013.MPLS", 3600.0, &["B.M2TS"]),
        short_loop,
        playlist("00091.MPLS", 10.0, &["D.M2TS"]),
        // Exactly the limit is not short.
        playlist("00014.MPLS", 20.0, &["E.M2TS"]),
    ];
    let looping = "Hidden by filters (looping): 00001.MPLS, 00090.MPLS - rerun with \
                   --show-looping-playlists\n";
    // The longer one comes first.
    let short = "Hidden by filters (short): 00091.MPLS, 00090.MPLS - rerun with \
                 --show-short-playlists\n";
    let hint = |filter_looping_playlists, filter_short_playlists| {
        let filter = PlaylistFilter {
            filter_looping_playlists,
            filter_short_playlists,
            ..PlaylistFilter::default()
        };
        hidden_hint(&playlists, &filter)
    };
    assert_eq!(hint(true, true), format!("{looping}{short}"));
    assert_eq!(hint(false, true), short);
    assert_eq!(hint(true, false), looping);
    assert_eq!(hint(false, false), "");
}

#[test]
fn a_hint_names_three_playlists_and_counts_the_rest() {
    let playlists: Vec<PlaylistSummary> = (90..306)
        .map(|number| playlist(&format!("{number:05}.MPLS"), 1.0, &["A.M2TS"]))
        .collect();
    let hint = |count| hidden_hint(&playlists[..count], &PlaylistFilter::default());
    let start = "Hidden by filters (short): 00090.MPLS, 00091.MPLS, 00092.MPLS";
    let end = " - rerun with --show-short-playlists\n";
    assert_eq!(hint(3), format!("{start}{end}"));
    assert_eq!(hint(4), format!("{start} and 1 more{end}"));
    assert_eq!(hint(216), format!("{start} and 213 more{end}"));
}
