//! Blu-ray discs and playlists as inputs of `bdtools identify` and `bdtools merge`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../library/bdinfo/tests/fixtures"
);

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn bdtools(args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .args(args)
        .output()
        .expect("run bdtools");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8"),
    }
}

fn fixture(name: &str) -> String {
    format!("{FIXTURES}/{name}")
}

fn text(path: &Path) -> &str {
    path.to_str().expect("UTF-8")
}

fn out(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

/// What `identify -J` prints with these arguments; it must succeed without a warning.
fn identify(args: &[&str]) -> Value {
    let run = bdtools(&[&["identify", "-J"], args].concat());
    assert_eq!((run.code, &*run.stderr), (Some(0), ""), "{args:?}");
    serde_json::from_str(&run.stdout).expect("JSON")
}

/// The table that `bdtools bdinfo --list` prints for all playlists.
fn table(disc: &str) -> String {
    // An image needs a place for the report, even though none is written.
    let report = env!("CARGO_TARGET_TMPDIR");
    let everything = [
        "--show-short-playlists",
        "--show-looping-playlists",
        "--short-playlist-seconds",
        "0",
    ];
    let run = bdtools(&[&["bdinfo", "--list", disc, report], &everything[..]].concat());
    assert_eq!(run.code, Some(0));
    let start = run.stdout.find("#   Group").expect("a table");
    run.stdout[start..].trim_end_matches('\n').to_owned()
}

/// A copy of the disc `MultiPlaylist` with these playlists only, and with a title, a cover and
/// chapter names. Every test needs a name of its own.
fn disc(name: &str, playlists: &[&str]) -> PathBuf {
    let root = out(name);
    let _ = fs::remove_dir_all(&root);
    let original = PathBuf::from(fixture("MultiPlaylist/BDMV"));
    let copy = |dir: &str, file: &str| {
        fs::create_dir_all(root.join("BDMV").join(dir)).expect("create a directory");
        let to = root.join("BDMV").join(dir).join(file);
        fs::copy(original.join(dir).join(file), to).expect("copy a file");
    };
    for clip in ["00011", "00022", "00033"] {
        copy("CLIPINF", &format!("{clip}.clpi"));
        copy("STREAM", &format!("{clip}.m2ts"));
    }
    for playlist in playlists {
        copy("PLAYLIST", playlist);
    }
    copy("", "index.bdmv");
    copy("", "MovieObject.bdmv");

    let meta = root.join("BDMV/META");
    fs::create_dir_all(meta.join("DL")).expect("create a directory");
    fs::create_dir_all(meta.join("TN")).expect("create a directory");
    let info = |title: &str| {
        format!(
            "<disclib xmlns:di=\"urn:BDA:bdmv;discinfo\"><di:discinfo>\
             <di:title><di:name>{title}</di:name></di:title><di:description>\
             <di:thumbnail href=\"small.jpg\" size=\"416x240\"/>\
             <di:thumbnail href=\"large.jpg\" size=\"640x360\"/>\
             </di:description></di:discinfo></disclib>"
        )
    };
    let names = "<chapters><name>One</name><name>Two</name></chapters>";
    for (file, data) in [
        ("DL/bdmt_deu.xml", info("Titel")),
        ("DL/bdmt_eng.xml", info("Title")),
        ("DL/small.jpg", "small".to_owned()),
        ("DL/large.jpg", "the large one".to_owned()),
        ("TN/tnmt_eng_00002.xml", names.to_owned()),
    ] {
        fs::write(meta.join(file), data).expect("write a file");
    }
    root
}

#[test]
fn a_disc_is_described_by_its_playlists() {
    let disc = fixture("MultiPlaylist");
    let json = identify(&[&disc]);
    assert_eq!(json["container"]["type"], "Blu-ray disc");
    assert_eq!(json["tracks"], json!([]));
    assert_eq!(
        json["container"]["properties"]["playlists"],
        json!([
            {
                "name": "00000.MPLS",
                "duration": 1_640_000_000_000_u64,
                "size": 6_297_600,
                "chapters": 4,
                "files": ["00011.m2ts"],
            },
            {
                "name": "00001.MPLS",
                "duration": 25_000_000_000_u64,
                "size": 96_000,
                "chapters": 3,
                "files": ["00022.m2ts"],
            },
            {
                "name": "00002.MPLS",
                "duration": 1_660_000_000_000_u64,
                "size": 6_374_400,
                "chapters": 6,
                "files": ["00033.m2ts", "00011.m2ts"],
            },
        ])
    );
}

#[test]
fn the_text_has_the_table_of_all_playlists() {
    for name in ["MultiPlaylist", "BigBuckBunny.iso"] {
        let disc = fixture(name);
        let run = bdtools(&["identify", &disc]);
        assert_eq!((run.code, &*run.stderr), (Some(0), ""), "{name}");
        let expected = format!("File '{disc}': container: Blu-ray disc\n{}\n", table(&disc));
        assert_eq!(run.stdout, expected, "{name}");
    }
}

#[test]
fn a_playlist_is_the_same_by_path_and_by_name() {
    let expected = json!({
        "playlist": true,
        "playlist_duration": 30_113_400_000_u64,
        "playlist_size": 11_145_216,
        "playlist_chapters": 1,
        "playlist_file": ["00000.m2ts"],
    });
    let file = fixture("BigBuckBunny/BDMV/PLAYLIST/00000.mpls");
    let (folder, image) = (fixture("BigBuckBunny"), fixture("BigBuckBunny.iso"));
    for args in [
        &[&*file][..],
        &["--playlist", "00000", &folder],
        &["--playlist", "00000.mpls", &image],
    ] {
        let json = identify(args);
        assert_eq!(json["container"]["type"], "Blu-ray playlist", "{args:?}");
        assert_eq!(json["container"]["properties"], expected, "{args:?}");
        assert_eq!(json["chapters"], json!([{ "num_entries": 1 }]), "{args:?}");
    }
}

#[test]
fn title_and_cover_come_from_the_disc_on_request() {
    let disc = disc("bluray-meta", &["00002.mpls"]);
    let args = ["--playlist", "00002", text(&disc)];
    let plain = identify(&args);
    assert_eq!(plain["container"]["properties"]["title"], Value::Null);
    assert_eq!(plain["attachments"], json!([]));

    let flags = ["--title-from-disc", "--attach-disc-cover"];
    let full = identify(&[&flags[..], &args].concat());
    assert_eq!(full["container"]["properties"]["title"], "Title");
    let cover = &full["attachments"][0];
    assert_eq!(cover["file_name"], "cover.jpg");
    assert_eq!(cover["content_type"], "image/jpeg");
    assert_eq!(cover["size"], "the large one".len());

    // This disc has no cover.
    let bunny = fixture("BigBuckBunny");
    let args = [
        "identify",
        "--attach-disc-cover",
        "--playlist",
        "00000",
        &bunny,
    ];
    let run = bdtools(&args);
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stderr, "Warning: the disc has no cover image\n");
}

#[test]
fn merge_takes_the_only_long_playlist() {
    let output = out("bluray-only.mkv");
    let one = disc("bluray-one", &["00001.mpls", "00002.mpls"]);
    let run = bdtools(&["merge", "-o", text(&output), text(&one)]);
    let messages = run.stdout + &run.stderr;
    assert!(
        messages.contains("Using playlist 00002.MPLS\n"),
        "{messages}"
    );
}

#[test]
fn merge_lists_the_playlists_when_the_choice_is_open() {
    let output = out("bluray-open.mkv");
    let several = fixture("MultiPlaylist");
    let run = bdtools(&["merge", "-o", text(&output), &several]);
    assert_eq!(run.code, Some(2));
    // The short playlist is the last row of the full table.
    let table = table(&several);
    let (long, _) = table.rsplit_once('\n').expect("rows");
    assert_eq!(
        run.stderr,
        format!("Error: 2 playlists qualify; choose one with --playlist\n{long}\n")
    );

    let none = fixture("BigBuckBunny");
    let run = bdtools(&["merge", "-o", text(&output), &none]);
    assert_eq!(run.code, Some(2));
    assert_eq!(
        run.stderr,
        format!(
            "Error: 0 playlists qualify; choose one with --playlist\n{}\n",
            self::table(&none)
        )
    );
    assert!(!output.exists());
}

#[test]
fn what_is_not_on_a_disc_is_an_error() {
    let empty = out("bluray-empty");
    fs::create_dir_all(&empty).expect("create a directory");
    let stray = empty.join("stray.mpls");
    fs::copy(fixture("BigBuckBunny/BDMV/PLAYLIST/00000.mpls"), &stray).expect("copy a file");
    let disc = fixture("BigBuckBunny");
    let playlist = fixture("BigBuckBunny/BDMV/PLAYLIST/00000.mpls");
    for (args, message) in [
        (&[text(&empty)][..], "unable to locate BD structure"),
        (&[text(&stray)], "unable to locate BD structure"),
        (&["--playlist", "800", &disc], "has no playlist 800.MPLS"),
        (&["--playlist", "800", &playlist], "needs a disc"),
    ] {
        let run = bdtools(&[&["identify"], args].concat());
        assert_eq!((run.code, &*run.stdout), (Some(2), ""), "{args:?}");
        assert!(run.stderr.contains(message), "{args:?}: {}", run.stderr);
    }
}
