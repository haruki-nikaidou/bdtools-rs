use super::*;
use crate::bits::testing::buf;
use crate::codec::hevc::scan;
use crate::codec::hevc::testing::*;
use crate::stream::{TsStreamType, TsVideoStream};

#[test]
fn colour_primaries_table_covers_every_arm() {
    let cases = [
        (1_u8, "BT.709"),
        (4, "BT.470 System M"),
        (5, "BT.601 PAL"),
        (6, "BT.601 NTSC"),
        (7, "SMPTE 240M"),
        (8, "Generic film"),
        (9, "BT.2020"),
        (10, "XYZ"),
        (11, "DCI P3"),
        (12, "Display P3"),
        (22, "EBU Tech 3213"),
        (0, ""),
        (2, ""),
        (255, ""),
    ];
    for (code, name) in cases {
        assert_eq!(colour_primaries(code), name, "primaries {code}");
    }
}

#[test]
fn transfer_characteristics_table_covers_every_arm() {
    let cases = [
        (1_u8, "BT.709"),
        (4, "BT.470 System M"),
        (5, "BT.470 System B/G"),
        (6, "BT.601"),
        (7, "SMPTE 240M"),
        (8, "Linear"),
        (9, "Logarithmic (100:1)"),
        (10, "Logarithmic (316.22777:1)"),
        (11, "xvYCC"),
        (12, "BT.1361"),
        (13, "sRGB/sYCC"),
        (14, "BT.2020 (10-bit)"),
        (15, "BT.2020 (12-bit)"),
        (16, "PQ"),
        (17, "SMPTE 428M"),
        (18, "HLG"),
        (0, ""),
        (255, ""),
    ];
    for (code, name) in cases {
        assert_eq!(transfer_characteristics(code), name, "transfer {code}");
    }
}

#[test]
fn matrix_coefficients_table_covers_every_arm() {
    let cases = [
        (0_u8, "Identity"),
        (1, "BT.709"),
        (4, "FCC 73.682"),
        (5, "BT.470 System B/G"),
        (6, "BT.601"),
        (7, "SMPTE 240M"),
        (8, "YCgCo"),
        (9, "BT.2020 non-constant"),
        (10, "BT.2020 constant"),
        (11, "Y'D'zD'x"),
        (12, "Chromaticity-derived non-constant"),
        (13, "Chromaticity-derived constant"),
        (14, "ICtCp"),
        (2, ""),
        (255, ""),
    ];
    for (code, name) in cases {
        assert_eq!(matrix_coefficients(code), name, "matrix {code}");
    }
}

#[test]
fn default_sps_desc_has_no_hdr_label_without_mastering() {
    // The HDR gate needs a present mastering display; without the SEI the label
    // is absent but the chroma / bit-depth / colour fragments still appear.
    assert_eq!(
        sps_desc(&SpsConfig::default()),
        "Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits / Limited Range / BT.2020 / PQ / \
         BT.2020 non-constant"
    );
}

#[test]
fn profile_idc_variants_map_to_their_names() {
    let profile = |idc: u64| {
        let cfg = SpsConfig {
            profile_idc: idc,
            ..SpsConfig::default()
        };
        sps_stream(&cfg).encoding_profile
    };
    assert_eq!(profile(1).as_deref(), Some("Main @ Level 5.1 @ High"));
    assert_eq!(profile(2).as_deref(), Some("Main 10 @ Level 5.1 @ High"));
    assert_eq!(profile(3).as_deref(), Some("Main Still @ Level 5.1 @ High"));
    // profile_idc > 0 but unrecognized → empty name, the level still appends.
    assert_eq!(profile(5).as_deref(), Some(" @ Level 5.1 @ High"));
    // profile_idc 0 → the name switch is skipped entirely.
    assert_eq!(profile(0).as_deref(), Some(" @ Level 5.1 @ High"));
}

/// Parses one `profile_tier_level` from a hand-built buffer: byte 0 carries
/// `profile_space` 0 / `tier_flag` 0 / the 5-bit `profile_idc`, then the 32-bit
/// `compatibility_flags` word, then 48 reserved bits (4 + 44) and the 8-bit
/// `level_idc`. Raw bytes (no NAL emulation wrapping) keep the cursor clean so
/// the parse is exercised end-to-end without `0x03` skips.
fn parse_profile_tier_level(profile_idc: u8, flags: u32, level_idc: u8) -> (u16, u16) {
    let mut bytes = vec![profile_idc & 0x1F];
    bytes.extend_from_slice(&flags.to_be_bytes());
    bytes.extend_from_slice(&[0_u8; 6]); // 4 + 44 reserved bits
    bytes.push(level_idc);
    bytes.push(0x80); // trailing content so the cursor never reaches EOF
    let (_, profile) = read_profile_tier_level(&mut buf(&bytes), 0);
    (profile.profile_idc, profile.level_idc)
}

#[test]
fn profile_idc_zero_recovers_from_the_compatibility_flags() {
    // FFmpeg recovers general_profile_idc from the lowest set compatibility bit
    // (index 1..32) when the coded profile_idc is 0 (hevc/ps.c:285-290). Flag i
    // sits at bit (31 - i) of the 32-bit word; level_idc 153 confirms the
    // recovery consumes exactly the 32-bit field (the cursor stays aligned).
    let recover = |flags: u32| parse_profile_tier_level(0, flags, 153);
    // compatibility_flag[2] (bit 29) set → profile_idc 2, level intact.
    assert_eq!(recover(0x2000_0000), (2, 153));
    // compatibility_flag[1] (bit 30) set → profile_idc 1.
    assert_eq!(recover(0x4000_0000), (1, 153));
    // The lowest set index wins: flags 1 and 2 both set → index 1.
    assert_eq!(recover(0x6000_0000), (1, 153));
    // compatibility_flag[31] (bit 0) — the only set bit — recovers index 31.
    assert_eq!(recover(0x0000_0001), (31, 153));
    // Only the index-0 flag (bit 31) set → recovery is a no-op; profile_idc
    // stays 0 (it never becomes 32 — pins the loop's upper bound).
    assert_eq!(recover(0x8000_0000), (0, 153));
    // The index-0 flag does not hide a later one.
    assert_eq!(recover(0xA000_0000), (2, 153));
    // No compatibility flags → profile_idc stays 0.
    assert_eq!(recover(0x0000_0000), (0, 153));
    // A coded non-zero profile is never overwritten: coded 2 with the index-1
    // flag set stays 2 (recovery only triggers at profile_idc 0).
    assert_eq!(parse_profile_tier_level(2, 0x4000_0000, 153), (2, 153));
}

#[test]
fn level_and_tier_variants() {
    let profile = |level: u64, tier: bool| {
        let cfg = SpsConfig {
            level_idc: level,
            tier_flag: tier,
            ..SpsConfig::default()
        };
        sps_stream(&cfg).encoding_profile
    };
    // dec == 0 → integer level; Main tier.
    assert_eq!(
        profile(90, false).as_deref(),
        Some("Main 10 @ Level 3 @ Main")
    );
    // dec >= 1 → one fractional digit.
    assert_eq!(
        profile(93, true).as_deref(),
        Some("Main 10 @ Level 3.1 @ High")
    );
    // level_idc 0 → no level suffix at all.
    assert_eq!(profile(0, true).as_deref(), Some("Main 10"));
}

#[test]
fn profile_space_nonzero_skips_the_profile_but_still_initializes() {
    let cfg = SpsConfig {
        profile_space: 1,
        ..SpsConfig::default()
    };
    let s = sps_stream(&cfg);
    assert!(s.encoding_profile.is_none());
    assert!(s.base.is_initialized); // SeqParameterSets non-empty
}

#[test]
fn sps_early_returns_register_no_parameter_set() {
    let none = |cfg: SpsConfig| {
        let s = sps_stream(&cfg);
        assert!(s.encoding_profile.is_none(), "expected no profile");
        assert!(!s.base.is_initialized, "expected uninitialized");
    };
    none(SpsConfig {
        vps_id: 1,
        ..SpsConfig::default()
    }); // video_parameter_set_id mismatch
    none(SpsConfig {
        chroma_format_idc: 4,
        ..SpsConfig::default()
    }); // chroma >= 4
    none(SpsConfig {
        bit_depth_luma_minus8: 7,
        ..SpsConfig::default()
    }); // luma > 6
    none(SpsConfig {
        bit_depth_chroma_minus8: 7,
        ..SpsConfig::default()
    }); // chroma depth > 6
    none(SpsConfig {
        log2_max_poc_minus4: 13,
        ..SpsConfig::default()
    }); // log2 > 12
    none(SpsConfig {
        sps_id: 64,
        ..SpsConfig::default()
    }); // id past the spec range (dropped)
}

#[test]
fn chroma_format_strings_and_bit_depth() {
    let chroma = |idc: u32, sep: bool| {
        let cfg = SpsConfig {
            chroma_format_idc: idc,
            separate_colour_plane: sep,
            ..SpsConfig::default()
        };
        sps_desc(&cfg)
    };
    assert!(chroma(2, false).contains(" / 4:2:2 / "), "4:2:2");
    assert!(chroma(3, false).contains(" / 4:4:4 / "), "4:4:4");
    assert!(
        chroma(3, true).contains(" / 4:4:4 / "),
        "4:4:4 separate plane"
    );
    // chroma_format_idc 0 → no chroma string (but the bit-depth one remains).
    let mono = chroma(0, false);
    assert!(!mono.contains("4:2:0"), "no chroma label");
    assert!(mono.contains(" 10 bits "), "bit depth still shown");
}

#[test]
fn bit_depth_mismatch_omits_the_bits_fragment() {
    let cfg = SpsConfig {
        bit_depth_chroma_minus8: 0,
        ..SpsConfig::default()
    };
    let desc = sps_desc(&cfg);
    assert!(
        !desc.contains("bits"),
        "luma != chroma depth → no bits fragment: {desc}"
    );
}

/// The `desc` the default HDR SPS yields with no SEI present.
const DEFAULT_DESC: &str = "Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits / Limited Range / \
                            BT.2020 / PQ / BT.2020 non-constant";

#[test]
fn optional_sps_blocks_preserve_the_colour_position() {
    // Each optional block only advances the cursor; the colour description that
    // follows must still decode identically (proving correct bit positioning).
    let same = |cfg: SpsConfig| assert_eq!(sps_desc(&cfg), DEFAULT_DESC);
    same(SpsConfig {
        conformance_window: true,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        scaling_list_enabled: true,
        scaling_list_present: true,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        scaling_list_enabled: true,
        scaling_list_present: true,
        scaling_list_pred_mode: true,
        ..SpsConfig::default()
    });
    // scaling_list_enabled but not present → the inner block is skipped.
    same(SpsConfig {
        scaling_list_enabled: true,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        pcm_enabled: true,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        short_term_ref_pic_sets: 2,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        inter_pred_rps: true,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        long_term_present: true,
        num_long_term: 2,
        ..SpsConfig::default()
    });
    same(SpsConfig {
        sub_layer_ordering_present: false,
        ..SpsConfig::default()
    });
}

#[test]
fn sub_layers_in_profile_tier_level_preserve_position() {
    // max_sub_layers_minus1 > 0 exercises the sub-layer present-flag loop, the
    // reserved_zero_2bits[i] block — (8 - max_sub_layers_minus1) two-bit fields,
    // per H.265 §7.3.3 / FFmpeg ps.c:360-362, NOT a single field — and the
    // per-sub-layer profile/level skips. Each `n` consumes a different reserved
    // count (14, 12, 2 bits for n = 1, 2, 7), so the colour description landing
    // on its BT.2020 PQ values pins that exact count: an under- or over-skip in
    // the reader (or writer) misaligns it and the desc changes.
    let with_sub_layers = |n: u16, flags: Vec<(bool, bool)>| {
        let cfg = SpsConfig {
            max_sub_layers_minus1: n,
            sub_layer_flags: flags,
            ..SpsConfig::default()
        };
        assert_eq!(sps_desc(&cfg), DEFAULT_DESC);
    };
    with_sub_layers(1, vec![(true, true)]); // profile + level data present
    with_sub_layers(1, vec![(false, false)]); // neither present
    with_sub_layers(2, vec![(true, false), (false, true)]); // two sub-layers
    with_sub_layers(7, vec![(false, false); 7]); // max sub-layers → minimal reserved (2 bits)
}

#[test]
fn vui_variants_preserve_the_colour_position() {
    // Aspect-ratio / overscan presence shifts the colour description; it must
    // still decode to the same BT.2020 PQ values.
    let vui = |v: VuiConfig| {
        let cfg = SpsConfig {
            vui: v,
            ..SpsConfig::default()
        };
        assert_eq!(sps_desc(&cfg), DEFAULT_DESC);
    };
    vui(VuiConfig {
        aspect_ratio_present: true,
        aspect_ratio_idc: 1,
        ..VuiConfig::default()
    });
    vui(VuiConfig {
        aspect_ratio_present: true,
        aspect_ratio_idc: 0xFF,
        ..VuiConfig::default()
    });
    vui(VuiConfig {
        overscan_present: true,
        ..VuiConfig::default()
    });
}

#[test]
fn vui_full_range_and_missing_colour_description() {
    // video_full_range_flag = 1 → "Full Range".
    let full = SpsConfig {
        vui: VuiConfig {
            full_range: 1,
            ..VuiConfig::default()
        },
        ..SpsConfig::default()
    };
    assert!(sps_desc(&full).contains(" / Full Range / "), "full range");

    // colour_description_present = 0 → range only, no primaries/transfer/matrix.
    let no_colour = SpsConfig {
        vui: VuiConfig {
            colour_description_present: false,
            ..VuiConfig::default()
        },
        ..SpsConfig::default()
    };
    assert_eq!(
        sps_desc(&no_colour),
        "Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits / Limited Range"
    );

    // video_signal_type_present = 0 → no range and no colour fragments at all.
    let no_signal = SpsConfig {
        vui: VuiConfig {
            video_signal_type_present: false,
            ..VuiConfig::default()
        },
        ..SpsConfig::default()
    };
    assert_eq!(
        sps_desc(&no_signal),
        "Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits"
    );
}

#[test]
fn no_vui_present_still_initializes() {
    // vui_parameters_present_flag = 0 → VUI defaults (unspecified colour), so no
    // range/colour fragments, but the SPS still registers.
    let cfg = SpsConfig {
        vui_present: false,
        ..SpsConfig::default()
    };
    assert_eq!(
        sps_desc(&cfg),
        "Main 10 @ Level 5.1 @ High / 4:2:0 / 10 bits"
    );
}

#[test]
fn pic_parameter_set_id_ranges_are_validated() {
    // pps_pic_parameter_set_id >= 64, pps_seq_parameter_set_id >= 16, and an
    // unregistered seq id each abort registration → the later slice finds no PPS.
    let unit = |pps_id: u32, seq_id: u32| {
        let nals = vec![
            vps(0),
            sps(&SpsConfig::default()),
            pps(pps_id, seq_id, false, 0),
            slice(19, 0, 2),
        ];
        run(4113, &nals).1
    };
    assert_eq!(unit(64, 0), None); // pps id out of range
    assert_eq!(unit(0, 16), None); // seq id out of range
    assert_eq!(unit(0, 5), None); // seq id not registered
    assert_eq!(unit(0, 1), None); // seq id == seq count (the `< len` boundary)
}

#[test]
fn bit_depth_and_log2_at_their_maxima_still_register() {
    // bit_depth_luma/chroma_minus8 = 6 (→ "14 bits") and log2 = 12 are the
    // inclusive upper bounds; `>=` in any guard would reject them.
    let cfg = SpsConfig {
        bit_depth_luma_minus8: 6,
        bit_depth_chroma_minus8: 6,
        log2_max_poc_minus4: 12,
        ..SpsConfig::default()
    };
    let desc = sps_desc(&cfg);
    assert!(desc.contains(" / 14 bits"), "{desc}");
}

#[test]
fn a_malformed_sps_ref_pic_set_count_terminates_quickly() {
    // Found by a fuzzer: the set count decodes as 684_043 and the picture counts
    // are as wild. Completing is the assertion.
    let unit: &[u8] = &[
        0, 0, 1, 64, 1, 8, 0, 0, 0, 1, 66, 1, 0, 34, 0, 0, 3, 0, 0, 3, 0, 0, 3, 1, 0, 0, 0, 0, 0,
        0, 1, 127, 240, 137, 248, 183, 127, 174, 0, 0, 0, 1, 68, 1, 193, 0, 0, 0, 1, 78, 1, 137,
        24, 51, 194, 134, 196, 29, 76, 11, 126, 132, 208, 62, 128, 61, 19, 64, 66, 0, 152, 150,
        128, 0, 0, 3, 0, 1, 144, 4, 4, 9, 1, 55, 128, 0, 0, 1, 38, 1, 174, 0,
    ];
    let mut s = TsVideoStream::default();
    s.base.stream_type = TsStreamType::HevcVideo;
    let mut b = buf(unit);
    let mut tag = None;
    scan(&mut s, &mut b, &mut tag);
    // No panic, no hang. (The bit cursor never runs the ref-pic loops billions
    // of times — it stops at end-of-content.)
}

#[test]
fn a_malformed_sps_outer_ref_pic_set_count_terminates() {
    // `num_short_term_ref_pic_sets` is about 2^31, with no sets.
    let cfg = SpsConfig {
        malformed_rps: Some(MalformedRps::OuterCount),
        ..SpsConfig::default()
    };
    let (stream, _) = run(0, &[vps(0), sps(&cfg), slice(19, 0, 2)]);
    assert_eq!(stream.base.stream_type, TsStreamType::HevcVideo); // completed: no hang, no panic
}

#[test]
fn a_malformed_sps_inner_pic_counts_terminate() {
    // One set with about 2^31 negative and positive pictures, and no entries.
    let cfg = SpsConfig {
        malformed_rps: Some(MalformedRps::InnerPicCounts),
        ..SpsConfig::default()
    };
    let (stream, _) = run(0, &[vps(0), sps(&cfg), slice(19, 0, 2)]);
    assert_eq!(stream.base.stream_type, TsStreamType::HevcVideo); // completed: no hang, no panic
}

#[test]
fn a_malformed_sps_long_term_count_terminates() {
    // `num_long_term_ref_pics_sps` is about 2^31, with no entries.
    let cfg = SpsConfig {
        malformed_rps: Some(MalformedRps::LongTermCount),
        ..SpsConfig::default()
    };
    let (stream, _) = run(0, &[vps(0), sps(&cfg), slice(19, 0, 2)]);
    assert_eq!(stream.base.stream_type, TsStreamType::HevcVideo); // completed: no hang, no panic
}
