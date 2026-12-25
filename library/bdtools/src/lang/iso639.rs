//! The ISO 639-2 code list.

use std::collections::HashMap;

/// One language of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The bibliographic code, which Matroska uses.
    pub alpha3_b: &'static str,
    /// The terminology code, where it differs from the bibliographic one.
    pub alpha3_t: Option<&'static str>,
    /// The ISO 639-1 code.
    pub alpha2: Option<&'static str>,
    /// The English name.
    pub name: &'static str,
}

/// The whole list with an index over all codes.
#[derive(Debug)]
pub struct Iso639 {
    entries: Vec<Entry>,
    /// From each two- and three-letter code to its place in `entries`.
    by_code: HashMap<&'static str, usize>,
}

impl Iso639 {
    /// Reads lines of the form `alpha3-b|alpha3-t|alpha2|English|French`.
    pub(super) fn parse(text: &'static str) -> Self {
        let text = text.trim_start_matches('\u{FEFF}');
        let entries: Vec<Entry> = text.lines().filter_map(parse_line).collect();
        let mut by_code = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            by_code.insert(entry.alpha3_b, index);
            for code in entry.alpha3_t.into_iter().chain(entry.alpha2) {
                by_code.insert(code, index);
            }
        }
        Self { entries, by_code }
    }

    /// All languages in the order of the list. The entry `qaa-qtz` stands for the codes reserved
    /// for local use.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The language with the given lower-case ISO 639-1 or ISO 639-2 (B or T) code.
    pub fn find(&self, code: &str) -> Option<&Entry> {
        self.by_code.get(code).map(|&index| &self.entries[index])
    }

    /// The bibliographic code of a language given by any of its lower-case codes. A code reserved
    /// for local use stands for itself.
    pub fn bibliographic<'a>(&self, code: &'a str) -> Option<&'a str> {
        if code.len() == 3 && ("qaa"..="qtz").contains(&code) {
            return Some(code);
        }
        self.find(code).map(|entry| entry.alpha3_b)
    }
}

fn parse_line(line: &'static str) -> Option<Entry> {
    let mut fields = line.trim_end().split('|');
    let mut field = || fields.next();
    let filled = |text: &'static str| Some(text).filter(|text| !text.is_empty());
    Some(Entry {
        alpha3_b: field()?,
        alpha3_t: filled(field()?),
        alpha2: filled(field()?),
        name: field()?,
    })
}
