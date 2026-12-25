use super::testing::{FailingFs, aligned_unit, disc_with, title_xml};
use super::*;
use crate::vfs::MemFs;

/// A scan that records failures, with the failures as text.
fn scan(fs: &dyn DiscFs) -> (DiscOverview, Vec<String>) {
    let mut errors = Vec::new();
    let overview = read_overview(fs, None, &mut Sink::resilient(&mut errors)).unwrap();
    let errors = errors.iter().map(ToString::to_string).collect();
    (overview, errors)
}

fn strict_scan(fs: &dyn DiscFs) -> Result<DiscOverview, BdError> {
    read_overview(fs, None, &mut Sink::strict())
}

/// What a scan found, but for the directories.
fn findings(overview: &DiscOverview) -> String {
    let DiscOverview {
        volume_label,
        disc_title,
        size,
        interleaved_size,
        ..
    } = overview;
    let flags = [
        ("3d", overview.is_3d),
        ("uhd", overview.is_uhd),
        ("aacs", overview.is_aacs_encrypted),
        ("bd+", overview.is_bd_plus),
        ("java", overview.is_bd_java),
        ("dbox", overview.is_dbox),
        ("psp", overview.is_psp),
    ];
    let flags: Vec<_> = flags
        .into_iter()
        .filter_map(|(name, is_set)| is_set.then_some(name))
        .collect();
    let flags = flags.join(" ");
    format!("{volume_label} {disc_title:?} {size}+{interleaved_size} [{flags}]")
}

/// A disc with everything that sets a flag but encryption.
fn full_disc() -> MemFs {
    disc_with(&[
        ("BDSVM/", &[]),
        ("BDMV/index.bdmv", b"INDX0300\x00\x00"),
        ("BDMV/PLAYLIST/00000.mpls", &[0; 60]),
        ("BDMV/CLIPINF/00000.clpi", &[0; 40]),
        ("BDMV/STREAM/00000.m2ts", &[0; 1000]),
        ("BDMV/STREAM/SSIF/00000.ssif", &[0; 500]),
        ("BDMV/META/DL/thumb.jpg", b"x"),
        ("BDMV/META/DL/bdmt_eng.xml", &title_xml("Movie")),
        ("BDMV/BDJO/00000.bdjo", b"x"),
        ("SNP/clip.mnv", b"x"),
        ("FilmIndex.xml", b"x"),
    ])
}

#[test]
fn a_disc_with_everything() {
    let disc = full_disc();
    let size = 10 + 60 + 40 + 1000 + 1 + title_xml("Movie").len() + 3;
    let expected = format!("DISC Some(\"Movie\") {size}+500 [3d uhd bd+ java dbox psp]");
    let (overview, errors) = scan(&disc);
    assert_eq!(findings(&overview), expected);
    assert_eq!(errors, [""; 0]);
    assert_eq!(findings(&strict_scan(&disc).unwrap()), expected);
    assert_eq!(overview.layout.ssif.unwrap().name(), "SSIF");
}

#[test]
fn directories_without_the_right_files_set_no_flag() {
    let disc = disc_with(&[
        ("BDMV/BDJO/", &[]),
        ("BDMV/STREAM/SSIF/", &[]),
        ("BDMV/PLAYLIST/00000.mpls", &[0; 60]),
        ("BDMV/CLIPINF/00000.clpi", &[0; 40]),
        ("BDMV/META/note.txt", b"x"),
        ("SNP/note.txt", b"x"),
        ("readme.txt", b"x"),
    ]);
    let (overview, errors) = scan(&disc);
    assert_eq!(findings(&overview), "DISC None 103+0 []");
    assert_eq!(errors, [""; 0]);
}

#[test]
fn a_disc_without_its_directories_is_rejected() {
    for dirs in [&["random/"][..], &["BDMV/PLAYLIST/"], &["BDMV/CLIPINF/"]] {
        let files: Vec<_> = dirs.iter().map(|&dir| (dir, &[][..])).collect();
        let error = strict_scan(&disc_with(&files)).unwrap_err();
        assert_eq!(error.to_string(), "unable to locate BD structure");
    }
}

/// The empty directories every disc needs.
const BARE: [(&str, &[u8]); 2] = [("BDMV/CLIPINF/", &[]), ("BDMV/PLAYLIST/", &[])];

fn disc_with_index(files: &[(&str, &[u8])]) -> MemFs {
    disc_with(&[&BARE[..], files].concat())
}

#[test]
fn encryption_is_found_without_recording_anything() {
    let encrypted = aligned_unit(&[0]).repeat(2);
    let disc = disc_with_index(&[
        ("AACS/Unit_Key_RO.inf", &[]),
        ("BDMV/STREAM/00000.m2ts", &encrypted),
    ]);
    let (overview, errors) = scan(&disc);
    assert!(overview.is_aacs_encrypted);
    assert_eq!(errors, [""; 0]);
}

#[test]
fn a_given_verdict_on_encryption_replaces_the_examination() {
    let disc = disc_with_index(&[
        ("AACS/Unit_Key_RO.inf", &[]),
        ("BDMV/STREAM/00000.m2ts", &[0; 100]),
    ]);
    let stream = "open BDMV/STREAM/00000.m2ts".to_owned();
    for given in [None, Some(true), Some(false)] {
        let fs = FailingFs::new(disc.clone(), usize::MAX);
        let overview = read_overview(&fs, given, &mut Sink::strict()).unwrap();
        assert_eq!(overview.is_aacs_encrypted, given.unwrap_or(false));
        assert_eq!(fs.log().contains(&stream), given.is_none());
    }
}

const INDEX: &str = "BDMV/index.bdmv";
const BACKUP_INDEX: &str = "BDMV/BACKUP/index.bdmv";

#[test]
fn an_index_without_its_tag_is_recorded_and_not_uhd() {
    for (index, version) in [(&b"XXXXjunk"[..], "XXXXjunk"), (b"XX", "")] {
        let disc = disc_with_index(&[(INDEX, index)]);
        let (overview, errors) = scan(&disc);
        assert!(!overview.is_uhd);
        let expected = format!("discovery index.bdmv: unknown file type: {version}");
        assert_eq!(errors, [expected]);
        assert!(!strict_scan(&disc).unwrap().is_uhd);
    }
}

#[test]
fn the_backup_replaces_an_index_without_its_tag() {
    for (backup, is_uhd) in [
        (&b"INDX0300"[..], true),
        (b"INDX0200", false),
        (b"YYYYjunk", false),
    ] {
        let disc = disc_with_index(&[(INDEX, b"XXXXjunk"), (BACKUP_INDEX, backup)]);
        let (overview, errors) = scan(&disc);
        assert_eq!(overview.is_uhd, is_uhd);
        assert_eq!(
            errors,
            ["discovery index.bdmv: unknown file type: XXXXjunk"]
        );
        assert!(!strict_scan(&disc).unwrap().is_uhd);
    }
    let other_backup = ("BDMV/BACKUP/PLAYLIST/00000.mpls", &b"x"[..]);
    let (overview, errors) = scan(&disc_with_index(&[(INDEX, b"XXXXjunk"), other_backup]));
    assert!(!overview.is_uhd);
    assert_eq!(errors.len(), 1);
}

#[test]
fn the_backup_replaces_an_unreadable_index() {
    let unreadable = "discovery index.bdmv: io error: read failed";
    let untagged = "discovery index.bdmv: unknown file type: XXXXjunk";
    for (backup, is_uhd, expected) in [
        (&b"INDX0300"[..], true, &[unreadable][..]),
        (b"XXXXjunk", false, &[unreadable, untagged]),
    ] {
        let disc = disc_with_index(&[(INDEX, &[0]), (BACKUP_INDEX, backup)])
            .with_read_fault(&["BDMV", "index.bdmv"], 0);
        let (overview, errors) = scan(&disc);
        assert_eq!(overview.is_uhd, is_uhd);
        assert_eq!(errors, expected);
        assert!(strict_scan(&disc).is_err());
    }
}

#[test]
fn unreadable_metadata_leaves_the_defaults() {
    let disc = disc_with_index(&[(INDEX, &[0]), ("BDMV/META/bdmt_eng.xml", &[0])])
        .with_read_fault(&["BDMV", "index.bdmv"], 0)
        .with_read_fault(&["BDMV", "META", "bdmt_eng.xml"], 0);
    let (overview, errors) = scan(&disc);
    assert_eq!(findings(&overview), "DISC None 2+0 []");
    assert_eq!(
        errors,
        [
            "discovery index.bdmv: io error: read failed",
            "discovery META: io error: read failed"
        ]
    );
    assert!(strict_scan(&disc).is_err());
}

#[test]
fn every_failure_is_reported() {
    let probe = FailingFs::new(full_disc(), usize::MAX);
    let clean = findings(&scan(&probe).0);
    let mut unrecorded = Vec::new();
    for step in 0..probe.steps() {
        let fs = FailingFs::new(full_disc(), step);
        let mut errors = Vec::new();
        let overview = read_overview(&fs, None, &mut Sink::resilient(&mut errors));
        // The first eight steps look for the directories.
        assert_eq!(overview.is_err(), step < 8, "step {step}");
        if let Ok(overview) = overview
            && errors.is_empty()
        {
            assert_eq!(findings(&overview), clean);
            unrecorded.push(fs.log()[step].clone());
        }
    }
    // Only the search for the AACS key file.
    assert_eq!(unrecorded, ["list_dirs "]);

    let probe = FailingFs::new(full_disc(), usize::MAX);
    strict_scan(&probe).unwrap();
    let failing =
        (0..probe.steps()).filter(|&step| strict_scan(&FailingFs::new(full_disc(), step)).is_err());
    assert_eq!(failing.count(), probe.steps() - 1);
}
