//! Subtitles of DVDs.

use super::{Packetizer, entry, passthrough};
use crate::av::stream_info::AvStreamInfo;
use crate::error::Error;
use crate::matroska::track::TrackKind;

/// The CodecPrivate is the text of an `.idx` file up to the timestamps: the size of the video
/// and the palette.
pub(super) fn create(info: &AvStreamInfo) -> Result<Box<dyn Packetizer>, Error> {
    let entry = entry::base(TrackKind::Subtitle, "S_VOBSUB");
    passthrough::with_private(info, entry, info.extradata.clone())
}
