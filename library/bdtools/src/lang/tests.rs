use super::*;

fn check(mode: Normalize, cases: &[(&str, &str, &str)]) {
    let tables = Tables::builtin();
    for &(input, ietf, iso639_2) in cases {
        let language = parse(input, &tables, mode).unwrap();
        assert_eq!(
            (language.ietf.as_str(), language.iso639_2.as_str()),
            (ietf, iso639_2),
            "{input}"
        );
    }
}

#[test]
fn canonical_tags_use_preferred_values() {
    check(
        Normalize::Canonical,
        &[
            // ISO 639 codes
            ("ger", "de", "ger"),
            ("deu", "de", "ger"),
            ("de", "de", "ger"),
            ("GSW", "gsw", "gsw"),
            ("und", "und", "und"),
            ("qad", "qad", "qad"),
            // casing
            ("PT-br", "pt-BR", "por"),
            ("sr-cyrl-rs", "sr-Cyrl-RS", "srp"),
            ("es-419", "es-419", "spa"),
            // a longer tag with an ISO 639-2 code
            ("jpn-JP", "ja-JP", "jpn"),
            ("chi-Hant", "zh-Hant", "chi"),
            // Preferred-Value of a language, region, variant and whole tag
            ("iw", "he", "heb"),
            ("fr-FX", "fr-FR", "fre"),
            ("ja-Latn-heploc", "ja-Latn-alalc97", "jpn"),
            ("i-klingon", "tlh", "tlh"),
            ("sgn-BR", "bzs", "und"),
            // extended languages
            ("zh-yue", "yue", "und"),
            ("zh-yue-jyutping", "yue-jyutping", "und"),
            ("zh-cmn-Hans", "cmn-Hans", "und"),
            ("ar-aao", "aao", "und"),
            // kept as they are
            ("yue", "yue", "und"),
            ("i-default", "i-default", "und"),
            ("x-custom", "x-custom", "und"),
            ("en-a-bbb-x-foo", "en-a-bbb-x-foo", "eng"),
            ("de-Qaaa-QM", "de-Qaaa-QM", "ger"),
        ],
    );
}

#[test]
fn extlang_tags_get_their_prefix() {
    check(
        Normalize::Extlang,
        &[
            ("yue", "zh-yue", "chi"),
            ("zh-yue-jyutping", "zh-yue-jyutping", "chi"),
            ("sgn-US", "sgn-ase", "sgn"),
            ("fr-FX", "fr-FR", "fre"),
        ],
    );
}

#[test]
fn unnormalized_tags_stay_as_they_are() {
    check(
        Normalize::Off,
        &[
            ("zh-yue", "zh-yue", "chi"),
            ("yue", "yue", "und"),
            ("iw", "iw", "und"),
            ("fr-fx", "fr-fx", "fre"),
            // not BCP 47 subtags
            ("ger", "de", "ger"),
            ("jpn-JP", "ja-JP", "jpn"),
        ],
    );
}

#[test]
fn malformed_and_unregistered_tags_are_rejected() {
    let tables = Tables::builtin();
    let cases = [
        "",
        "e",
        "xx",
        "qaaa",
        "german",
        "en_US",
        "en-",
        "en-yue",
        "zh-xyz",
        "zh-yue-cmn",
        "de-Abcd",
        "de-XX-",
        "de-QA-foobar",
        "de-AB",
        "de-1901-1901",
        "en-a-bbb-a-ccc",
        "i-nothing",
    ];
    for input in cases {
        for mode in [Normalize::Canonical, Normalize::Extlang, Normalize::Off] {
            assert!(parse(input, &tables, mode).is_err(), "{input}");
        }
    }
}

#[test]
fn every_iso_639_2_code_is_accepted() {
    let tables = Tables::builtin();
    assert_eq!(tables.iso639.entries().len(), 487);
    for entry in tables.iso639.entries() {
        if entry.alpha3_b == "qaa-qtz" {
            continue;
        }
        let codes = [Some(entry.alpha3_b), entry.alpha3_t, entry.alpha2];
        for code in codes.into_iter().flatten() {
            let language = parse(code, &tables, Normalize::Canonical).unwrap();
            let expected = entry.alpha2.unwrap_or(entry.alpha3_b);
            assert_eq!(language.ietf, expected, "{code}");
            assert_eq!(language.iso639_2, entry.alpha3_b, "{code}");
        }
    }
}
