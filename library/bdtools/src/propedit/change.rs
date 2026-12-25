//! Changes one property of the Info element or of a TrackEntry.

use super::Change;
use super::properties::Property;
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::{self, LanguageRules, Tables};
use crate::matroska::schema::{self, DefaultValue, ElementId, ids};

/// Applies a change to `root`, the Info element or TrackEntry that has the property.
pub(super) fn apply(
    root: &mut Element,
    property: &Property,
    change: &Change,
    rules: LanguageRules,
    langs: &Tables,
) -> Result<(), Error> {
    let masters = &property.path[..property.path.len() - 1];
    match change {
        Change::Set { value, .. } => {
            for element in elements(property, value, rules, langs)? {
                replace(master(root, masters), element);
            }
        }
        Change::Add { value, .. } => {
            for element in elements(property, value, rules, langs)? {
                let master = master(root, masters);
                let multiple = schema::def(element.id).is_some_and(|def| def.multiple);
                if !multiple && master.find(element.id).is_some() {
                    return Err(Error::Invalid(format!(
                        "'{}' exists already and cannot be there twice",
                        property.name
                    )));
                }
                master.children_mut().push(element);
            }
        }
        Change::Delete { .. } => {
            let required = schema::def(property.id())
                .is_some_and(|def| def.mandatory && def.default == DefaultValue::None);
            if required {
                return Err(Error::Invalid(format!(
                    "'{}' is required and cannot be deleted",
                    property.name
                )));
            }
            delete(root, masters, property.id());
            if property.id() == ids::LANGUAGE && rules.write_ietf {
                delete(root, masters, ids::LANGUAGE_BCP47);
            }
        }
    }
    Ok(())
}

/// The elements that hold a value: one, or two for a language.
fn elements(
    property: &Property,
    value: &str,
    rules: LanguageRules,
    langs: &Tables,
) -> Result<Vec<Element>, Error> {
    let id = property.id();
    if id != ids::LANGUAGE && id != ids::LANGUAGE_BCP47 {
        return Ok(vec![property.parse(value)?]);
    }
    let language = lang::parse(value, langs, rules.normalize)?;
    let ietf = Element::text(ids::LANGUAGE_BCP47, language.ietf);
    if id == ids::LANGUAGE_BCP47 {
        return Ok(vec![ietf]);
    }
    let mut elements = vec![Element::text(ids::LANGUAGE, language.iso639_2)];
    if rules.write_ietf {
        elements.push(ietf);
    }
    Ok(elements)
}

/// The master at the end of a path. Masters that do not exist are created.
fn master<'a>(root: &'a mut Element, path: &[ElementId]) -> &'a mut Element {
    let mut current = root;
    for &id in path {
        let children = current.children_mut();
        let index = children
            .iter()
            .position(|child| child.id == id)
            .unwrap_or_else(|| {
                children.push(Element::master(id, Vec::new()));
                children.len() - 1
            });
        current = &mut children[index];
    }
    current
}

/// Puts `element` in the place of the first child with its ID and removes the others.
fn replace(master: &mut Element, element: Element) {
    let id = element.id;
    master.set(element);
    let mut first = true;
    master
        .children_mut()
        .retain(|child| child.id != id || std::mem::take(&mut first));
}

/// Removes the elements `id` below a path, and the masters on the path that this leaves empty.
fn delete(root: &mut Element, path: &[ElementId], id: ElementId) {
    let Some((&next, rest)) = path.split_first() else {
        root.remove_all(id);
        return;
    };
    root.children_mut().retain_mut(|child| {
        if child.id != next || child.children().is_empty() {
            return true;
        }
        delete(child, rest, id);
        !child.children().is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Normalize;
    use crate::matroska::track::TrackKind;
    use crate::propedit::properties::{Target, ValueType, all, find_track};

    fn change(
        root: &mut Element,
        kind: TrackKind,
        change: &Change,
        rules: LanguageRules,
    ) -> Result<(), Error> {
        let property = find_track(change.name(), Some(kind))?;
        apply(root, &property, change, rules, &Tables::builtin())
    }

    fn set(name: &str, value: &str) -> Change {
        Change::Set {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    fn add(name: &str, value: &str) -> Change {
        Change::Add {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    fn delete(name: &str) -> Change {
        Change::Delete {
            name: name.to_owned(),
        }
    }

    fn entry(children: Vec<Element>) -> Element {
        Element::master(ids::TRACK_ENTRY, children)
    }

    /// The child at the end of a path, where every step is the only one of its kind.
    fn at_path<'a>(root: &'a Element, path: &[ElementId]) -> Option<&'a Element> {
        path.iter().try_fold(root, |element, &id| {
            assert!(element.find_all(id).count() <= 1);
            element.find(id)
        })
    }

    #[test]
    fn every_property_can_be_added_set_and_deleted() {
        let langs = Tables::builtin();
        let rules = LanguageRules::default();
        for property in all() {
            let (first, second) = match property.value_type() {
                ValueType::Bool => ("1", "no"),
                ValueType::Uint | ValueType::Int => ("1", "2"),
                ValueType::Float => ("0.5", "2"),
                ValueType::Text if property.name.starts_with("language") => ("en", "ja"),
                ValueType::Text => ("a", "b"),
                ValueType::Date => ("2001-01-01T00:00:00Z", "2001-01-01T00:00:01Z"),
                ValueType::Uid | ValueType::Binary => (
                    "00112233445566778899aabbccddeeff",
                    "10112233445566778899aabbccddeeff",
                ),
            };
            let mut root = match property.target {
                Target::Info => Element::master(ids::INFO, vec![]),
                _ => entry(vec![]),
            };
            let mut run =
                |change| apply(&mut root, &property, &change, rules, &langs).map(|()| root.clone());
            let value =
                |root: &Element| at_path(root, property.path).map(|leaf| leaf.value.clone());
            let added = value(&run(add(property.name, first)).unwrap());
            assert!(added.is_some(), "{property:?}");
            assert!(run(add(property.name, first)).is_err(), "{property:?}");
            let replaced = value(&run(set(property.name, second)).unwrap());
            assert!(replaced.is_some() && replaced != added, "{property:?}");

            let def = schema::def(property.id()).unwrap();
            let required = def.mandatory && def.default == DefaultValue::None;
            match run(delete(property.name)) {
                Ok(root) => {
                    assert!(!required, "{property:?}");
                    assert!(root.children().is_empty(), "{property:?}: {root:?}");
                }
                Err(_) => assert!(required, "{property:?}"),
            }
        }
    }

    #[test]
    fn set_leaves_one_of_several_occurrences() {
        let mut root = entry(vec![
            Element::text(ids::NAME, "a"),
            Element::uint(ids::TRACK_NUMBER, 1),
            Element::text(ids::NAME, "b"),
        ]);
        change(
            &mut root,
            TrackKind::Audio,
            &set("name", "c"),
            LanguageRules::default(),
        )
        .unwrap();
        assert_eq!(
            root,
            entry(vec![
                Element::text(ids::NAME, "c"),
                Element::uint(ids::TRACK_NUMBER, 1)
            ])
        );
    }

    #[test]
    fn only_masters_that_become_empty_are_removed() {
        let range = Element::uint(ids::RANGE, 1);
        let max_cll = Element::uint(ids::MAX_CLL, 1000);
        let mastering = Element::master(
            ids::MASTERING_METADATA,
            vec![Element::float(ids::LUMINANCE_MAX, 1000.0)],
        );
        let colour = Element::master(ids::COLOUR, vec![range, max_cll, mastering]);
        let width = Element::uint(ids::PIXEL_WIDTH, 10);
        let mut root = entry(vec![Element::master(
            ids::VIDEO,
            vec![width.clone(), colour],
        )]);
        let mut run = |name| {
            let change = delete(name);
            self::change(
                &mut root,
                TrackKind::Video,
                &change,
                LanguageRules::default(),
            )
            .unwrap();
            root.clone()
        };
        let colour = |root: &Element| at_path(root, &[ids::VIDEO, ids::COLOUR]).cloned();
        let after = run("max-luminance");
        assert_eq!(colour(&after).unwrap().children().len(), 2);
        run("color-range");
        // Deleting what is not there changes nothing.
        assert!(colour(&run("projection-type")).is_some());
        let after = run("max-content-light");
        assert_eq!(after, entry(vec![Element::master(ids::VIDEO, vec![width])]));
    }

    fn languages(root: &Element) -> (Option<&str>, Option<&str>) {
        (
            root.text_of(ids::LANGUAGE),
            root.text_of(ids::LANGUAGE_BCP47),
        )
    }

    #[test]
    fn a_language_is_kept_in_two_elements() {
        let rules = LanguageRules::default();
        let legacy_only = LanguageRules {
            write_ietf: false,
            ..rules
        };
        let mut root = entry(vec![]);
        let mut run = |change, rules| {
            self::change(&mut root, TrackKind::Subtitle, &change, rules).unwrap();
            root.clone()
        };
        let after = run(set("language", "zh-tw"), rules);
        assert_eq!(languages(&after), (Some("chi"), Some("zh-TW")));
        let after = run(set("language-ietf", "de"), rules);
        assert_eq!(languages(&after), (Some("chi"), Some("de")));
        let after = run(set("language", "fre"), legacy_only);
        assert_eq!(languages(&after), (Some("fre"), Some("de")));
        let after = run(delete("language"), legacy_only);
        assert_eq!(languages(&after), (None, Some("de")));
        run(set("language", "ja"), rules);
        let after = run(delete("language-ietf"), rules);
        assert_eq!(languages(&after), (Some("jpn"), None));
        run(set("language", "ja"), rules);
        let after = run(delete("language"), rules);
        assert_eq!(languages(&after), (None, None));

        let extlang = LanguageRules {
            normalize: Normalize::Extlang,
            ..rules
        };
        let after = run(set("language-ietf", "yue"), extlang);
        assert_eq!(languages(&after), (None, Some("zh-yue")));
        let invalid = set("language", "not a language");
        assert!(change(&mut root, TrackKind::Subtitle, &invalid, rules).is_err());
    }
}
