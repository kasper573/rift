use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use imbl::{OrdMap, OrdSet};

use super::places::Places;
use super::{SceneKey, meet};
use crate::core::content::{Content, ContentAsk};
use crate::core::math::Rect;
use crate::core::units::Meters;

/// Everything a part asked for as it was made.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Asks {
    pub things: BTreeSet<AskedThing>,
    /// Each stretch of ground asked about, with the kind it was asked of by its turn.
    pub places: Vec<(usize, Rect<Meters>)>,
}

/// Something asked for by what it is rather than by where it lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum AskedThing {
    Content(ContentAsk),
    Given(TypeId),
    Setting(usize),
    /// What the same node brings of the kind of a turn.
    Own(usize),
}

/// What changed of a kind.
#[derive(Clone)]
pub(super) struct Mark<K> {
    /// The ground its parts left and took.
    pub places: Vec<Rect<Meters>>,
    /// The nodes that bring otherwise of it.
    pub nodes: Vec<K>,
    pub setting: bool,
}

impl<K> Default for Mark<K> {
    fn default() -> Mark<K> {
        Mark {
            places: Vec::new(),
            nodes: Vec::new(),
            setting: false,
        }
    }
}

/// Who asked for what, so that who is to be made again is found from what changed.
#[derive(Clone)]
pub(super) struct AskIndex<K> {
    asks: OrdMap<K, Arc<Asks>>,
    by_thing: OrdMap<AskedThing, OrdSet<K>>,
    by_place: BTreeMap<usize, Places<K>>,
}

impl<K> Default for AskIndex<K> {
    fn default() -> AskIndex<K> {
        AskIndex {
            asks: OrdMap::new(),
            by_thing: OrdMap::new(),
            by_place: BTreeMap::new(),
        }
    }
}

impl<K: SceneKey> AskIndex<K> {
    /// Files what `key` asked for in place of what it asked before.
    pub fn put(&mut self, key: K, asks: Asks) {
        if self.asks.get(&key).is_some_and(|was| **was == asks) {
            return;
        }
        self.take(key);
        if asks == Asks::default() {
            return;
        }
        for &thing in &asks.things {
            self.by_thing.entry(thing).or_default().insert(key);
        }
        for &(kind, asked) in &asks.places {
            self.by_place.entry(kind).or_default().put(key, asked);
        }
        self.asks.insert(key, Arc::new(asks));
    }

    pub fn take(&mut self, key: K) {
        let Some(asks) = self.asks.remove(&key) else {
            return;
        };
        for thing in &asks.things {
            if let Some(askers) = self.by_thing.get_mut(thing) {
                askers.remove(&key);
                if askers.is_empty() {
                    self.by_thing.remove(thing);
                }
            }
        }
        for &(kind, asked) in &asks.places {
            if let Some(places) = self.by_place.get_mut(&kind) {
                places.take(key, asked);
            }
        }
    }

    /// Everyone who asked for something that is otherwise now: of the content, which was `was`, of
    /// what was handed over, or of the kinds before, each marked by what changed of it.
    pub fn asked_for_change<M>(
        &self,
        (content, was): (&Content, &Content),
        marks: &[Mark<M>],
    ) -> BTreeSet<K> {
        let mut askers = BTreeSet::new();
        for (thing, by) in &self.by_thing {
            let changed = match *thing {
                AskedThing::Content(ask) => !content.answers_alike(was, ask),
                AskedThing::Given(_) => true,
                AskedThing::Setting(kind) => marks[kind].setting,
                AskedThing::Own(_) => false,
            };
            if changed {
                askers.extend(by);
            }
        }
        for (&kind, places) in &self.by_place {
            for &changed in &marks[kind].places {
                let near = places.within(changed).into_iter();
                askers.extend(near.filter(|key| {
                    let mut asked = self.asks[key].places.iter();
                    asked.any(|&(of, asked)| of == kind && meet(asked, changed))
                }));
            }
        }
        askers
    }

    /// Those among `nodes` that asked for what they themselves bring of the kind of the turn `kind`.
    pub fn asked_of_own<'a>(&'a self, kind: usize, nodes: &'a [K]) -> impl Iterator<Item = K> + 'a {
        let askers = self.by_thing.get(&AskedThing::Own(kind));
        let asks = move |node: &&K| askers.is_some_and(|askers| askers.contains(*node));
        nodes.iter().filter(asks).copied()
    }
}
