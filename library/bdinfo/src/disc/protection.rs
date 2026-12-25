//! Signs of copy protection.

use std::cmp::Reverse;
use std::io::{self, Read};

use super::layout::Dir;
use crate::error::BdError;
use crate::vfs::{BdFileKind, DiscFs};

/// A transport stream packet with its four-byte arrival time in front.
const PACKET_LEN: usize = 192;
const SYNC_OFFSET: usize = 4;
const SYNC_BYTE: u8 = 0x47;

/// AACS encrypts 32 packets at a time but for their first 16 bytes, so of 32 sync
/// bytes only the first stays readable.
const UNIT_LEN: usize = 32 * PACKET_LEN;
/// How many files, and how many units of each, are examined.
const SAMPLED_FILES: usize = 2;
const SAMPLED_UNITS: usize = 2;
/// How many of the other 31 sync bytes may be there by chance. Each is with a
/// probability of 1 in 256.
const MAX_STRAY_SYNCS: usize = 3;

/// Whether the disc has a directory of BD+.
pub(super) fn has_bd_plus(fs: &dyn DiscFs) -> Result<bool, BdError> {
    let found = Dir::root().find_directory(fs, |name| {
        ["BDSVM", "SLYVM", "ANYVM"]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
    })?;
    Ok(found.is_some())
}

/// Whether the stream files are encrypted with AACS.
///
/// The key file alone proves nothing, because programs that decrypt a disc copy it
/// along, so the start of the largest stream files must look encrypted too.
/// Anything that cannot be read counts as not encrypted and is not recorded.
pub(super) fn is_aacs_encrypted(fs: &dyn DiscFs, stream: Option<&Dir>) -> bool {
    has_key_file(fs)
        && stream.is_some_and(|stream| are_streams_encrypted(fs, stream).unwrap_or(false))
}

fn has_key_file(fs: &dyn DiscFs) -> bool {
    let directories = Dir::root().directories(fs).unwrap_or_default();
    directories
        .iter()
        .filter(|directory| directory.name().eq_ignore_ascii_case("AACS"))
        .any(|aacs| {
            aacs.has_file(fs, |name| name.eq_ignore_ascii_case("Unit_Key_RO.inf"))
                .unwrap_or(false)
        })
}

fn are_streams_encrypted(fs: &dyn DiscFs, stream: &Dir) -> io::Result<bool> {
    let mut files = stream.files_of_kind(fs, BdFileKind::Stream)?;
    files.sort_by(|a, b| (Reverse(a.size), &a.name).cmp(&(Reverse(b.size), &b.name)));
    files.truncate(SAMPLED_FILES);
    for file in &files {
        let mut reader = stream.open(fs, &file.name)?;
        let mut unit = [0; UNIT_LEN];
        for _ in 0..SAMPLED_UNITS {
            reader.read_exact(&mut unit)?;
            if !is_encrypted_unit(&unit) {
                return Ok(false);
            }
        }
    }
    Ok(!files.is_empty())
}

fn is_encrypted_unit(unit: &[u8; UNIT_LEN]) -> bool {
    let (packets, _) = unit.as_chunks::<PACKET_LEN>();
    let has_sync = |packet: &[u8; PACKET_LEN]| packet[SYNC_OFFSET] == SYNC_BYTE;
    let syncs = packets.iter().filter(|packet| has_sync(packet)).count();
    has_sync(&packets[0]) && syncs <= 1 + MAX_STRAY_SYNCS
}

#[cfg(test)]
mod tests {
    use super::super::testing::{FailingFs, aligned_unit, disc_with};
    use super::*;

    const STREAM: &str = "BDMV/STREAM";
    const KEY: (&str, &[u8]) = ("AACS/Unit_Key_RO.inf", &[]);

    /// Two units that look encrypted.
    fn encrypted() -> Vec<u8> {
        aligned_unit(&[0]).repeat(2)
    }

    /// Two units with all their sync bytes.
    fn clear() -> Vec<u8> {
        aligned_unit(&std::array::from_fn::<_, 32, _>(|packet| packet)).repeat(2)
    }

    /// The verdict on a disc with the key file and these stream files.
    fn is_encrypted(streams: &[(&str, Vec<u8>)]) -> bool {
        let mut disc = disc_with(&[KEY]);
        for (name, data) in streams {
            disc.add_file(&["BDMV", "STREAM"], name, data.as_slice());
        }
        verdict(&disc)
    }

    fn verdict(disc: &dyn DiscFs) -> bool {
        is_aacs_encrypted(disc, Some(&Dir::at(STREAM)))
    }

    #[test]
    fn an_encrypted_unit_has_the_first_sync_and_few_others() {
        let check = |packets: &[usize]| {
            let unit = aligned_unit(packets);
            is_encrypted_unit(unit.as_slice().try_into().unwrap())
        };
        assert!(check(&[0]));
        assert!(check(&[0, 7, 15, 31]));
        assert!(!check(&[0, 7, 15, 20, 31]));
        assert!(!check(&[7, 15, 20, 31]));
        assert!(!check(&[]));
        assert!(!check(&std::array::from_fn::<_, 32, _>(|packet| packet)));
    }

    #[test]
    fn encrypted_streams_beside_the_key_file_are_recognized() {
        assert!(is_encrypted(&[("00000.m2ts", encrypted())]));
        assert!(is_encrypted(&[
            ("00000.m2ts", encrypted()),
            ("00001.m2ts", encrypted()),
        ]));
        let lower_case = disc_with(&[
            ("aacs/UNIT_KEY_RO.INF", &[]),
            ("BDMV/STREAM/00000.m2ts", &encrypted()),
        ]);
        assert!(verdict(&lower_case));
    }

    #[test]
    fn a_decrypted_copy_with_the_key_file_is_not_encrypted() {
        assert!(!is_encrypted(&[
            ("00000.m2ts", clear()),
            ("00001.m2ts", clear()),
        ]));
        assert!(!is_encrypted(&[
            ("00000.m2ts", encrypted()),
            ("00001.m2ts", clear()),
        ]));
        let clear_second_unit = [&encrypted()[..UNIT_LEN], &clear()[..UNIT_LEN]].concat();
        assert!(!is_encrypted(&[("00000.m2ts", clear_second_unit)]));
    }

    #[test]
    fn encrypted_streams_without_the_key_file_do_not_count() {
        let stream = ("BDMV/STREAM/00000.m2ts", &*encrypted());
        assert!(!verdict(&disc_with(&[stream])));
        let other_file = ("AACS/Content000.cer", &b"x"[..]);
        assert!(!verdict(&disc_with(&[other_file, stream])));
    }

    #[test]
    fn the_key_file_without_enough_stream_data_does_not_count() {
        assert!(!is_aacs_encrypted(&disc_with(&[KEY]), None));
        assert!(!is_encrypted(&[]));
        assert!(!is_encrypted(&[("00000.m2ts", aligned_unit(&[0]))]));
    }

    #[test]
    fn the_two_largest_files_are_examined_then_the_first_by_name() {
        assert!(is_encrypted(&[
            ("00002.m2ts", vec![0; 100]),
            ("00001.m2ts", encrypted()),
            ("00000.m2ts", encrypted().repeat(2)),
        ]));
        assert!(!is_encrypted(&[
            ("00000.m2ts", encrypted().repeat(2)),
            ("00002.m2ts", encrypted()),
            ("00001.m2ts", clear()),
        ]));
    }

    #[test]
    fn what_cannot_be_read_counts_as_not_encrypted() {
        let disc = disc_with(&[KEY, ("BDMV/STREAM/00000.m2ts", &encrypted())]);
        let probe = FailingFs::new(disc.clone(), usize::MAX);
        assert!(verdict(&probe));
        assert_eq!(probe.steps(), 4);
        for step in 0..probe.steps() {
            let failing = FailingFs::new(disc.clone(), step);
            assert!(!verdict(&failing), "failure of step {step}");
        }
        let path = ["BDMV", "STREAM", "00000.m2ts"];
        assert!(!verdict(&disc.with_read_fault(&path, 0)));
    }

    #[test]
    fn bd_plus_has_one_of_three_directories() {
        for (name, expected) in [
            ("BDSVM", true),
            ("slyvm", true),
            ("ANYVM", true),
            ("CERTIFICATE", false),
        ] {
            let disc = disc_with(&[(&format!("{name}/file"), &[])]);
            assert_eq!(has_bd_plus(&disc).unwrap(), expected, "{name}");
        }
        assert!(!has_bd_plus(&disc_with(&[("BDSVM", &[])])).unwrap());
    }
}
