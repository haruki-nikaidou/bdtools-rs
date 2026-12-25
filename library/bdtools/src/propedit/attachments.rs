//! Adds, changes and deletes attachments.

use std::collections::HashMap;
use std::path::Path;

use super::{AttachmentOptions, require_unique};
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::attachments::uid;
use crate::matroska::schema::ids;
use crate::text;

/// The attachments of a file while they are edited.
pub(super) struct AttachmentList {
    /// The children of the original Attachments element, then the new ones. A deleted one leaves
    /// its place empty, so that selectors can go on using the original places.
    places: Vec<Option<Element>>,
    original_uids: Vec<Option<u64>>,
}

impl AttachmentList {
    pub fn new(attachments: &Element) -> Self {
        let children = attachments.children();
        Self {
            places: children.iter().cloned().map(Some).collect(),
            original_uids: children.iter().map(uid).collect(),
        }
    }

    pub fn add(&mut self, file: Element) {
        self.places.push(Some(file));
    }

    /// Puts the content of `file` into the attachments at the given places.
    pub fn replace(
        &mut self,
        places: &[usize],
        file: &Path,
        options: &AttachmentOptions,
    ) -> Result<(), Error> {
        let data = text::read_file(file)?;
        for &place in places {
            let attachment = self.get(place)?;
            attachment.set(Element::binary(ids::FILE_DATA, data.clone()));
        }
        self.update(places, options)
    }

    /// Sets the given values of the attachments at the given places.
    pub fn update(&mut self, places: &[usize], options: &AttachmentOptions) -> Result<(), Error> {
        for &place in places {
            let attachment = self.get(place)?;
            if let Some(name) = &options.name {
                attachment.set(Element::text(ids::FILE_NAME, name));
            }
            if let Some(description) = &options.description {
                attachment.set(Element::text(ids::FILE_DESCRIPTION, description));
            }
            if let Some(mime) = &options.mime {
                attachment.set(Element::text(ids::FILE_MEDIA_TYPE, mime));
            }
            if let Some(uid) = options.uid {
                attachment.set(Element::uint(ids::FILE_UID, uid));
            }
        }
        Ok(())
    }

    pub fn delete(&mut self, places: &[usize]) {
        for &place in places {
            self.places[place] = None;
        }
    }

    fn get(&mut self, place: usize) -> Result<&mut Element, Error> {
        self.places[place].as_mut().ok_or_else(|| {
            Error::Invalid("an attachment cannot be changed after it was deleted".into())
        })
    }

    /// The new Attachments element, and the new UID for every one that was changed.
    pub fn finish(self) -> Result<(Element, HashMap<u64, u64>), Error> {
        let uids: Vec<Option<u64>> = self
            .places
            .iter()
            .flatten()
            .filter(|child| child.id == ids::ATTACHED_FILE)
            .map(uid)
            .collect();
        let pairs = self.original_uids.iter().zip(&self.places);
        let changed: HashMap<u64, u64> = pairs
            .filter_map(|(old, new)| Some(((*old)?, uid(new.as_ref()?)?)))
            .filter(|(old, new)| old != new)
            .collect();
        if !changed.is_empty() || self.places.len() > self.original_uids.len() {
            require_unique(&uids, "attachment UID")?;
        }
        let children = self.places.into_iter().flatten().collect();
        Ok((Element::master(ids::ATTACHMENTS, children), changed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(uid: u64, name: &str) -> Element {
        Element::master(
            ids::ATTACHED_FILE,
            vec![
                Element::text(ids::FILE_NAME, name),
                Element::uint(ids::FILE_UID, uid),
            ],
        )
    }

    fn list() -> AttachmentList {
        let files = vec![file(1, "a"), file(2, "b"), file(3, "c")];
        AttachmentList::new(&Element::master(ids::ATTACHMENTS, files))
    }

    fn with_uid(uid: u64) -> AttachmentOptions {
        AttachmentOptions {
            uid: Some(uid),
            ..AttachmentOptions::default()
        }
    }

    #[test]
    fn places_stay_valid_after_a_deletion() {
        let mut list = list();
        list.delete(&[0]);
        list.delete(&[1]);
        list.add(file(4, "d"));
        assert!(list.update(&[0], &with_uid(9)).is_err());
        let (attachments, changed) = list.finish().unwrap();
        assert_eq!(attachments.children(), [file(3, "c"), file(4, "d")]);
        assert!(changed.is_empty());
    }

    #[test]
    fn only_given_values_change() {
        let mut list = list();
        list.update(&[1], &with_uid(20)).unwrap();
        let (attachments, changed) = list.finish().unwrap();
        assert_eq!(attachments.children()[1], file(20, "b"));
        assert_eq!(changed, HashMap::from([(2, 20)]));
    }

    #[test]
    fn a_uid_cannot_be_used_twice() {
        for (places, uid) in [(&[1][..], 1), (&[0, 1], 9), (&[0], 0)] {
            let mut list = list();
            list.update(places, &with_uid(uid)).unwrap();
            assert!(list.finish().is_err(), "{places:?} {uid}");
        }
    }
}
