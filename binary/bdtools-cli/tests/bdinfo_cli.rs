//! `bdtools bdinfo` as a program: what it prints, the reports it writes and how it
//! exits.

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const GOLDEN: &str = include_str!("../../../library/bdinfo/tests/fixtures/golden/folder.txt");
const TABLE_HEADER: &str = "#   Group  Playlist File  Length    Estimated Bytes Measured Bytes";
const LOOPING_HINT: &str =
    "Hidden by filters (looping): 00001.MPLS, 00003.MPLS - rerun with --show-looping-playlists\n";
const SHORT_HINT: &str =
    "Hidden by filters (short): 00002.MPLS, 00003.MPLS - rerun with --show-short-playlists\n";

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `bdtools bdinfo` on `disc` with `input` as stdin.
fn bdinfo_with_input<S: AsRef<OsStr>>(disc: &Path, args: &[S], input: &str) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .arg("bdinfo")
        .arg(disc)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run bdtools");
    // The program may exit without reading anything.
    let mut stdin = child.stdin.take().expect("a pipe");
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    let output = child.wait_with_output().expect("wait for bdtools");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8"),
    }
}

fn bdinfo<S: AsRef<OsStr>>(disc: &Path, args: &[S]) -> Run {
    bdinfo_with_input(disc, args, "")
}

/// Runs `bdtools bdinfo` and expects it to succeed.
fn succeed(disc: &Path, args: &[&str]) -> Run {
    let run = bdinfo(disc, args);
    assert_eq!(run.code, Some(0), "{args:?}: {}", run.stderr);
    run
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../library/bdinfo/tests/fixtures")
        .join(name)
}

/// A folder that is removed at the end of the test.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bdinfo-{name}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create a folder");
        Self(path)
    }

    fn write(&self, name: &str, data: &[u8]) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("create a folder");
        std::fs::write(path, data).expect("write a file");
    }

    fn files(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.0).expect("list a folder");
        entries
            .map(|entry| entry.expect("an entry").file_name())
            .map(|name| name.into_string().expect("UTF-8"))
            .collect()
    }

    /// The report on the disc in this folder, written into the folder itself.
    fn report_path(&self) -> PathBuf {
        let label = self.0.file_name().expect("a name").to_string_lossy();
        self.0.join(format!("BDINFO.{label}.txt"))
    }

    fn report(&self) -> String {
        std::fs::read_to_string(self.report_path()).expect("read the report")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a folder");
    for entry in std::fs::read_dir(from).expect("list a folder") {
        let path = entry.expect("an entry").path();
        let target = to.join(path.file_name().expect("a name"));
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("copy a file");
        }
    }
}

/// A playlist that plays the first `seconds` of the clip 00000 `items` times.
fn mpls(items: u16, seconds: u32) -> Vec<u8> {
    let item = [
        b"00000M2TS".as_slice(),
        &[0; 3],
        &0_u32.to_be_bytes(),
        &(seconds * 45_000).to_be_bytes(),
        &[0; 12],
        // The table of streams, without any.
        &[0; 16],
    ]
    .concat();
    let item_len = u16::try_from(item.len()).expect("a short item");
    let item = [&item_len.to_be_bytes(), &item[..]].concat();
    let list = [
        &[0; 6][..],
        &items.to_be_bytes(),
        &[0; 2],
        &item.repeat(items.into()),
    ]
    .concat();
    let marks = 0x3C + u32::try_from(list.len()).expect("a short list");
    let mut data = [
        b"MPLS0300".as_slice(),
        &0x3C_u32.to_be_bytes(),
        &marks.to_be_bytes(),
    ]
    .concat();
    data.resize(0x3C, 0);
    data.extend(list);
    // No marks.
    data.extend([0; 6]);
    data
}

/// The information about a clip with one AVC stream in 1080p.
fn clpi() -> Vec<u8> {
    let program = [
        &[0, 1, 0, 0, 0, 0, 0, 0, 1, 0][..],
        &0x1011_u16.to_be_bytes(),
        &[5, 0x1B, 0x62, 0x30, 0, 0],
    ]
    .concat();
    let program_len = u32::try_from(program.len()).expect("a short program");
    [
        b"HDMV0300\0\0\0\0".as_slice(),
        &16_u32.to_be_bytes(),
        &program_len.to_be_bytes(),
        &program,
    ]
    .concat()
}

/// A disc with the given playlists, all of which play the empty clip 00000.
fn disc(name: &str, playlists: &[(&str, Vec<u8>)]) -> TempDir {
    let disc = TempDir::new(name);
    disc.write("BDMV/CLIPINF/00000.clpi", &clpi());
    disc.write("BDMV/STREAM/00000.m2ts", &[0; 4096]);
    std::fs::create_dir_all(disc.0.join("BDMV/PLAYLIST")).expect("create a folder");
    for (stem, data) in playlists {
        disc.write(&format!("BDMV/PLAYLIST/{stem}.mpls"), data);
    }
    disc
}

/// A disc with one playlist of 60 s.
fn movie(name: &str) -> TempDir {
    disc(name, &[("00000", mpls(1, 60))])
}

/// A disc with a playlist of 60 s that the filters keep, a looping one of 120 s, a
/// short one of 10 s, and one of 10 s that also loops.
fn filtered(name: &str) -> TempDir {
    disc(
        name,
        &[
            ("00000", mpls(1, 60)),
            ("00001", mpls(2, 60)),
            ("00002", mpls(1, 10)),
            ("00003", mpls(2, 5)),
        ],
    )
}

/// The rows of the playlist table: number, group, name and length.
fn rows(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|line| line.starts_with(|c: char| c.is_ascii_digit()) && line.contains(".MPLS"))
        .map(|line| {
            line.split_whitespace()
                .take(4)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

#[test]
fn reports_match_the_golden_files() {
    let golden = [
        ("BigBuckBunny", "BigBuckBunny", None, GOLDEN),
        (
            "BigBuckBunny",
            "BigBuckBunny",
            Some("--no-stream-diagnostics"),
            include_str!(
                "../../../library/bdinfo/tests/fixtures/golden/folder-no-stream-diagnostics.txt"
            ),
        ),
        (
            "BigBuckBunny",
            "BigBuckBunny",
            Some("--no-quick-summary"),
            include_str!(
                "../../../library/bdinfo/tests/fixtures/golden/folder-no-quick-summary.txt"
            ),
        ),
        (
            "BigBuckBunny.iso",
            "Blu-Ray",
            None,
            include_str!("../../../library/bdinfo/tests/fixtures/golden/iso.txt"),
        ),
    ];
    for (name, label, switch, expected) in golden {
        let dest = TempDir::new("golden");
        let mut args = vec![dest.0.as_os_str(), "-m".as_ref(), "00000".as_ref()];
        args.extend(switch.map(OsStr::new));
        let run = bdinfo(&fixture(name), &args);
        assert_eq!(run.code, Some(0), "{name} {switch:?}: {}", run.stderr);
        assert_eq!(dest.files(), [format!("BDINFO.{label}.txt")]);
        let path = dest.0.join(format!("BDINFO.{label}.txt"));
        let report = std::fs::read(path).expect("read the report");
        assert!(report == expected.as_bytes(), "{name} {switch:?} differs");
    }
}

#[test]
fn the_whole_disc_is_the_same_as_its_only_playlist() {
    let dest = TempDir::new("whole-golden");
    let args = [dest.0.as_os_str(), "-w".as_ref(), "--drop-partial".as_ref()];
    let run = bdinfo(&fixture("BigBuckBunny"), &args);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let report = std::fs::read(dest.0.join("BDINFO.BigBuckBunny.txt")).expect("read the report");
    assert!(report == GOLDEN.as_bytes());
}

#[test]
fn a_list_ends_after_the_table() {
    let run = succeed(&fixture("BigBuckBunny"), &["--list"]);
    // No banner in a pipe.
    let start = format!("Please wait while we scan the disc...\n{TABLE_HEADER}  \n\n");
    assert!(run.stdout.starts_with(&start), "{}", run.stdout);
    let row = "1   1      00000.MPLS     00:00:30";
    assert!(run.stdout.contains(row), "{}", run.stdout);
    assert_eq!(rows(&run.stdout).len(), 1);
    assert_eq!(run.stderr, "");
    let report = fixture("BigBuckBunny").join("BDINFO.BigBuckBunny.txt");
    assert!(!report.exists());
}

#[test]
fn playlists_that_share_clips_are_listed_as_a_group() {
    let run = succeed(&fixture("MultiPlaylist"), &["-l"]);
    for row in [
        "\n1   1      00002.MPLS     00:27:40  ",
        "\n2   1      00000.MPLS     00:27:20  ",
        "\n3   2      00001.MPLS     00:00:25  ",
    ] {
        assert!(run.stdout.contains(row), "{}", run.stdout);
    }
    assert_eq!(rows(&run.stdout).len(), 3);
}

#[test]
fn a_scan_of_the_whole_disc_covers_all_playlists() {
    let dest = TempDir::new("multi");
    let args = [dest.0.as_os_str(), "--whole".as_ref()];
    let run = bdinfo(&fixture("MultiPlaylist"), &args);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let path = dest.0.join("BDINFO.MultiPlaylist.txt");
    let report = std::fs::read_to_string(path).expect("read the report");
    for text in [
        "PLAYLIST: 00000.MPLS",
        "PLAYLIST: 00001.MPLS",
        "PLAYLIST: 00002.MPLS",
        "00011.M2TS",
        "00022.M2TS",
        "00033.M2TS",
    ] {
        assert!(report.contains(text), "{text}");
    }
    assert!(!report.contains("WARNING"));
}

#[test]
fn a_scan_tells_what_it_does() {
    let disc = movie("narration");
    let run = succeed(&disc.0, &["-w"]);
    let expected = format!(
        "Please wait while we scan the disc...\n\
         {TABLE_HEADER}  \n\
         \n\
         1   1      00000.MPLS     00:01:00  4,096           -               \n\
         (*) Some playlists on this disc have hidden tracks. These tracks are marked with an \
         asterisk.\n\
         Preparing to analyze the following:\n\
         00000.MPLS --> 00000.M2TS\n\
         Scan completed successfully.\n\
         Please wait while we generate the report...\n\
         Report saved to: {}\n",
        disc.0.display()
    );
    assert_eq!(run.stdout, expected);
    assert!(
        run.stderr
            .starts_with("\rScanning   0% - 00000.M2TS | Elapsed: 00:00:0"),
        "{:?}",
        run.stderr
    );
    let report = disc.report();
    for text in [
        "Disc Label:     ",
        "BDInfo:         0.8.0.1\r\n",
        "PLAYLIST: 00000.MPLS",
    ] {
        assert!(report.contains(text), "{text}: {report}");
    }
}

#[test]
fn rows_are_picked_by_number() {
    let disc = movie("picker");
    let run = bdinfo_with_input(&disc.0, &[""; 0], "x\n9\n1\nq\n");
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let session = "Select (q when finished): Invalid Input!\n\
                   Select (q when finished): Invalid Selection!\n\
                   Select (q when finished): \nAdded 1\n\
                   Select (q when finished): Preparing to analyze the following:\n\
                   00000.MPLS --> 00000.M2TS\n";
    assert!(run.stdout.contains(session), "{}", run.stdout);
    assert!(disc.report().contains("PLAYLIST: 00000.MPLS"));
}

#[test]
fn nothing_picked_writes_no_report() {
    let disc = movie("nothing-picked");
    for input in ["", "q\n"] {
        let run = bdinfo_with_input(&disc.0, &[""; 0], input);
        assert_eq!((run.code, &*run.stderr), (Some(0), ""));
        let end = "Select (q when finished): No playlists selected. Exiting.\n";
        assert!(run.stdout.ends_with(end), "{}", run.stdout);
        assert!(!disc.report_path().exists());
    }
}

#[test]
fn named_playlists_need_no_table() {
    let disc = filtered("named");
    // The filters do not apply, and names may be short, unknown or repeated.
    let run = succeed(&disc.0, &["-m", "00001,99999,00001", "--whole"]);
    let start = "Please wait while we scan the disc...\n\
                 00001,99999,00001\n\
                 Preparing to analyze the following:\n\
                 00001.MPLS --> 00000.M2TS\n";
    assert!(run.stdout.starts_with(start), "{}", run.stdout);
    let report = disc.report();
    assert!(report.contains("PLAYLIST: 00001.MPLS"));
    assert!(!report.contains("PLAYLIST: 00000.MPLS"));

    std::fs::remove_file(disc.report_path()).expect("remove the report");
    let run = succeed(&disc.0, &["-m", "00001", "--list"]);
    assert!(run.stdout.ends_with("disc...\n00001\n"), "{}", run.stdout);
    assert!(!disc.report_path().exists());

    let run = bdinfo(&disc.0, &["--mpls", "99999"]);
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stderr, "error: No matching playlists found on BD\n");
}

#[test]
fn hints_below_the_table_name_the_hidden_playlists() {
    let disc = filtered("hints");
    let list = |args: &[&str]| succeed(&disc.0, &[&["--list"], args].concat()).stdout;

    let stdout = list(&[]);
    assert_eq!(rows(&stdout), ["1 1 00000.MPLS 00:01:00"]);
    let hints = format!("{LOOPING_HINT}{SHORT_HINT}");
    assert!(stdout.ends_with(&hints), "{stdout}");

    let stdout = list(&["--show-looping-playlists"]);
    assert_eq!(
        rows(&stdout),
        ["1 1 00001.MPLS 00:02:00", "2 1 00000.MPLS 00:01:00"]
    );
    assert!(stdout.ends_with(SHORT_HINT) && !stdout.contains("(looping)"));

    let stdout = list(&["--show-short-playlists"]);
    assert_eq!(
        rows(&stdout),
        ["1 1 00000.MPLS 00:01:00", "2 1 00002.MPLS 00:00:10"]
    );
    assert!(stdout.ends_with(LOOPING_HINT) && !stdout.contains("(short)"));

    let stdout = list(&["--show-short-playlists", "--show-looping-playlists"]);
    assert_eq!(rows(&stdout).len(), 4);
    assert_eq!(rows(&stdout)[3], "4 1 00003.MPLS 00:00:10");
    assert!(!stdout.contains("Hidden by filters"));
}

#[test]
fn the_limit_for_short_playlists_can_be_moved() {
    let disc = filtered("limit");
    let list = |args: &[&str]| {
        let args = [&["--list", "--short-playlist-seconds"], args].concat();
        succeed(&disc.0, &args).stdout
    };
    // Nothing is shorter than 0 s.
    for limit in ["5", "0"] {
        let stdout = list(&[limit]);
        assert_eq!(rows(&stdout).len(), 2, "{limit}");
        assert_eq!(rows(&stdout)[1], "2 1 00002.MPLS 00:00:10");
        assert!(stdout.ends_with(LOOPING_HINT) && !stdout.contains("(short)"));
    }

    let stdout = list(&["121"]);
    assert_eq!(rows(&stdout), [""; 0]);
    let hint = "Hidden by filters (short): 00001.MPLS, 00000.MPLS, 00002.MPLS and 1 more - \
                rerun with --show-short-playlists\n";
    assert!(stdout.ends_with(hint), "{stdout}");
    // The switch wins over the limit.
    let stdout = list(&["121", "--show-short-playlists"]);
    assert_eq!(rows(&stdout).len(), 2);

    assert_eq!(rows(&list(&["86400"])), [""; 0]);
    let run = bdinfo(&disc.0, &["--short-playlist-seconds", "86401"]);
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("86401"), "{}", run.stderr);
}

#[test]
fn the_whole_disc_is_what_the_table_lists() {
    let disc = filtered("whole");
    let playlists = |args: &[&str]| {
        succeed(&disc.0, &[&["--whole"], args].concat());
        let report = disc.report();
        assert!(!report.contains("Hidden by filters"));
        ["00000", "00001", "00002", "00003"]
            .into_iter()
            .filter(|stem| report.contains(&format!("PLAYLIST: {stem}.MPLS")))
            .collect::<Vec<_>>()
    };
    assert_eq!(playlists(&[]), ["00000"]);
    assert_eq!(playlists(&["--show-looping-playlists"]), ["00000", "00001"]);
    assert_eq!(playlists(&["--show-short-playlists"]), ["00000", "00002"]);
    // An empty table still gives a report, about the disc alone.
    assert_eq!(playlists(&["--short-playlist-seconds", "61"]), [""; 0]);
    assert!(disc.report().starts_with("Disc Label:"));
}

#[test]
fn the_report_goes_to_the_given_folder() {
    let disc = movie("source");
    let dest = TempDir::new("dest");
    let run = bdinfo(&disc.0, &[dest.0.as_os_str(), "-w".as_ref()]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert_eq!(dest.files(), ["BDINFO.bdinfo-source.txt"]);
    assert!(!disc.report_path().exists());
}

#[test]
fn unusable_paths_are_reported_before_the_scan() {
    let disc = movie("bad-paths");
    let missing = "no/such/folder";
    let iso = fixture("BigBuckBunny.iso");
    let file = disc.0.join("BDMV/STREAM/00000.m2ts");
    let not_a_folder = |path: &str| format!("error: {path} does not exist or is not a directory\n");
    let no_dest = "error: REPORT_DEST must be given if BD_PATH is an ISO.\n".to_owned();
    let file_arg = file.to_str().expect("UTF-8");
    for (path, args, message) in [
        (
            Path::new(missing),
            vec![],
            format!("error: {missing} does not exist\n"),
        ),
        (Path::new(""), vec![], "error:  does not exist\n".to_owned()),
        (&disc.0, vec![missing], not_a_folder(missing)),
        (&disc.0, vec![""], not_a_folder("")),
        (&disc.0, vec![file_arg], not_a_folder(file_arg)),
        (&iso, vec![], no_dest.clone()),
        // A list needs no folder, but the check comes first.
        (&iso, vec!["--list"], no_dest),
    ] {
        let run = bdinfo(path, &args);
        assert_eq!(run.code, Some(2), "{message}");
        assert_eq!((&*run.stdout, run.stderr), ("", message));
    }
}

#[test]
fn a_report_that_cannot_be_written_exits_with_2() {
    let disc = movie("unwritable");
    let path = disc.report_path();
    std::fs::create_dir(&path).expect("take the name of the report");
    let run = bdinfo(&disc.0, &["-w"]);
    assert_eq!(run.code, Some(2));
    let message = format!("error: cannot write {}: ", path.display());
    assert!(run.stderr.contains(&message), "{}", run.stderr);
    assert!(!run.stdout.contains("Report saved to"), "{}", run.stdout);
}

#[test]
fn what_is_no_disc_exits_with_1() {
    let folder = TempDir::new("no-disc");
    let run = bdinfo(&folder.0, &["--list"]);
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "Please wait while we scan the disc...\n");
    assert!(run.stderr.starts_with("error: "), "{}", run.stderr);

    // An image of something else, and a volume without a BDMV folder.
    let dest = folder.0.as_os_str();
    folder.write("damaged.iso", b"not an image");
    let mut image = std::fs::read(fixture("BigBuckBunny.iso")).expect("read the image");
    let places: Vec<usize> = image
        .windows(5)
        .enumerate()
        .filter(|(_, window)| window == b"\x08BDMV")
        .map(|(place, _)| place)
        .collect();
    assert!(!places.is_empty());
    for place in places {
        image[place + 1] = b'X';
    }
    folder.write("other.iso", &image);
    for name in ["damaged.iso", "other.iso"] {
        let run = bdinfo(&folder.0.join(name), &[dest]);
        assert_eq!(run.code, Some(1), "{name}");
        assert!(run.stderr.starts_with("error: "), "{name}: {}", run.stderr);
    }
}

#[test]
fn a_disc_is_found_from_the_folders_inside() {
    let disc = movie("inside");
    for folder in ["BDMV", "BDMV/PLAYLIST"] {
        let run = succeed(&disc.0.join(folder), &["--list"]);
        assert_eq!(rows(&run.stdout).len(), 1, "{folder}");
    }
}

#[test]
fn a_folder_with_the_name_of_an_image_is_a_folder() {
    let disc = movie("folder.iso");
    assert_eq!(rows(&succeed(&disc.0, &["--list"]).stdout).len(), 1);
}

#[test]
fn a_damaged_playlist_is_an_error_of_the_scan() {
    let disc = disc(
        "damaged",
        &[("00000", mpls(1, 60)), ("00001", b"XXXXjunk".to_vec())],
    );
    let kept = bdinfo(&disc.0, &["--whole"]);
    assert_eq!(kept.code, Some(3));
    let line = "\nScan completed with errors (see report).\n";
    assert!(kept.stdout.contains(line), "{}", kept.stdout);
    let summary = "warning: scan completed with 1 error:\nwarning:   playlist ";
    assert!(kept.stderr.contains(summary), "{}", kept.stderr);
    let report = disc.report();
    assert!(report.contains("WARNING: File errors"));
    assert!(report.contains("PLAYLIST: 00000.MPLS"));

    std::fs::remove_file(disc.report_path()).expect("remove the report");
    // Only stream files are ever read in part.
    let dropped = bdinfo(&disc.0, &["--whole", "--drop-partial"]);
    assert_eq!(dropped.code, Some(3));
    assert!(disc.report() == report);

    let listed = bdinfo(&disc.0, &["--list"]);
    assert_eq!(listed.code, Some(3));
    assert_eq!(rows(&listed.stdout).len(), 1);
    assert!(listed.stderr.starts_with(summary), "{}", listed.stderr);
}

/// A copy of the fixture with the mark of an encrypted disc. Its key file is empty,
/// so that the size of the disc stays the same.
fn marked_copy(name: &str) -> (TempDir, PathBuf) {
    let parent = TempDir::new(name);
    let root = parent.0.join("BigBuckBunny");
    copy_tree(&fixture("BigBuckBunny"), &root);
    parent.write("BigBuckBunny/AACS/Unit_Key_RO.inf", b"");
    (parent, root)
}

#[test]
fn an_encrypted_disc_can_only_be_listed() {
    let (_parent, root) = marked_copy("encrypted");
    let stream = root.join("BDMV/STREAM/00000.m2ts");
    let mut data = std::fs::read(&stream).expect("read the stream file");
    for unit in data.chunks_mut(6144) {
        let clear = unit.len().min(16);
        unit[clear..].fill(0xAA);
    }
    std::fs::write(&stream, data).expect("write the stream file");

    let notice = "Disc is AACS-encrypted: stream data cannot be analyzed. Playlists can still be \
                  listed with --list.\n";
    for args in [[].as_slice(), &["--whole"], &["--mpls", "00000"]] {
        let run = bdinfo(&root, args);
        assert_eq!((run.code, &*run.stderr), (Some(4), notice), "{args:?}");
        assert_eq!(run.stdout, "Please wait while we scan the disc...\n");
    }
    assert!(!root.join("BDINFO.BigBuckBunny.txt").exists());

    let run = bdinfo(&root, &["--list"]);
    assert_eq!((run.code, &*run.stderr), (Some(0), notice));
    assert_eq!(rows(&run.stdout), ["1 1 00000.MPLS 00:00:30"]);
}

#[test]
fn the_key_file_of_a_decrypted_disc_does_not_matter() {
    let (_parent, root) = marked_copy("decrypted");
    succeed(&root, &["-w"]);
    let report = std::fs::read(root.join("BDINFO.BigBuckBunny.txt")).expect("read the report");
    assert!(report == GOLDEN.as_bytes());
}

#[test]
fn a_cut_off_stream_file_is_a_notice() {
    let parent = TempDir::new("cut");
    let root = parent.0.join("MultiPlaylist");
    copy_tree(&fixture("MultiPlaylist"), &root);
    let stream = std::fs::File::options()
        .write(true)
        .open(root.join("BDMV/STREAM/00011.m2ts"))
        .expect("open the stream file");
    // 500 of 1640 s: every second has 3840 bytes.
    stream.set_len(500 * 3840).expect("cut the stream file");

    let run = succeed(&root, &["-w"]);
    let notice = "warning: 00011.M2TS is shorter than declared: measured ";
    // Two playlists play the file.
    assert_eq!(run.stderr.matches(notice).count(), 1, "{}", run.stderr);
    assert!(run.stderr.contains(" of 1640.0 s ("), "{}", run.stderr);
    let path = root.join("BDINFO.MultiPlaylist.txt");
    let report = std::fs::read_to_string(path).expect("read the report");
    assert!(!report.contains("WARNING") && !report.contains("shorter than declared"));
}

#[test]
fn a_disc_path_is_required() {
    let run = Command::new(env!("CARGO_BIN_EXE_bdtools"))
        .arg("bdinfo")
        .output()
        .expect("run bdtools");
    assert_eq!(run.status.code(), Some(2));
    assert!(run.stdout.is_empty());
}
