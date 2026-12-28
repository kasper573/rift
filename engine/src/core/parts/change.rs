use imbl::ordmap::DiffItem;

use super::set::{Brought, PartsOf, SceneRank, numbered};
use super::sums::{Summed, told_since};
use super::{NodeEdits, PartKey, PartScene, PartSet, SceneField, ScenePart, SceneSetting};
use crate::core::math::Rect;
use crate::core::units::Meters;

/// What stands otherwise in one set of parts than in another of the same scene, however many edits
/// lie between them. Telling costs what differs, since the sets share all else. Against no set at
/// all, everything came.
pub struct PartsChange<'a, S: PartScene> {
    was: Option<&'a PartSet<S>>,
    now: &'a PartSet<S>,
}

impl<S: PartScene> Clone for PartsChange<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: PartScene> Copy for PartsChange<'_, S> {}

pub(super) type KeyedParts<'a, S, P> = Vec<(PartKey<<S as PartScene>::Key>, &'a P)>;

impl<'a, S: PartScene> PartsChange<'a, S> {
    pub fn between(was: Option<&'a PartSet<S>>, now: &'a PartSet<S>) -> PartsChange<'a, S> {
        PartsChange { was, now }
    }

    /// The parts that stood and don't any more, or stand otherwise now.
    pub fn went<P: ScenePart<S>>(self) -> KeyedParts<'a, S, P> {
        self.parts_apart().0
    }

    /// The parts that stand now and didn't, or stood otherwise.
    pub fn came<P: ScenePart<S>>(self) -> KeyedParts<'a, S, P> {
        self.parts_apart().1
    }

    /// What leads from the nodes of the one to those of the other, for a set of other parts made of
    /// the same nodes.
    pub fn nodes<T: PartScene<Key = S::Key, Node = S::Node>>(self) -> NodeEdits<T> {
        self.now.nodes_since(self.was)
    }

    /// The ground the parts of a kind that went covered, and that which those that came cover.
    pub fn places<P: ScenePart<S>>(self) -> Vec<Rect<Meters>> {
        let (went, came) = self.parts_apart::<P>();
        let both = went.into_iter().chain(came);
        both.filter_map(|(_, part)| part.covers()).collect()
    }

    /// Where a field reads otherwise: nowhere where nothing was before to read.
    pub fn apart<F: SceneField<S>>(self) -> Vec<Rect<Meters>> {
        let was = self.was.map(PartSet::field::<F>);
        was.map_or_else(Vec::new, |was| self.now.field::<F>().apart(was))
    }

    /// Whether a setting is another value.
    pub fn otherwise<T: SceneSetting<S>>(self) -> bool {
        self.was.map(PartSet::setting::<T>) != Some(self.now.setting::<T>())
    }

    /// The values told of the whole scene that nothing brings any more, and those something does now.
    pub fn sums<T: Summed>(self) -> (Vec<&'a T>, Vec<&'a T>) {
        told_since(self.was.map_or(&[][..], |was| &was.sums), &self.now.sums)
    }

    fn parts_apart<P: ScenePart<S>>(self) -> (KeyedParts<'a, S, P>, KeyedParts<'a, S, P>) {
        match self.was {
            Some(was) => differing_parts(was.parts::<P>(), self.now.parts::<P>()),
            None => (Vec::new(), self.now.every()),
        }
    }
}

/// The ground the parts of `was` and `now` that aren't in the other cover.
pub(super) fn places_apart<S: PartScene, P: ScenePart<S>>(
    was: &PartsOf<S, P>,
    now: &PartsOf<S, P>,
) -> Vec<Rect<Meters>> {
    let (went, came) = differing_parts(was, now);
    let both = went.into_iter().chain(came);
    both.filter_map(|(_, part)| part.covers()).collect()
}

/// A part's place in the order of its scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartAt<K> {
    pub rank: SceneRank,
    pub key: PartKey<K>,
}

type PlacedParts<'a, S, P> = Vec<(PartAt<<S as PartScene>::Key>, &'a P)>;

/// The parts of a kind that stood and don't any more, and those that stand and didn't: one that is
/// otherwise, or stands at another place in the scene's order, is among both.
pub struct PartsSince<'a, S: PartScene, P> {
    pub went: PlacedParts<'a, S, P>,
    pub came: PlacedParts<'a, S, P>,
}

pub(super) fn parts_since<'a, S: PartScene, P: ScenePart<S>>(
    was: Option<&'a PartsOf<S, P>>,
    now: &'a PartsOf<S, P>,
) -> PartsSince<'a, S, P> {
    let (went, came) = match was {
        Some(was) => differing_parts(was, now),
        None => (Vec::new(), now.every()),
    };
    let placed = |parts: KeyedParts<'a, S, P>, of: &PartsOf<S, P>| -> PlacedParts<'a, S, P> {
        let parts = parts.into_iter();
        let at = |key: PartKey<S::Key>| PartAt {
            rank: of.rank(key.node).expect("a part is brought by its node"),
            key,
        };
        parts.map(|(key, part)| (at(key), part)).collect()
    };
    PartsSince {
        went: was.map_or_else(Vec::new, |was| placed(went, was)),
        came: placed(came, now),
    }
}

/// The parts of `was` that `now` doesn't hold alike, and those of `now` that `was` doesn't.
pub(super) fn differing_parts<'a, S: PartScene, P: ScenePart<S>>(
    was: &'a PartsOf<S, P>,
    now: &'a PartsOf<S, P>,
) -> (KeyedParts<'a, S, P>, KeyedParts<'a, S, P>) {
    let (mut went, mut came) = (Vec::new(), Vec::new());
    for item in was.held.diff(&now.held) {
        match item {
            DiffItem::Add(node, now) => came.extend(numbered(*node, &now.parts)),
            DiffItem::Remove(node, was) => went.extend(numbered(*node, &was.parts)),
            DiffItem::Update {
                old: (&node, was),
                new: (_, now),
            } => {
                went.extend(differing(node, was, now));
                came.extend(differing(node, now, was));
            }
        }
    }
    (went, came)
}

/// The parts of `of` that `from`, what the same `node` brings in the other set, doesn't hold alike.
fn differing<'a, K: Copy, P: PartialEq>(
    node: K,
    of: &'a Brought<P>,
    from: &'a Brought<P>,
) -> impl Iterator<Item = (PartKey<K>, &'a P)> {
    numbered(node, &of.parts).filter(move |(key, part)| {
        !of.ranks_as(from) || from.parts.get(key.nth as usize) != Some(*part)
    })
}
