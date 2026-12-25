use super::*;
use crate::bits::testing::buf;
use crate::stream::{TsStreamType, TsVideoFormat};

/// A fresh MVC video stream.
fn stream() -> TsVideoStream {
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::MvcVideo;
    s
}

#[test]
fn scan_initializes_the_stream_and_touches_nothing_else() {
    let mut s = stream();
    let mut b = buf(&[0x00, 0x00, 0x01, 0x09, 0xFF]);
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    assert!(s.base.is_vbr);
    assert!(s.base.is_initialized);
    assert_eq!(tag, None); // MVC never sets the tag
    assert!(s.encoding_profile.is_none()); // nor a profile
}

#[test]
fn mvc_codec_strings_and_base_view_description() {
    // MVC rides the 3D titles: the base-view eye tag + resolution come from the
    // metadata, joined ahead of the (empty) codec contribution.
    let mut s = stream();
    s.base.base_view = Some(true);
    s.set_video_format(TsVideoFormat::Videoformat1080p);
    let mut b = buf(&[]);
    scan(&mut s, &mut b, &mut None);
    assert_eq!(s.codec_short_name(), "MVC");
    assert_eq!(s.codec_name(), "MPEG-4 MVC Video");
    assert_eq!(s.description(), "Right Eye / 1080p");
}
