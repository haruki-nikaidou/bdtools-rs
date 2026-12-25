//! Tags from files, and tags made from what was muxed.

pub mod statistics;
pub mod xml;

use std::path::Path;

use crate::ebml::Element;
use crate::error::Error;
use crate::lang::{Language, LanguageRules, Tables, complete_languages};
use crate::matroska::schema::ids;
use crate::matroska::tags::simple_tags;
use crate::text;

/// The TargetTypeValue of an album, a film or an episode.
const TARGET_ALBUM: u64 = 50;

/// Reads a tag file into a Tags element.
pub fn load(path: &Path, rules: LanguageRules, langs: &Tables) -> Result<Element, Error> {
    let bytes = text::read_file(path)?;
    let mut tags = xml::read(&text::decode(&bytes, None)?, path)?;
    complete(&mut tags, rules, langs)?;
    Ok(tags)
}

/// Checks the Tag elements of `tags` and adds what a user may leave out: targets and languages.
pub fn complete(tags: &mut Element, rules: LanguageRules, langs: &Tables) -> Result<(), Error> {
    for tag in tags.children_mut() {
        if tag.id == ids::TAG {
            complete_tag(tag, rules, langs)?;
        }
    }
    Ok(())
}

/// Like [`complete`], for a single Tag element.
pub fn complete_tag(tag: &mut Element, rules: LanguageRules, langs: &Tables) -> Result<(), Error> {
    if tag.find(ids::SIMPLE_TAG).is_none() {
        return Err(Error::Invalid("a tag has no simple tag".to_owned()));
    }
    if tag.find(ids::TARGETS).is_none() {
        let value = Element::uint(ids::TARGET_TYPE_VALUE, TARGET_ALBUM);
        let targets = Element::master(ids::TARGETS, vec![value]);
        tag.children_mut().insert(0, targets);
    }
    let undetermined = Language {
        ietf: "und".to_owned(),
        iso639_2: "und".to_owned(),
    };
    complete_simple_tags(tag, &undetermined, rules, langs)
}

fn complete_simple_tags(
    parent: &mut Element,
    default: &Language,
    rules: LanguageRules,
    langs: &Tables,
) -> Result<(), Error> {
    for tag in parent.children_mut() {
        if tag.id != ids::SIMPLE_TAG {
            continue;
        }
        let Some(name) = tag.text_of(ids::TAG_NAME) else {
            return Err(Error::Invalid("a simple tag has no name".to_owned()));
        };
        let string = tag.find(ids::TAG_STRING).is_some();
        let binary = tag.find(ids::TAG_BINARY).is_some();
        if string && binary {
            return Err(Error::Invalid(format!(
                "the tag '{name}' has both a string and a binary value"
            )));
        }
        if !string && !binary && simple_tags(tag).next().is_none() {
            return Err(Error::Invalid(format!("the tag '{name}' has no value")));
        }
        complete_languages(
            tag,
            ids::TAG_LANGUAGE,
            ids::TAG_LANGUAGE_BCP47,
            default,
            rules,
            langs,
        )?;
        complete_simple_tags(tag, default, rules, langs)?;
    }
    Ok(())
}

/// Makes a Tag belong to the track with the given UID instead of any other.
pub(crate) fn assign_to_track(tag: &mut Element, uid: u64) {
    let children = tag.children_mut();
    let index = children
        .iter()
        .position(|child| child.id == ids::TARGETS)
        .unwrap_or_else(|| {
            children.insert(0, Element::master(ids::TARGETS, Vec::new()));
            0
        });
    let targets = &mut children[index];
    targets.remove_all(ids::TAG_TRACK_UID);
    targets
        .children_mut()
        .push(Element::uint(ids::TAG_TRACK_UID, uid));
}

/// A SimpleTag with a string value.
pub(crate) fn simple_tag(name: &str, value: impl Into<String>) -> Element {
    Element::master(
        ids::SIMPLE_TAG,
        vec![
            Element::text(ids::TAG_NAME, name),
            Element::text(ids::TAG_STRING, value),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(simple_tags: Vec<Element>) -> Result<Element, Error> {
        let mut tags = Element::master(ids::TAGS, vec![Element::master(ids::TAG, simple_tags)]);
        complete(&mut tags, LanguageRules::default(), &Tables::builtin())?;
        Ok(tags)
    }

    fn with_children(name: &str, mut children: Vec<Element>) -> Element {
        children.insert(0, Element::text(ids::TAG_NAME, name));
        Element::master(ids::SIMPLE_TAG, children)
    }

    #[test]
    fn targets_and_languages_are_added_at_every_level() {
        let nested = with_children("ALBUM", vec![simple_tag("TITLE", "x")]);
        let tags = completed(vec![nested]).unwrap();
        let und = || {
            [
                Element::text(ids::TAG_LANGUAGE, "und"),
                Element::text(ids::TAG_LANGUAGE_BCP47, "und"),
            ]
        };
        let mut title = simple_tag("TITLE", "x");
        title.children_mut().extend(und());
        let mut album = with_children("ALBUM", vec![title]);
        album.children_mut().extend(und());
        let value = Element::uint(ids::TARGET_TYPE_VALUE, 50);
        let targets = Element::master(ids::TARGETS, vec![value]);
        assert_eq!(
            tags.children(),
            [Element::master(ids::TAG, vec![targets, album])]
        );
    }

    #[test]
    fn existing_targets_are_kept() {
        let targets = Element::master(ids::TARGETS, vec![Element::uint(ids::TAG_TRACK_UID, 9)]);
        let tags = completed(vec![simple_tag("A", "b"), targets.clone()]).unwrap();
        let kept: Vec<_> = tags.children()[0].find_all(ids::TARGETS).collect();
        assert_eq!(kept, [&targets]);
    }

    #[test]
    fn incomplete_tags_are_rejected() {
        let string = || Element::text(ids::TAG_STRING, "s");
        let binary = || Element::binary(ids::TAG_BINARY, [1]);
        assert!(completed(vec![]).is_err());
        assert!(completed(vec![Element::master(ids::SIMPLE_TAG, vec![string()])]).is_err());
        assert!(completed(vec![with_children("A", vec![])]).is_err());
        assert!(completed(vec![with_children("A", vec![string(), binary()])]).is_err());
        let nested = with_children("B", vec![]);
        assert!(completed(vec![with_children("A", vec![nested])]).is_err());
        assert!(completed(vec![with_children("A", vec![binary()])]).is_ok());
    }
}
