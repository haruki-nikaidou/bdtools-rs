//! Reads whole elements that lie directly below the Segment.

use std::io::{Read, Seek};

use crate::ebml::{Element, Value};
use crate::error::Error;
use crate::matroska::index::{Level1, Scanner, SegmentIndex};
use crate::matroska::schema::{ElementId, ids};

/// Reads the element at `entry` with everything below it. Clusters are refused: they are read
/// block by block with [`ClusterReader`](crate::matroska::cluster::ClusterReader).
pub fn load<R: Read + Seek>(r: &mut R, entry: &Level1) -> Result<Element, Error> {
    if entry.id == ids::CLUSTER {
        return Err(Error::Invalid(
            "a Cluster cannot be loaded as a whole".into(),
        ));
    }
    let mut scanner = Scanner::new(r)?;
    let end = scanner.len();
    scanner.load(entry, end)
}

/// Reads all elements with the given ID and joins their children in one element; `None` when
/// there are none. The result keeps the span of the first one.
pub fn load_merged<R: Read + Seek>(
    r: &mut R,
    index: &SegmentIndex,
    id: ElementId,
) -> Result<Option<Element>, Error> {
    let mut merged: Option<Element> = None;
    for entry in index.entries.iter().filter(|entry| entry.id == id) {
        let element = load(r, entry)?;
        match (&mut merged, element.value) {
            (Some(first), Value::Master(children)) => first.children_mut().extend(children),
            (Some(_), _) => {}
            (None, value) => merged = Some(Element { value, ..element }),
        }
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::matroska::index::{ParseMode, index_segment};
    use crate::matroska::test_segment::{bytes, file, known, unknown};

    #[test]
    fn instances_are_merged_in_file_order() {
        let tag = |name| {
            Element::master(
                ids::TAG,
                vec![Element::master(
                    ids::SIMPLE_TAG,
                    vec![Element::text(ids::TAG_NAME, name)],
                )],
            )
        };
        let first = bytes(&Element::master(ids::TAGS, vec![tag("A"), tag("B")]));
        // The second one has an unknown size, so the Cluster ends it.
        let second = unknown(ids::TAGS, &bytes(&tag("C")));
        let cluster = known(ids::CLUSTER, &bytes(&Element::uint(ids::TIMESTAMP, 0)));
        let data = file(known, &[&first, &second, &cluster]);
        let mut r = Cursor::new(&data);
        let index = index_segment(&mut r, ParseMode::Full).unwrap();
        let tags = load_merged(&mut r, &index, ids::TAGS).unwrap().unwrap();
        assert_eq!(
            tags,
            Element::master(ids::TAGS, vec![tag("A"), tag("B"), tag("C")])
        );
        assert_eq!(load_merged(&mut r, &index, ids::CUES).unwrap(), None);
        assert!(load(&mut r, &index.entries[2]).is_err());
    }
}
