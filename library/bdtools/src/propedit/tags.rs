//! Replaces tags.

use std::path::Path;

use super::Job;
use super::selector::TagSelector;
use crate::context::Context;
use crate::ebml::Element;
use crate::error::Error;
use crate::matroska::schema::ids;
use crate::matroska::tags::track_uids;
use crate::report::Reporter;
use crate::tags;

/// Which tags are replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    All,
    /// Tags that apply to no particular track.
    Global,
    /// Tags of the track with this UID.
    Track(u64),
}

/// Reads the Tag elements of a file; none without a file. Tags of particular tracks have no place
/// among global tags and are left out for [`TagSelector::Global`].
pub(super) fn load(
    file: Option<&Path>,
    selector: TagSelector,
    job: &Job,
    ctx: &Context,
    reporter: &mut dyn Reporter,
) -> Result<Vec<Element>, Error> {
    let Some(file) = file else {
        return Ok(Vec::new());
    };
    let mut loaded = tags::load(file, job.languages, ctx.langs)?;
    let mut new = std::mem::take(loaded.children_mut());
    if selector == TagSelector::Global {
        let before = new.len();
        new.retain(is_global);
        let left_out = before - new.len();
        if left_out > 0 {
            reporter.warn(&format!(
                "{} of the tags in '{}' belong to a track and were left out.",
                left_out,
                file.display()
            ));
        }
    }
    Ok(new)
}

/// Removes the tags in `scope` from a Tags element and appends the `new` ones, which are assigned
/// to the track when the scope is one.
pub(super) fn replace(tags: &mut Element, scope: Scope, new: Vec<Element>) {
    let children = tags.children_mut();
    match scope {
        Scope::All => children.clear(),
        Scope::Global => children.retain(|tag| !is_global(tag)),
        Scope::Track(uid) => children.retain_mut(|tag| !release(tag, uid)),
    }
    children.extend(new.into_iter().map(|mut tag| {
        if let Scope::Track(uid) = scope {
            assign(&mut tag, uid);
        }
        tag
    }));
}

fn is_global(tag: &Element) -> bool {
    track_uids(tag).next().is_none()
}

/// Whether a Tag belongs to the track and no other. One that belongs to several tracks is taken
/// from this one only.
fn release(tag: &mut Element, uid: u64) -> bool {
    if !track_uids(tag).any(|other| other == uid) {
        return false;
    }
    if track_uids(tag).all(|other| other == uid) {
        return true;
    }
    for targets in tag.children_mut() {
        if targets.id == ids::TARGETS {
            targets
                .children_mut()
                .retain(|target| target.id != ids::TAG_TRACK_UID || target.as_uint() != Some(uid));
        }
    }
    false
}

/// Makes a Tag belong to the track with the given UID instead of any other.
fn assign(tag: &mut Element, uid: u64) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(uids: &[u64]) -> Element {
        let uids = uids
            .iter()
            .map(|&uid| Element::uint(ids::TAG_TRACK_UID, uid));
        Element::master(
            ids::TAG,
            vec![Element::master(ids::TARGETS, uids.collect())],
        )
    }

    fn replaced(scope: Scope, new: Vec<Element>) -> Vec<Element> {
        let old = vec![tag(&[]), tag(&[1]), tag(&[0]), tag(&[1, 2]), tag(&[2])];
        let mut tags = Element::master(ids::TAGS, old);
        replace(&mut tags, scope, new);
        tags.children().to_vec()
    }

    #[test]
    fn each_scope_replaces_its_own_tags() {
        assert_eq!(replaced(Scope::All, vec![tag(&[5])]), [tag(&[5])]);
        assert_eq!(
            replaced(Scope::Global, vec![tag(&[])]),
            [tag(&[1]), tag(&[1, 2]), tag(&[2]), tag(&[])]
        );
        // The shared tag stays with the other track; the new tags change their owner.
        assert_eq!(
            replaced(Scope::Track(1), vec![tag(&[]), tag(&[8, 9])]),
            [
                tag(&[]),
                tag(&[0]),
                tag(&[2]),
                tag(&[2]),
                tag(&[1]),
                tag(&[1])
            ]
        );
        assert_eq!(replaced(Scope::All, vec![]), []);
    }
}
