use super::*;
use ffmpeg_next::codec::Id;

fn stream(medium: media::Type, disposition: Disposition) -> AvStreamInfo {
    AvStreamInfo {
        medium,
        disposition: disposition.bits() as u32,
        ..crate::packetizer::testing::video_info(Id::H264)
    }
}

#[test]
fn track_ids_skip_what_is_no_track() {
    use media::Type::{Attachment, Audio, Data, Subtitle, Video};
    let none = Disposition::empty();
    let streams = [
        stream(Data, none),
        stream(Video, none),
        stream(Video, Disposition::ATTACHED_PIC),
        stream(Attachment, none),
        stream(Video, none),
        stream(Audio, none),
        stream(Subtitle, none),
    ];
    let expected = [
        Route::Ignored,
        Route::Track(0),
        Route::Ignored,
        Route::Ignored,
        Route::Track(1),
        Route::Track(2),
        Route::Track(3),
    ];
    assert_eq!(routes(&streams, None, None), expected);

    let layers = routes(&streams, Some((1, 4)), None);
    assert_eq!(layers[1], Route::Track(0));
    assert_eq!(
        layers[4..],
        [Route::Enhancement(0), Route::Track(1), Route::Track(2)]
    );

    let tids = BTreeMap::from([(5, 7), (2, 8)]);
    let chosen = routes(&streams, None, Some(&tids));
    assert_eq!(
        chosen
            .iter()
            .filter(|&&route| route != Route::Ignored)
            .count(),
        1
    );
    assert_eq!(chosen[5], Route::Track(0));
}

#[test]
fn a_default_makes_the_flag_known_for_its_kind() {
    let default = Disposition::DEFAULT;
    let streams = [
        stream(media::Type::Audio, Disposition::FORCED),
        stream(media::Type::Audio, default | Disposition::COMMENT),
        stream(media::Type::Subtitle, Disposition::HEARING_IMPAIRED),
        stream(media::Type::Video, default | Disposition::ATTACHED_PIC),
    ];
    let kinds = kinds_with_default(&streams);
    assert_eq!(kinds, [media::Type::Audio]);
    assert_eq!(
        flags(&streams[0], true),
        [(ids::FLAG_DEFAULT, 0), (ids::FLAG_FORCED, 1)]
    );
    assert_eq!(
        flags(&streams[1], true),
        [(ids::FLAG_DEFAULT, 1), (ids::FLAG_COMMENTARY, 1)]
    );
    assert_eq!(flags(&streams[2], false), [(ids::FLAG_HEARING_IMPAIRED, 1)]);
}

#[test]
fn only_a_known_language_counts() {
    let langs = Tables::builtin();
    let of = |value: &str| {
        let info = AvStreamInfo {
            metadata: vec![("language".to_owned(), value.to_owned())],
            ..stream(media::Type::Audio, Disposition::empty())
        };
        language(&info, &langs).map(|language| language.iso639_2)
    };
    assert_eq!(of("jpn").as_deref(), Some("jpn"));
    assert_eq!(of("ger,eng").as_deref(), Some("ger"));
    for unknown in ["und", "", "???"] {
        assert_eq!(of(unknown), None, "{unknown}");
    }
}
