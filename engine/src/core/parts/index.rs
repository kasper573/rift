use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use imbl::{OrdMap, OrdSet};

use super::places::Places;
use super::{PartName, SceneKey, meet};
use crate::core::content::{AskSource, ContentAsk, ContentChange};
use crate::core::math::Rect;
use crate::core::units::{Bytes, Meters};

/// Everything a part asked for as it was made, each thing and place once and in order.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Asks {
    // Every node of every area keeps some for each kind, so they hold no room to spare.
    pub things: Box<[AskedThing]>,
    /// Each stretch of ground asked about, with the kind it was asked of by its turn.
    pub places: Box<[(usize, Rect<Meters>)]>,
}

/// What a part being made has asked for so far.
#[derive(Default)]
pub(super) struct AskedSoFar {
    pub things: BTreeSet<AskedThing>,
    pub places: Vec<(usize, Rect<Meters>)>,
}

impl AskedSoFar {
    pub fn all(mut self) -> Asks {
        self.places
            .sort_unstable_by(|a, b| in_order(a).cmp(&in_order(b)));
        self.places.dedup();
        Asks {
            things: self.things.into_iter().collect(),
            places: self.places.into(),
        }
    }
}

fn in_order((kind, asked): &(usize, Rect<Meters>)) -> impl Ord {
    let (min, max) = (asked.min(), asked.max());
    (*kind, [min.x, min.y, max.x, max.y].map(f64::to_bits))
}

/// Something asked for by what it is rather than by where it lies.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum AskedThing {
    Content(ContentAsk),
    Setting(usize),
    /// What the setting of a turn lists at a place.
    Listed(usize, usize),
    /// The parts of the kind of a turn that go by a name.
    Named(usize, PartName),
    /// What the same node brings of the kind of a turn.
    Own(usize),
}

impl AskedThing {
    /// None for what a node asked of itself, which the node's own asks tell.
    fn source(&self) -> Option<ThingSource> {
        match self {
            AskedThing::Content(ask) => Some(ThingSource::Content(ask.source())),
            AskedThing::Setting(kind) => Some(ThingSource::Setting(*kind)),
            AskedThing::Listed(kind, nth) => Some(ThingSource::Listed(*kind, *nth)),
            AskedThing::Named(kind, name) => Some(ThingSource::Named(*kind, *name)),
            AskedThing::Own(_) => None,
        }
    }
}

/// What a thing asked for rests on: nothing filed under another is otherwise with it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ThingSource {
    Content(AskSource),
    Setting(usize),
    Listed(usize, usize),
    Named(usize, PartName),
}

impl Asks {
    pub fn bytes(&self) -> Bytes {
        let things = self.things.len() * size_of::<AskedThing>();
        let places = self.places.len() * size_of::<(usize, Rect<Meters>)>();
        Bytes((size_of::<Asks>() + things + places) as u64)
    }
}

/// The ground a kind changed on, told apart the first time a later kind asks for it: telling two fields
/// apart costs reading both.
pub(super) struct ChangedGround(LazyLock<Vec<Rect<Meters>>, Telling>);

type Telling = Box<dyn FnOnce() -> Vec<Rect<Meters>> + Send>;

impl ChangedGround {
    pub fn told_by(tell: impl FnOnce() -> Vec<Rect<Meters>> + Send + 'static) -> ChangedGround {
        ChangedGround(LazyLock::new(Box::new(tell)))
    }

    pub fn told(&self) -> &[Rect<Meters>] {
        &self.0
    }
}

impl From<Vec<Rect<Meters>>> for ChangedGround {
    fn from(places: Vec<Rect<Meters>>) -> ChangedGround {
        ChangedGround::told_by(move || places)
    }
}

/// What changed of a kind.
pub(super) struct Mark<K> {
    /// The ground its parts left and took.
    pub places: ChangedGround,
    /// Whether a part of it that lies nowhere came or went.
    pub nowhere: bool,
    /// The nodes that bring otherwise of it.
    pub nodes: Vec<K>,
    pub setting: bool,
    /// The places a list has another thing at, or only one of the two anything.
    pub listed: BTreeSet<usize>,
    /// The names that parts which came or went go by.
    pub names: BTreeSet<PartName>,
}

impl<K> Default for Mark<K> {
    fn default() -> Mark<K> {
        Mark {
            places: Vec::new().into(),
            nowhere: false,
            nodes: Vec::new(),
            setting: false,
            listed: BTreeSet::new(),
            names: BTreeSet::new(),
        }
    }
}

fn is_otherwise<K>(thing: &AskedThing, change: &ContentChange, marks: &[Mark<K>]) -> bool {
    match thing {
        AskedThing::Content(ask) => change.answers_otherwise(ask),
        AskedThing::Setting(kind) => marks[*kind].setting,
        AskedThing::Listed(kind, nth) => marks[*kind].listed.contains(nth),
        AskedThing::Named(kind, name) => marks[*kind].names.contains(name),
        AskedThing::Own(_) => false,
    }
}

/// Who asked for each of the things that rest on one source.
type Askers<K> = BTreeMap<AskedThing, OrdSet<K>>;

/// Who asked for what, so that who is to be made again is found from what changed.
#[derive(Clone)]
pub(super) struct AskIndex<K> {
    asks: OrdMap<K, Arc<Asks>>,
    by_source: OrdMap<ThingSource, Arc<Askers<K>>>,
    by_place: BTreeMap<usize, Places<K>>,
}

impl<K> Default for AskIndex<K> {
    fn default() -> AskIndex<K> {
        AskIndex {
            asks: OrdMap::new(),
            by_source: OrdMap::new(),
            by_place: BTreeMap::new(),
        }
    }
}

impl<K: SceneKey> AskIndex<K> {
    /// Files what `key` asked for in place of what it asked before.
    pub fn put(&mut self, key: K, asks: Arc<Asks>) {
        if self.asks.get(&key) == Some(&asks) {
            return;
        }
        self.take(key);
        if *asks == Asks::default() {
            return;
        }
        for thing in &asks.things {
            let Some(source) = thing.source() else {
                continue;
            };
            let askers = self.by_source.entry(source).or_default();
            let askers = Arc::make_mut(askers).entry(thing.clone());
            askers.or_default().insert(key);
        }
        for &(kind, asked) in &asks.places {
            self.by_place.entry(kind).or_default().put(key, asked);
        }
        self.asks.insert(key, asks);
    }

    pub fn holds(&self, key: K) -> bool {
        self.asks.contains_key(&key)
    }

    /// Everyone whose asks are filed.
    pub fn askers(&self) -> impl Iterator<Item = K> {
        self.asks.keys().copied()
    }

    /// How many have asks filed.
    pub fn many(&self) -> usize {
        self.asks.len()
    }

    pub fn take(&mut self, key: K) {
        let Some(asks) = self.asks.remove(&key) else {
            return;
        };
        for thing in &asks.things {
            let Some(source) = thing.source() else {
                continue;
            };
            let Some(things) = self.by_source.get_mut(&source).map(Arc::make_mut) else {
                continue;
            };
            if let Some(askers) = things.get_mut(thing) {
                askers.remove(&key);
                if askers.is_empty() {
                    things.remove(thing);
                }
            }
            if things.is_empty() {
                self.by_source.remove(&source);
            }
        }
        for &(kind, asked) in &asks.places {
            if let Some(places) = self.by_place.get_mut(&kind) {
                places.take(key, asked);
            }
        }
    }

    /// Everyone who asked for something that is otherwise now, of the content or of the kinds before, each
    /// marked by what changed of it, and how many things that took holding against the change.
    pub fn asked_for_change<M>(
        &self,
        change: &ContentChange,
        marks: &[Mark<M>],
    ) -> (BTreeSet<K>, usize) {
        let (mut askers, mut compared) = (BTreeSet::new(), 0);
        let content = change.sources().cloned().map(ThingSource::Content);
        let of_kinds = marks.iter().enumerate().flat_map(|(kind, mark)| {
            let listed = mark.listed.iter();
            let listed = listed.map(move |&nth| ThingSource::Listed(kind, nth));
            let named = mark.names.iter();
            let named = named.map(move |&name| ThingSource::Named(kind, name));
            let whole = mark.setting.then_some(ThingSource::Setting(kind));
            whole.into_iter().chain(listed).chain(named)
        });
        let filed = content.chain(of_kinds);
        for (thing, by) in filed
            .filter_map(|source| self.by_source.get(&source))
            .flat_map(|things| things.iter())
        {
            compared += 1;
            if is_otherwise(thing, change, marks) {
                askers.extend(by);
            }
        }
        let asked = self
            .by_place
            .iter()
            .filter(|(_, places)| !places.is_empty());
        for (&kind, places) in asked {
            for &changed in marks[kind].places.told() {
                let near = places.within(changed).into_iter();
                askers.extend(near.filter(|key| {
                    let mut asked = self.asks[key].places.iter();
                    asked.any(|&(of, asked)| of == kind && meet(asked, changed))
                }));
            }
        }
        (askers, compared)
    }

    /// Those among `nodes` that asked for what they themselves bring of the kind of the turn `kind`.
    pub fn asked_of_own<'a>(&'a self, kind: usize, nodes: &'a [K]) -> impl Iterator<Item = K> + 'a {
        let own = AskedThing::Own(kind);
        let asks = move |node: &&K| {
            let asks = self.asks.get(*node);
            asks.is_some_and(|asks| asks.things.binary_search(&own).is_ok())
        };
        nodes.iter().filter(asks).copied()
    }
}
