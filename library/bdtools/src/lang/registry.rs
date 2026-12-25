//! The IANA Language Subtag Registry (RFC 5646, section 3).

use std::collections::HashMap;

/// The kinds of subtags the registry lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubtagKind {
    Language,
    Extlang,
    Script,
    Region,
    Variant,
}

/// What the registry says about one subtag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subtag {
    /// The subtag that replaces this one.
    pub preferred: Option<&'static str>,
    /// The tags this one should follow.
    pub prefixes: Vec<&'static str>,
}

/// A complete tag that was registered before the subtags were.
#[derive(Debug)]
struct WholeTag {
    tag: &'static str,
    /// The tag is not made of registered subtags.
    grandfathered: bool,
    preferred: Option<&'static str>,
}

/// The registry. Subtags are looked up in the casing the registry uses, which is also the casing
/// BCP 47 recommends.
#[derive(Debug)]
pub struct Registry {
    /// The same subtag may be registered under several kinds.
    subtags: HashMap<&'static str, Vec<(SubtagKind, Subtag)>>,
    /// Subtags for private use, as inclusive ranges.
    ranges: Vec<(SubtagKind, &'static str, &'static str)>,
    whole_tags: Vec<WholeTag>,
}

impl Registry {
    /// Reads the registry in its record-jar format.
    pub(super) fn parse(text: &'static str) -> Self {
        let mut registry = Self {
            subtags: HashMap::new(),
            ranges: Vec::new(),
            whole_tags: Vec::new(),
        };
        for record in text.split("%%\n") {
            registry.add(record);
        }
        registry
    }

    fn add(&mut self, record: &'static str) {
        let mut record_type = "";
        let mut name = "";
        let mut subtag = Subtag::default();
        for line in record.lines() {
            // Continued lines have no field name; none of the fields used here is ever continued.
            let Some((field, value)) = line.split_once(": ") else {
                continue;
            };
            match field {
                "Type" => record_type = value,
                "Subtag" | "Tag" => name = value,
                "Preferred-Value" => subtag.preferred = Some(value),
                "Prefix" => subtag.prefixes.push(value),
                _ => {}
            }
        }
        let kind = match record_type {
            "language" => SubtagKind::Language,
            "extlang" => SubtagKind::Extlang,
            "script" => SubtagKind::Script,
            "region" => SubtagKind::Region,
            "variant" => SubtagKind::Variant,
            "grandfathered" | "redundant" => {
                self.whole_tags.push(WholeTag {
                    tag: name,
                    grandfathered: record_type == "grandfathered",
                    preferred: subtag.preferred,
                });
                return;
            }
            // The file date in front of the first record.
            _ => return,
        };
        match name.split_once("..") {
            Some((first, last)) => self.ranges.push((kind, first, last)),
            None => {
                self.subtags.entry(name).or_default().push((kind, subtag));
            }
        }
    }

    /// The record of a subtag; `None` for unregistered ones and for those of private-use ranges.
    pub fn find(&self, kind: SubtagKind, subtag: &str) -> Option<&Subtag> {
        let records = self.subtags.get(subtag)?;
        records
            .iter()
            .find(|(record_kind, _)| *record_kind == kind)
            .map(|(_, record)| record)
    }

    /// Whether the subtag is registered or belongs to a private-use range.
    pub fn contains(&self, kind: SubtagKind, subtag: &str) -> bool {
        self.find(kind, subtag).is_some()
            || self.ranges.iter().any(|&(range_kind, first, last)| {
                range_kind == kind
                    && subtag.len() == first.len()
                    && (first..=last).contains(&subtag)
            })
    }

    /// The subtag that replaces `subtag`, or `subtag` itself.
    pub fn preferred<'a>(&self, kind: SubtagKind, subtag: &'a str) -> &'a str {
        self.find(kind, subtag)
            .and_then(|record| record.preferred)
            .unwrap_or(subtag)
    }

    /// Whether the tag is valid only because it was registered as a whole.
    pub fn is_grandfathered(&self, tag: &str) -> bool {
        self.whole_tag(tag)
            .is_some_and(|record| record.grandfathered)
    }

    /// The tag that replaces a complete tag.
    pub fn preferred_tag(&self, tag: &str) -> Option<&'static str> {
        self.whole_tag(tag)?.preferred
    }

    fn whole_tag(&self, tag: &str) -> Option<&WholeTag> {
        self.whole_tags
            .iter()
            .find(|record| record.tag.eq_ignore_ascii_case(tag))
    }
}
