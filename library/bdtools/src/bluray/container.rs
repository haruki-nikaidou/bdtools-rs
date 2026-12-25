//! What a playlist and its disc say about the output as a whole.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use bdinfo::disc::{CoverImage, DiscStructure};
use bdinfo::mpls::Playlist;
use serde_json::json;

use super::plan::{PlaylistPlan, clip_file_name};
use crate::attachment::guess_mime;
use crate::chapters::generate::{ChapterPoint, DEFAULT_NAME_TEMPLATE, generate};
use crate::ebml::Element;
use crate::error::Error;
use crate::lang::{self, Language, Normalize, Tables};
use crate::matroska::schema::ids;
use crate::mux::options::FileOptions;
use crate::report::Reporter;
use crate::source::{Attachment, ContainerInfo};

/// The name of the format in descriptions.
const FORMAT: &str = "Blu-ray playlist";

/// Describes a playlist without its tracks. A cover image that was asked for and cannot be had is
/// a warning.
pub fn container(
    disc: &DiscStructure,
    playlist: &Playlist,
    plan: &PlaylistPlan,
    options: &FileOptions,
    langs: &Tables,
    reporter: &mut dyn Reporter,
) -> ContainerInfo {
    let stem = playlist.name.strip_suffix(".MPLS");
    let names = disc.chapter_names(stem.unwrap_or(&playlist.name));
    let title = options
        .title_from_disc
        .then(|| title(disc.disc_titles(), options.default_language.as_ref(), langs))
        .flatten();
    let mut attachments = Vec::new();
    if options.attach_disc_cover {
        match cover(disc) {
            Ok(Some(attachment)) => attachments.push(attachment),
            Ok(None) => reporter.warn("the disc has no cover image"),
            Err(err) => reporter.warn(&format!("cannot read the cover image: {err}")),
        }
    }
    let files: Vec<String> = plan
        .items
        .iter()
        .map(|item| clip_file_name(&item.clip))
        .collect();
    let mut properties = vec![
        ("playlist".to_owned(), json!(true)),
        ("playlist_duration".to_owned(), json!(plan.duration_ns)),
        ("playlist_size".to_owned(), json!(size(disc, plan))),
        (
            "playlist_chapters".to_owned(),
            json!(plan.chapters_ns.len()),
        ),
        ("playlist_file".to_owned(), json!(files)),
    ];
    if let Some(title) = &title {
        properties.push(("title".to_owned(), json!(title)));
    }
    ContainerInfo {
        format: FORMAT.to_owned(),
        title,
        duration: Some(plan.duration_ns),
        chapters: chapters(&plan.chapters_ns, &names, langs),
        attachments,
        properties,
        ..ContainerInfo::default()
    }
}

/// The bytes of all stream files in playing order. A missing file counts as empty.
fn size(disc: &DiscStructure, plan: &PlaylistPlan) -> u64 {
    // Menus can repeat a clip hundreds of times, and looking for a file lists a directory.
    let mut sizes = HashMap::new();
    let mut total = 0;
    for item in &plan.items {
        let name = clip_file_name(&item.clip);
        total += *sizes
            .entry(name)
            .or_insert_with(|| disc.stream_size(&item.clip).unwrap_or(0));
    }
    total
}

/// One edition with a chapter at every time. `names` has the names by language code; a chapter
/// that has none there gets a generated one. UIDs are left to the muxer.
fn chapters(
    starts: &[u64],
    names: &BTreeMap<String, Vec<String>>,
    langs: &Tables,
) -> Option<Element> {
    let points: Vec<ChapterPoint> = starts
        .iter()
        .map(|&start| ChapterPoint {
            start,
            ..ChapterPoint::default()
        })
        .collect();
    let generated = generate(&points, DEFAULT_NAME_TEMPLATE, 1);
    let mut atoms = Vec::with_capacity(starts.len());
    for (index, chapter) in generated.into_iter().enumerate() {
        let mut children = vec![Element::uint(ids::CHAPTER_TIME_START, chapter.start)];
        for (code, names) in names {
            if let Some(name) = names.get(index).filter(|name| !name.is_empty()) {
                let code = bibliographic(code, langs);
                children.push(display(name, Some(&code)));
            }
        }
        if children.len() == 1 {
            children.push(display(&chapter.name, None));
        }
        atoms.push(Element::master(ids::CHAPTER_ATOM, children));
    }
    if atoms.is_empty() {
        return None;
    }
    let edition = Element::master(ids::EDITION_ENTRY, atoms);
    Some(Element::master(ids::CHAPTERS, vec![edition]))
}

fn display(name: &str, language: Option<&str>) -> Element {
    let mut children = vec![Element::text(ids::CHAP_STRING, name)];
    children.extend(language.map(|code| Element::text(ids::CHAP_LANGUAGE, code)));
    Element::master(ids::CHAPTER_DISPLAY, children)
}

/// The code Matroska uses for a language of the disc; `und` for an unknown one.
fn bibliographic(code: &str, langs: &Tables) -> String {
    let language = lang::parse(code, langs, Normalize::Canonical);
    language.map_or_else(|_| "und".to_owned(), |language| language.iso639_2)
}

/// The title in the wanted language, else the English one, else the first.
fn title(
    titles: Vec<(String, String)>,
    wanted: Option<&Language>,
    langs: &Tables,
) -> Option<String> {
    let mut titles: Vec<(String, String)> = titles
        .into_iter()
        .filter(|(_, title)| !title.is_empty())
        .map(|(code, title)| (bibliographic(&code, langs), title))
        .collect();
    let wanted = wanted.map(|language| language.iso639_2.as_str());
    let index = wanted
        .into_iter()
        .chain(["eng"])
        .find_map(|wanted| titles.iter().position(|(code, _)| code == wanted))
        .unwrap_or(0);
    (index < titles.len()).then(|| titles.swap_remove(index).1)
}

/// The largest picture of the disc.
fn cover(disc: &DiscStructure) -> Result<Option<Attachment>, Error> {
    let images = disc.cover_images();
    let Some(image) = largest(&images) else {
        return Ok(None);
    };
    let data = disc.read_cover(image)?;
    let path = Path::new(&image.file_name);
    let name = match path.extension() {
        Some(extension) => format!("cover.{}", extension.to_string_lossy().to_ascii_lowercase()),
        None => "cover".to_owned(),
    };
    Ok(Some(Attachment {
        mime: guess_mime(path, false).to_owned(),
        name,
        description: None,
        uid: None,
        data,
    }))
}

/// Of several pictures with the same size, the first one.
fn largest(images: &[CoverImage]) -> Option<&CoverImage> {
    let area = |image: &CoverImage| u64::from(image.width) * u64::from(image.height);
    images
        .iter()
        .min_by_key(|image| std::cmp::Reverse(area(image)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matroska::chapters::{atoms, displays, editions};

    #[test]
    fn chapters_have_the_names_of_the_disc_or_generated_ones() {
        let names = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
        let by_language = BTreeMap::from([
            ("deu".to_owned(), names(&["Anfang", "Mitte"])),
            ("eng".to_owned(), names(&["Start"])),
            ("jpn".to_owned(), names(&["", "中"])),
            ("xxx".to_owned(), names(&["?"])),
        ]);
        let chapters = chapters(&[0, 5, 9], &by_language, &Tables::builtin()).unwrap();
        let list: Vec<Vec<_>> = editions(&chapters)
            .flat_map(atoms)
            .map(|atom| {
                displays(atom)
                    .map(|display| {
                        let name = display.text_of(ids::CHAP_STRING).unwrap();
                        (name, display.text_of(ids::CHAP_LANGUAGE))
                    })
                    .collect()
            })
            .collect();
        assert_eq!(
            list,
            [
                vec![
                    ("Anfang", Some("ger")),
                    ("Start", Some("eng")),
                    ("?", Some("und"))
                ],
                vec![("Mitte", Some("ger")), ("中", Some("jpn"))],
                vec![("Chapter 03", None)],
            ]
        );
        assert_eq!(super::chapters(&[], &by_language, &Tables::builtin()), None);
    }

    #[test]
    fn the_title_is_in_the_best_language() {
        let langs = Tables::builtin();
        let wanted = |code| lang::parse(code, &langs, Normalize::Canonical).unwrap();
        let german = wanted("de");
        let choose = |titles: &[(&str, &str)], wanted| {
            let titles = titles
                .iter()
                .map(|&(code, title)| (code.to_owned(), title.to_owned()));
            title(titles.collect(), wanted, &langs)
        };
        let all = [("deu", "D"), ("eng", "E"), ("fra", "F")];
        assert_eq!(choose(&all, Some(&german)).as_deref(), Some("D"));
        assert_eq!(choose(&all, None).as_deref(), Some("E"));
        assert_eq!(choose(&all[1..], Some(&german)).as_deref(), Some("E"));
        assert_eq!(choose(&all[2..], Some(&german)).as_deref(), Some("F"));
        let empty = [("deu", ""), ("fra", "F")];
        assert_eq!(choose(&empty, Some(&german)).as_deref(), Some("F"));
        assert_eq!(choose(&[], None), None);
    }

    #[test]
    fn the_largest_cover_wins() {
        let image = |file_name: &str, width, height| CoverImage {
            language: "eng".to_owned(),
            file_name: file_name.to_owned(),
            width,
            height,
        };
        let images = [
            image("unknown.jpg", 0, 0),
            image("small.jpg", 416, 240),
            image("large.jpg", 640, 360),
            image("same.jpg", 360, 640),
        ];
        assert_eq!(largest(&images).unwrap().file_name, "large.jpg");
        assert_eq!(largest(&images[..1]).unwrap().file_name, "unknown.jpg");
        assert_eq!(largest(&[]), None);
    }
}
