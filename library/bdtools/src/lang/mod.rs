//! Language codes: ISO 639 codes and BCP 47 tags.

mod elements;
pub mod iso639;
pub mod registry;

use oxilangtag::LanguageTag;

use crate::error::Error;
pub(crate) use elements::complete_languages;
use iso639::Iso639;
use registry::{Registry, SubtagKind};

/// The ISO 639-2 code for an undetermined language.
const UNDETERMINED: &str = "und";

/// The language tables. Loading them takes a moment, so a front-end does it once.
#[derive(Debug)]
pub struct Tables {
    pub iso639: Iso639,
    pub registry: Registry,
}

impl Tables {
    /// Reads the tables that are compiled into the library.
    pub fn builtin() -> Self {
        Self {
            iso639: Iso639::parse(include_str!("../../spec/ISO-639-2_utf-8.txt")),
            registry: Registry::parse(include_str!("../../spec/language-subtag-registry")),
        }
    }
}

/// Which of several equivalent BCP 47 tags [`parse`] chooses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Normalize {
    /// The canonical form: preferred values, and extended languages without their prefix.
    #[default]
    Canonical,
    /// The canonical form, with the prefix in front of every extended language (`zh-yue`).
    Extlang,
    /// The tag as it was given.
    Off,
}

/// A language in the two forms Matroska stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    /// The BCP 47 tag.
    pub ietf: String,
    /// The ISO 639-2 bibliographic code of the primary language, `und` when it has none.
    pub iso639_2: String,
}

/// How languages are written into Matroska elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageRules {
    pub normalize: Normalize,
    /// Write the BCP 47 elements next to the ISO 639-2 ones.
    pub write_ietf: bool,
}

impl Default for LanguageRules {
    fn default() -> Self {
        Self {
            normalize: Normalize::Canonical,
            write_ietf: true,
        }
    }
}

/// Parses an ISO 639-2 code (B or T), an ISO 639-1 code or a BCP 47 tag.
///
/// Every subtag must be registered. An ISO 639 code that is not a BCP 47 subtag itself (`ger`,
/// `jpn`) is replaced by the registered one in every mode.
pub fn parse(input: &str, tables: &Tables, mode: Normalize) -> Result<Language, Error> {
    let invalid = |reason: String| Error::Invalid(format!("invalid language '{input}': {reason}"));
    let tag = LanguageTag::parse_and_normalize(input).map_err(|err| invalid(err.to_string()))?;
    if !is_private(&tag) && !tables.registry.is_grandfathered(&tag) {
        check_subtags(&tag, tables).map_err(invalid)?;
    }
    let ietf = match mode {
        Normalize::Canonical => canonical(&tag, tables),
        Normalize::Extlang => with_extlang_prefix(canonical(&tag, tables), &tables.registry),
        Normalize::Off => with_registered_primary(input, tables),
    };
    let iso639_2 = tables
        .iso639
        .bibliographic(&primary(&ietf).to_ascii_lowercase())
        .unwrap_or(UNDETERMINED)
        .to_owned();
    Ok(Language { ietf, iso639_2 })
}

/// Whether the whole tag is for private use (`x-…`).
fn is_private(tag: &str) -> bool {
    tag.starts_with("x-")
}

/// Everything in front of the first hyphen.
fn primary(tag: &str) -> &str {
    tag.split_once('-').map_or(tag, |(primary, _)| primary)
}

fn check_subtags(tag: &LanguageTag<String>, tables: &Tables) -> Result<(), String> {
    let registry = &tables.registry;
    let language = tag.primary_language();
    if !registry.contains(SubtagKind::Language, language) && tables.iso639.find(language).is_none()
    {
        return Err(format!("the language '{language}' does not exist"));
    }
    if let Some(extlang) = tag.extended_language() {
        let record = registry
            .find(SubtagKind::Extlang, extlang)
            .ok_or_else(|| format!("the extended language '{extlang}' does not exist"))?;
        if !record
            .prefixes
            .contains(&registered_language(language, tables))
        {
            return Err(format!("'{extlang}' does not extend '{language}'"));
        }
    }
    if let Some(script) = tag.script()
        && !registry.contains(SubtagKind::Script, script)
    {
        return Err(format!("the script '{script}' does not exist"));
    }
    if let Some(region) = tag.region()
        && !registry.contains(SubtagKind::Region, region)
    {
        return Err(format!("the region '{region}' does not exist"));
    }
    for (index, variant) in tag.variant_subtags().enumerate() {
        if !registry.contains(SubtagKind::Variant, variant) {
            return Err(format!("the variant '{variant}' does not exist"));
        }
        if tag
            .variant_subtags()
            .take(index)
            .any(|other| other == variant)
        {
            return Err(format!("the variant '{variant}' is repeated"));
        }
    }
    for (index, (extension, _)) in tag.extension_subtags().enumerate() {
        if tag
            .extension_subtags()
            .take(index)
            .any(|(other, _)| other == extension)
        {
            return Err(format!("the extension '{extension}' is repeated"));
        }
    }
    Ok(())
}

/// The shortest code of a language, which is the one BCP 47 uses.
fn registered_language<'a>(language: &'a str, tables: &Tables) -> &'a str {
    tables
        .iso639
        .find(language)
        .and_then(|entry| entry.alpha2)
        .unwrap_or(language)
}

fn canonical(tag: &LanguageTag<String>, tables: &Tables) -> String {
    let registry = &tables.registry;
    if let Some(preferred) = registry.preferred_tag(tag) {
        return preferred.to_owned();
    }
    if is_private(tag) || registry.is_grandfathered(tag) {
        return tag.as_str().to_owned();
    }
    let mut out = match tag.extended_language() {
        Some(extlang) => registry.preferred(SubtagKind::Extlang, extlang),
        None => {
            let language = registered_language(tag.primary_language(), tables);
            registry.preferred(SubtagKind::Language, language)
        }
    }
    .to_owned();
    let mut push = |subtag: &str| {
        out.push('-');
        out.push_str(subtag);
    };
    if let Some(script) = tag.script() {
        push(script);
    }
    if let Some(region) = tag.region() {
        push(registry.preferred(SubtagKind::Region, region));
    }
    for variant in tag.variant_subtags() {
        push(registry.preferred(SubtagKind::Variant, variant));
    }
    if let Some(extension) = tag.extension() {
        push(extension);
    }
    if let Some(private_use) = tag.private_use() {
        push(private_use);
    }
    out
}

/// Turns `yue-…` into `zh-yue-…`.
fn with_extlang_prefix(tag: String, registry: &Registry) -> String {
    let record = registry.find(SubtagKind::Extlang, primary(&tag));
    match record.map(|record| record.prefixes.as_slice()) {
        Some([prefix]) => format!("{prefix}-{tag}"),
        _ => tag,
    }
}

/// Leaves the tag alone unless its language is an ISO 639 code that BCP 47 does not use.
fn with_registered_primary(input: &str, tables: &Tables) -> String {
    let given = primary(input);
    let language = given.to_ascii_lowercase();
    if tables.registry.contains(SubtagKind::Language, &language) {
        return input.to_owned();
    }
    let registered = registered_language(&language, tables);
    if registered == language {
        return input.to_owned();
    }
    format!("{registered}{}", &input[given.len()..])
}

#[cfg(test)]
mod tests;
