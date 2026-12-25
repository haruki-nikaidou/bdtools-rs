use super::*;
use crate::report::tests::stream;

#[test]
fn the_forums_audio_cell_needs_both_rate_and_depth() {
    let mut s = stream(0x1100, TsStreamType::DtsHdMasterAudio);
    s.codec_alt_name = "DTS-HD MA";
    s.channel_description = "5.1".to_owned();
    s.bitrate = 768_000;
    s.sample_rate = 48_000;
    assert_eq!(forum_audio(&s), "DTS-HD MA 5.1 768 kbps");
    s.bit_depth = 24;
    assert_eq!(forum_audio(&s), "DTS-HD MA 5.1 768 kbps (48kHz/24-bit)");
    s.sample_rate = 0;
    assert_eq!(forum_audio(&s), "DTS-HD MA 5.1 768 kbps");
}

#[test]
fn the_secondary_audio_cell_takes_the_first_same_language_main_track() {
    let mut first = stream(4352, TsStreamType::DtsHdMasterAudio);
    first.language_code = "eng".to_owned();
    let mut wrong_language = stream(4353, TsStreamType::Ac3Audio);
    wrong_language.language_code = "fra".to_owned();
    let mut secondary_type = stream(4354, TsStreamType::Ac3PlusSecondaryAudio);
    secondary_type.language_code = "eng".to_owned();
    let mut express = stream(4355, TsStreamType::DtsHdSecondaryAudio);
    express.language_code = "eng".to_owned();
    let mut stereo_ac3 = stream(4356, TsStreamType::Ac3Audio);
    stereo_ac3.language_code = "eng".to_owned();
    stereo_ac3.channel_count = 2;
    let mut pick = stream(4357, TsStreamType::Ac3Audio);
    pick.language_code = "eng".to_owned();
    pick.codec_alt_name = "DD AC3";
    pick.channel_description = "5.1".to_owned();

    let streams = [
        first.clone(),
        wrong_language,
        secondary_type,
        express,
        stereo_ac3,
        pick,
    ];
    let all: Vec<&StreamSummary> = streams.iter().collect();
    assert_eq!(secondary_audio(&all).map(|s| s.pid.get()), Some(4357));
    assert_eq!(secondary_audio(&[]), None);
    assert_eq!(secondary_audio(&[&first]), None);
}
