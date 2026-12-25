use super::*;

#[test]
fn set_video_format_derives_height_and_scan() {
    // (format, expected height, expected interlaced) — every switch arm.
    let cases = [
        (TsVideoFormat::Videoformat480i, 480, true),
        (TsVideoFormat::Videoformat480p, 480, false),
        (TsVideoFormat::Videoformat576i, 576, true),
        (TsVideoFormat::Videoformat576p, 576, false),
        (TsVideoFormat::Videoformat720p, 720, false),
        (TsVideoFormat::Videoformat1080i, 1080, true),
        (TsVideoFormat::Videoformat1080p, 1080, false),
        (TsVideoFormat::Videoformat2160p, 2160, false),
    ];
    for (fmt, height, interlaced) in cases {
        let mut v = TsVideoStream::default();
        v.set_video_format(fmt);
        assert_eq!(v.video_format(), fmt);
        assert_eq!(v.height, height, "height for {fmt:?}");
        assert_eq!(v.is_interlaced, interlaced, "scan for {fmt:?}");
    }
    // Unknown leaves the derived fields at their current values.
    let mut v = TsVideoStream {
        height: 99,
        is_interlaced: true,
        ..Default::default()
    };
    v.set_video_format(TsVideoFormat::Unknown);
    assert_eq!(v.video_format(), TsVideoFormat::Unknown);
    assert_eq!(v.height, 99);
    assert!(v.is_interlaced);
}

#[test]
fn set_frame_rate_derives_enumerator_and_denominator() {
    let cases = [
        (TsFrameRate::Framerate23_976, 24_000, 1001),
        (TsFrameRate::Framerate24, 24_000, 1000),
        (TsFrameRate::Framerate25, 25_000, 1000),
        (TsFrameRate::Framerate29_97, 30_000, 1001),
        (TsFrameRate::Framerate50, 50_000, 1000),
        (TsFrameRate::Framerate59_94, 60_000, 1001),
    ];
    for (rate, num, den) in cases {
        let mut v = TsVideoStream::default();
        v.set_frame_rate(rate);
        assert_eq!(v.frame_rate(), rate);
        assert_eq!(v.frame_rate_enumerator, num, "enumerator for {rate:?}");
        assert_eq!(v.frame_rate_denominator, den, "denominator for {rate:?}");
    }
    // Unknown leaves the derived fields untouched.
    let mut v = TsVideoStream {
        frame_rate_enumerator: 7,
        frame_rate_denominator: 11,
        ..Default::default()
    };
    v.set_frame_rate(TsFrameRate::Unknown);
    assert_eq!(v.frame_rate(), TsFrameRate::Unknown);
    assert_eq!(v.frame_rate_enumerator, 7);
    assert_eq!(v.frame_rate_denominator, 11);
}

#[test]
fn the_exact_format_info_respells_only_the_luminance_entry() {
    let ext = HevcExtendedData {
        mastering_display_luminance_exact: "min: 0.0010 cd/m2, max: 1000.0000 cd/m2".to_owned(),
        extended_format_info: vec![
            "HDR10".to_owned(),
            "Mastering display luminance: min: 0.0010 cd/m2, max: 1000 cd/m2".to_owned(),
        ],
    };
    assert_eq!(
        ext.extended_format_info_exact(),
        [
            "HDR10",
            "Mastering display luminance: min: 0.0010 cd/m2, max: 1000.0000 cd/m2"
        ]
    );
    // Without a stored exact spelling the entries pass through unchanged.
    let plain = HevcExtendedData {
        extended_format_info: vec!["Mastering display luminance: raw".to_owned()],
        mastering_display_luminance_exact: String::new(),
    };
    assert_eq!(
        plain.extended_format_info_exact(),
        ["Mastering display luminance: raw"]
    );
}
