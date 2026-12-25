//! Keeping the ISO 639-2 and the BCP 47 language elements of a master consistent.

use super::{Language, LanguageRules, Tables, parse};
use crate::ebml::{Element, ElementId, Value};
use crate::error::Error;

/// Brings the languages below `parent` into the form Matroska wants. When only one of the two
/// kinds of elements is there, the other is derived from it; `default` is used when both are
/// missing.
pub(crate) fn complete_languages(
    parent: &mut Element,
    legacy: ElementId,
    ietf: ElementId,
    default: &Language,
    rules: LanguageRules,
    tables: &Tables,
) -> Result<(), Error> {
    let mut from_legacy = Vec::new();
    let mut from_ietf = Vec::new();
    for child in parent.children_mut() {
        let found = if child.id == legacy {
            &mut from_legacy
        } else if child.id == ietf {
            &mut from_ietf
        } else {
            continue;
        };
        let language = parse(child.as_text().unwrap_or_default(), tables, rules.normalize)?;
        let text = if child.id == legacy {
            &language.iso639_2
        } else {
            &language.ietf
        };
        child.value = Value::Text(text.clone());
        found.push(language);
    }
    if from_legacy.is_empty() {
        let mut languages = &from_ietf[..];
        if languages.is_empty() {
            languages = std::slice::from_ref(default);
        }
        let mut codes: Vec<&str> = Vec::new();
        for language in languages {
            // Several tags may share one code: en-US and en-GB.
            if !codes.contains(&language.iso639_2.as_str()) {
                codes.push(&language.iso639_2);
            }
        }
        for code in codes {
            parent.children_mut().push(Element::text(legacy, code));
        }
        if from_ietf.is_empty() {
            from_legacy.push(default.clone());
        }
    }
    if !rules.write_ietf {
        parent.remove_all(ietf);
    } else if from_ietf.is_empty() {
        for language in from_legacy {
            parent
                .children_mut()
                .push(Element::text(ietf, language.ietf));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Normalize;
    use crate::matroska::schema::ids::{
        CHAP_LANGUAGE as LEGACY, CHAP_LANGUAGE_BCP47 as IETF, CHAPTER_DISPLAY,
    };

    fn completed(children: &[(ElementId, &str)], rules: LanguageRules) -> Vec<(ElementId, String)> {
        let children = children
            .iter()
            .map(|&(id, text)| Element::text(id, text))
            .collect();
        let mut display = Element::master(CHAPTER_DISPLAY, children);
        let default = Language {
            ietf: "ja".to_owned(),
            iso639_2: "jpn".to_owned(),
        };
        complete_languages(
            &mut display,
            LEGACY,
            IETF,
            &default,
            rules,
            &Tables::builtin(),
        )
        .unwrap();
        display
            .children()
            .iter()
            .map(|child| (child.id, child.as_text().unwrap().to_owned()))
            .collect()
    }

    fn list(expected: &[(ElementId, &str)]) -> Vec<(ElementId, String)> {
        expected
            .iter()
            .map(|&(id, text)| (id, text.to_owned()))
            .collect()
    }

    #[test]
    fn missing_languages_are_derived_from_the_other_kind() {
        let rules = LanguageRules::default();
        let cases = [
            (&[][..], &[(LEGACY, "jpn"), (IETF, "ja")][..]),
            (&[(LEGACY, "deu")], &[(LEGACY, "ger"), (IETF, "de")]),
            (
                &[(IETF, "en-us"), (IETF, "en-GB")],
                &[(IETF, "en-US"), (IETF, "en-GB"), (LEGACY, "eng")],
            ),
            (
                &[(LEGACY, "eng"), (IETF, "fr")],
                &[(LEGACY, "eng"), (IETF, "fr")],
            ),
        ];
        for (given, expected) in cases {
            assert_eq!(completed(given, rules), list(expected), "{given:?}");
        }
    }

    #[test]
    fn ietf_elements_can_be_disabled() {
        let rules = LanguageRules {
            normalize: Normalize::Canonical,
            write_ietf: false,
        };
        assert_eq!(completed(&[], rules), list(&[(LEGACY, "jpn")]));
        assert_eq!(
            completed(&[(IETF, "sr-Cyrl")], rules),
            list(&[(LEGACY, "srp")])
        );
    }
}
