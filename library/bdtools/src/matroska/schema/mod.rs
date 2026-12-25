//! What the Matroska specification says about every element: type, place, defaults.

#[cfg(test)]
mod r#gen;
#[rustfmt::skip] // generated, one element per line
mod table;

use std::fmt;

pub use table::{ELEMENTS, ids};

/// An EBML element ID with its length marker bits, e.g. `0x18538067` for Segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementId(pub u32);

/// The schema name, or the hexadecimal ID when the schema does not know the element.
impl fmt::Display for ElementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match def(*self) {
            Some(def) => f.write_str(def.name),
            None => write!(f, "0x{:X}", self.0),
        }
    }
}

/// How the payload of an element is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Master,
    Uint,
    Int,
    Float,
    Ascii,
    Utf8,
    Date,
    Binary,
}

/// The value a missing or empty element stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DefaultValue {
    None,
    Uint(u64),
    Int(i64),
    Float(f64),
    Text(&'static str),
}

/// One element of the schema.
#[derive(Debug)]
pub struct ElementDef {
    pub id: ElementId,
    pub name: &'static str,
    pub kind: Kind,
    /// Empty for the two root elements (EBML and Segment) and for the global elements (Void and
    /// CRC-32), which are allowed anywhere.
    pub parents: &'static [ElementId],
    /// The element may also contain itself.
    pub recursive: bool,
    pub mandatory: bool,
    /// The element may occur more than once in its parent.
    pub multiple: bool,
    pub default: DefaultValue,
    /// The first Matroska version with the element; 0 for elements that were withdrawn.
    pub min_version: u8,
    /// The element is part of WebM.
    pub webm: bool,
}

impl ElementDef {
    /// Whether the element is allowed anywhere.
    pub fn is_global(&self) -> bool {
        self.parents.is_empty() && self.kind != Kind::Master
    }

    /// Whether the element is allowed only at the top of a file.
    pub fn is_root(&self) -> bool {
        self.parents.is_empty() && self.kind == Kind::Master
    }

    /// Whether the element may be a direct child of `parent`.
    pub fn is_child_of(&self, parent: ElementId) -> bool {
        self.is_global() || self.parents.contains(&parent) || (self.recursive && self.id == parent)
    }
}

/// The elements that enclose `id`, outermost first; empty when the schema does not know `id`.
pub(crate) fn ancestors(id: ElementId) -> Vec<ElementId> {
    let mut chain = Vec::new();
    let mut current = id;
    while let Some(&parent) = def(current).and_then(|def| def.parents.first()) {
        chain.push(parent);
        current = parent;
    }
    chain.reverse();
    chain
}

/// Whether an element `id` ends the innermost element of `path` when that one has an unknown
/// size. `path` lists the open elements, outermost first. An element the schema does not know
/// never ends another one.
pub(crate) fn ends_unknown_size(id: ElementId, path: &[ElementId]) -> bool {
    let (Some(def), Some((&current, enclosing))) = (def(id), path.split_last()) else {
        return false;
    };
    !def.is_child_of(current)
        && (def.is_root() || enclosing.iter().any(|&parent| def.is_child_of(parent)))
}

/// The schema entry of `id`.
pub fn def(id: ElementId) -> Option<&'static ElementDef> {
    let index = ELEMENTS.binary_search_by_key(&id, |def| def.id).ok()?;
    Some(&ELEMENTS[index])
}

/// The schema entry of the element called `name` in the specification.
pub fn by_name(name: &str) -> Option<&'static ElementDef> {
    ELEMENTS.iter().find(|def| def.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookups_find_every_element() {
        for element in ELEMENTS {
            assert_eq!(def(element.id).unwrap().name, element.name);
            assert_eq!(by_name(element.name).unwrap().id, element.id);
        }
        assert!(def(ElementId(0x4DBC)).is_none());
        assert!(by_name("Nonsense").is_none());
    }

    #[test]
    fn nesting_follows_the_specification() {
        let allowed = |id, parent| def(id).unwrap().is_child_of(parent);
        assert!(allowed(ids::CHAPTER_ATOM, ids::EDITION_ENTRY));
        assert!(allowed(ids::CHAPTER_ATOM, ids::CHAPTER_ATOM));
        assert!(allowed(ids::TAG_NAME, ids::SIMPLE_TAG));
        assert!(allowed(ids::VOID, ids::CLUSTER));
        assert!(!allowed(ids::TRACK_ENTRY, ids::TRACK_ENTRY));
        assert!(!allowed(ids::CLUSTER, ids::CLUSTER));
        assert!(!allowed(ids::SEGMENT, ids::SEGMENT));
    }
}
