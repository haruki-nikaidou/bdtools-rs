//! Readable names for Matroska CodecIDs, the same ones mkvmerge shows.

/// The FourCCs of MPEG-4 part 2 video in Video for Windows tracks.
const MPEG4_FOURCCS: [&[u8; 4]; 5] = [b"XVID", b"DIVX", b"DX50", b"FMP4", b"MP4V"];

/// The codec of a track. An unknown CodecID stands for itself.
pub(super) fn label(codec_id: &str, codec_private: Option<&[u8]>) -> String {
    let private = codec_private.unwrap_or_default();
    let name = match codec_id {
        "V_MS/VFW/FOURCC" => return vfw_label(private).unwrap_or_else(|| codec_id.to_owned()),
        "A_MS/ACM" => return acm_label(private).unwrap_or_else(|| codec_id.to_owned()),
        "V_MPEG4/ISO/AVC" => "AVC/H.264/MPEG-4p10",
        "V_MPEGH/ISO/HEVC" => "HEVC/H.265/MPEG-H",
        "V_MPEG4/ISO/SP" | "V_MPEG4/ISO/ASP" | "V_MPEG4/ISO/AP" => "MPEG-4p2",
        "V_MPEG1" | "V_MPEG2" => "MPEG-1/2",
        "V_VP8" => "VP8",
        "V_VP9" => "VP9",
        "V_AV1" => "AV1",
        "V_THEORA" => "Theora",
        "V_DIRAC" => "Dirac",
        "V_PRORES" => "ProRes",
        _ if codec_id.starts_with("V_REAL/") => "RealVideo",
        _ if codec_id == "A_AAC" || codec_id.starts_with("A_AAC/") => "AAC",
        "A_AC3" => "AC-3",
        "A_EAC3" => "E-AC-3",
        "A_DTS" => "DTS",
        "A_TRUEHD" => "TrueHD",
        "A_MLP" => "MLP",
        "A_MPEG/L2" => "MP2",
        "A_MPEG/L3" => "MP3",
        "A_FLAC" => "FLAC",
        "A_OPUS" => "Opus",
        "A_VORBIS" => "Vorbis",
        "A_ALAC" => "ALAC",
        "A_WAVPACK4" => "WavPack4",
        "A_TTA1" => "TrueAudio",
        "A_PCM/INT/LIT" | "A_PCM/INT/BIG" | "A_PCM/FLOAT/IEEE" => "PCM",
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => "SubRip/SRT",
        "S_TEXT/ASS" | "S_TEXT/SSA" => "SubStationAlpha",
        "S_TEXT/WEBVTT" => "WebVTT",
        "S_TEXT/USF" => "UniversalSubtitleFormat",
        "S_HDMV/PGS" => "HDMV PGS",
        "S_HDMV/TEXTST" => "HDMV TextST",
        "S_DVBSUB" => "DVBSUB",
        "S_VOBSUB" | "S_VOBSUB/ZLIB" => "VobSub",
        "B_VOBBTN" => "VobButton",
        _ => codec_id,
    };
    name.to_owned()
}

/// The CodecPrivate is a BITMAPINFOHEADER.
fn vfw_label(private: &[u8]) -> Option<String> {
    let fourcc: [u8; 4] = private.get(16..20)?.try_into().ok()?;
    if MPEG4_FOURCCS.contains(&&fourcc.map(|byte| byte.to_ascii_uppercase())) {
        return Some("MPEG-4p2".to_owned());
    }
    if &fourcc == b"WVC1" {
        return Some("VC-1".to_owned());
    }
    let number = u32::from_be_bytes(fourcc);
    let text = fourcc.escape_ascii();
    Some(format!("0x{number:08x} \"{text}\""))
}

/// The CodecPrivate is a WAVEFORMATEX.
fn acm_label(private: &[u8]) -> Option<String> {
    let tag = u16::from_le_bytes(private.get(..2)?.try_into().ok()?);
    Some(match tag {
        0x0001 | 0x0003 => "PCM".to_owned(),
        0x0050 => "MP2".to_owned(),
        0x0055 => "MP3".to_owned(),
        0x00FF => "AAC".to_owned(),
        0x2000 => "AC-3".to_owned(),
        0x2001 => "DTS".to_owned(),
        _ => format!("unknown, format tag 0x{tag:04x}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_formats_are_named_by_their_codec_private() {
        let vfw = |fourcc: &[u8; 4]| {
            let private = [&[0; 16][..], fourcc, &[0; 20]].concat();
            label("V_MS/VFW/FOURCC", Some(&private))
        };
        assert_eq!(vfw(b"xvid"), "MPEG-4p2");
        assert_eq!(vfw(b"WVC1"), "VC-1");
        assert_eq!(vfw(b"WMV2"), "0x574d5632 \"WMV2\"");
        let acm = |tag: u8| label("A_MS/ACM", Some(&[tag, 0, 1, 0]));
        assert_eq!(acm(0x55), "MP3");
        assert_eq!(acm(2), "unknown, format tag 0x0002");
        assert_eq!(label("A_MS/ACM", None), "A_MS/ACM");
        assert_eq!(label("X_NEW", None), "X_NEW");
    }
}
