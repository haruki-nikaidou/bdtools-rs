//! What the report says about the disc as a whole.

use super::format::group;
use super::table::push_field;
use crate::scan::Disc;

/// The version of BDInfo whose format this is. Readers of the report look for it.
const VERSION: &str = "0.8.0.1";

const NOTES: &str = "\r\n\
    Notes:          \r\n\
    \r\n\
    BDINFO HOME:\r\n\
    \x20 Cinema Squid (old)\r\n\
    \x20   http://www.cinemasquid.com/blu-ray/tools/bdinfo\r\n\
    \x20 UniqProject GitHub (new)\r\n\
    \x20   https://github.com/UniqProject/BDInfo\r\n\
    \r\n\
    INCLUDES FORUMS REPORT FOR:\r\n\
    \x20 AVS Forum Blu-ray Audio and Video Specifications Thread\r\n\
    \x20   http://www.avsforum.com/avs-vb/showthread.php?t=1155731\r\n\
    \r\n";

/// Appends the beginning of the report.
pub(super) fn push_header(out: &mut String, disc: &Disc) {
    push_disc_info(out, disc, VERSION);
    out.push_str(NOTES);
}

/// Appends the `DISC INFO` section. Its version is marked as beta.
pub(super) fn push_forum_disc_info(out: &mut String, disc: &Disc) {
    out.push_str("DISC INFO:\r\n");
    push_disc_info(out, disc, &format!("{VERSION}b"));
}

fn push_disc_info(out: &mut String, disc: &Disc, version: &str) {
    push_identity(out, disc);
    let extras = disc.extra_features();
    if !extras.is_empty() {
        push_field(out, "Extras:", extras.join(", "));
    }
    push_field(out, "BDInfo:", version);
}

/// Appends title, label, size and protection.
pub(super) fn push_identity(out: &mut String, disc: &Disc) {
    if let Some(title) = disc.disc_title.as_deref().filter(|title| !title.is_empty()) {
        push_field(out, "Disc Title:", title);
    }
    push_field(out, "Disc Label:", &disc.volume_label);
    let size = group(disc.full_size().into());
    push_field(out, "Disc Size:", format_args!("{size} bytes"));
    push_field(out, "Protection:", protection(disc));
}

/// The protection that a disc of this kind has; the report does not say whether
/// it is still in place.
const fn protection(disc: &Disc) -> &'static str {
    if disc.is_bd_plus {
        "BD+"
    } else if disc.is_uhd {
        "AACS2"
    } else {
        "AACS"
    }
}
