use std::collections::{BTreeMap, BTreeSet};
use std::ops::{AddAssign, RangeBounds};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockWriteGuard};
use std::time::{Duration, Instant};

use imbl::ordmap::DiffItem;
use imbl::{OrdMap, OrdSet};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::asking::{Asking, HeldParts, Seen};
use super::index::{AskIndex, AskedThing, Asks, Mark};
use super::kinds::{Stands, StoodTo};
use super::places::Places;
use super::sums::{PartSums, Summed, told, told_in};
use super::{
    LazyPart, PartKey, PartKinds, PartName, PartScene, PartTally, SceneField, SceneKey, ScenePart,
    SceneSetting, meet,
};
use crate::core::aged::{Aged, AgedHold, Kept};
use crate::core::budget::Taken;
use crate::core::content::{Content, ContentAsk, ContentChange};
use crate::core::math::{Pos, Rect};
use crate::core::timeline;
use crate::core::units::{Bytes, Meters};
use crate::core::work::OffFrame;

/// The shortest a kind must take to be noted on the program's timeline.
const NOTED: Duration = Duration::from_millis(10);

/// Where a node comes in the scene: what lies later lies over what lies before. The second number
/// orders those that stand at one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneRank(pub u64, pub u32);

/// What came, went and changed among the nodes of a scene.
pub struct NodeEdits<S: PartScene> {
    pub gone: Vec<S::Key>,
    /// Those that came, are otherwise, or stand at another place in the scene's order.
    pub stand: Vec<(S::Key, SceneRank, Arc<S::Node>)>,
}

impl<S: PartScene> Default for NodeEdits<S> {
    fn default() -> NodeEdits<S> {
        NodeEdits {
            gone: Vec::new(),
            stand: Vec::new(),
        }
    }
}

/// What a change cost a kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KindWork {
    /// The nodes whose parts were made again.
    pub made: usize,
    /// How many nodes there are to make parts of.
    pub nodes: usize,
    /// How much was asked for by that, and how many parts were found: for a field or a setting, how many
    /// it was handed as it was laid.
    pub asked: usize,
    pub found: usize,
    /// How many of the things asked for were held against what changed.
    pub compared: usize,
    /// How many parts came, went or are otherwise, a setting being one.
    pub changed: usize,
}

impl AddAssign for KindWork {
    fn add_assign(&mut self, more: KindWork) {
        self.made += more.made;
        self.nodes += more.nodes;
        self.asked += more.asked;
        self.found += more.found;
        self.compared += more.compared;
        self.changed += more.changed;
    }
}

/// The parts of a scene as they stand. A copy shares all of them, and the set after a change shares
/// all that the change left as it was.
pub struct PartSet<S: PartScene> {
    kinds: &'static PartKinds<S>,
    content: Content,
    given: Arc<S::Given>,
    nodes: OrdMap<S::Key, StoodNode<S>>,
    states: Vec<Arc<Stands>>,
    /// What the parts of each kind tell of the whole scene.
    pub(super) sums: Vec<PartSums>,
    work: BTreeMap<&'static str, KindWork>,
    to: StoodTo,
}

struct StoodNode<S: PartScene> {
    rank: SceneRank,
    node: Arc<S::Node>,
}

impl<S: PartScene> Clone for StoodNode<S> {
    fn clone(&self) -> StoodNode<S> {
        StoodNode {
            rank: self.rank,
            node: self.node.clone(),
        }
    }
}

impl<S: PartScene> PartialEq for StoodNode<S> {
    fn eq(&self, other: &StoodNode<S>) -> bool {
        self.rank == other.rank && Arc::ptr_eq(&self.node, &other.node)
    }
}

impl<S: PartScene> PartSet<S> {
    /// The set as `edits` leave it, from what stood `before` them: with nothing before, the edits are
    /// all of the scene. `content` is held for as long as the set is, so it holds no such set.
    pub fn standing(
        kinds: &'static PartKinds<S>,
        before: Option<&PartSet<S>>,
        edits: NodeEdits<S>,
        handed: (&Content, Arc<S::Given>),
        off: &OffFrame,
    ) -> PartSet<S> {
        PartSet::stood((kinds, StoodTo::BeSeen), before, edits, handed, off)
    }

    /// As [`PartSet::standing`], with the kinds that stand only where the scene is judged: what stood
    /// `before` lends what it has of those, so one that was judged itself makes a judgement cost
    /// what the edits reach.
    pub fn judged(
        kinds: &'static PartKinds<S>,
        before: Option<&PartSet<S>>,
        edits: NodeEdits<S>,
        handed: (&Content, Arc<S::Given>),
        off: &OffFrame,
    ) -> PartSet<S> {
        PartSet::stood((kinds, StoodTo::BeJudged), before, edits, handed, off)
    }

    fn stood(
        (kinds, to): (&'static PartKinds<S>, StoodTo),
        before: Option<&PartSet<S>>,
        edits: NodeEdits<S>,
        (content, given): (&Content, Arc<S::Given>),
        off: &OffFrame,
    ) -> PartSet<S> {
        let mut nodes = before.map_or_else(OrdMap::new, |before| before.nodes.clone());
        for gone in &edits.gone {
            nodes.remove(gone);
        }
        let (mut changed, mut moved) = (BTreeSet::new(), Vec::new());
        for (key, rank, node) in edits.stand {
            match nodes.get(&key) {
                Some(was) if Arc::ptr_eq(&was.node, &node) && was.rank == rank => continue,
                Some(was) if Arc::ptr_eq(&was.node, &node) => moved.push(key),
                _ => _ = changed.insert(key),
            }
            nodes.insert(key, StoodNode { rank, node });
        }
        let mut work = BTreeMap::new();
        let was = before.map_or(content, |before| &before.content);
        let mut changing = Changing::<S> {
            content,
            off,
            to,
            change: ContentChange::between(content, was),
            given: &given,
            nodes: &nodes,
            changed: &changed,
            moved: &moved,
            gone: &edits.gone,
            states: Vec::new(),
            sums: Vec::new(),
            marks: Vec::new(),
        };
        for (turn, (name, kind)) in kinds.each(to).enumerate() {
            let was = before.and_then(|before| {
                let (state, told) = (before.states.get(turn)?, before.sums.get(turn)?);
                Some((state, told.clone()))
            });
            let (was, mut told) = was.unzip();
            let told = told.get_or_insert_default();
            let began = Instant::now();
            let after = kind.after(was, &changing, told);
            if began.elapsed() >= NOTED {
                timeline::since(format!("parts: {name}"), began);
            }
            changing.sums.push(std::mem::take(told));
            changing.states.push(after.state);
            changing.marks.push(after.mark);
            work.insert(name, after.work);
        }
        let Changing { states, sums, .. } = changing;
        PartSet {
            kinds,
            content: content.clone(),
            given,
            nodes,
            states,
            sums,
            work,
            to,
        }
    }

    /// Every part of the kind that covers any of `within`, in the scene's order.
    pub fn near<P: ScenePart<S>>(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &P)> {
        self.parts::<P>().near(within)
    }

    /// Every part of the kind, in the scene's order.
    pub fn every<P: ScenePart<S>>(&self) -> Vec<(PartKey<S::Key>, &P)> {
        self.parts::<P>().every()
    }

    /// Whether the scene brings anything of the kind.
    pub fn any<P: ScenePart<S>>(&self) -> bool {
        !self.parts::<P>().held.is_empty()
    }

    /// The parts of the kind as they stand now, for what outlives this set.
    pub fn held<P: ScenePart<S>>(&self) -> HeldParts<S, P> {
        HeldParts::of(self.parts::<P>().clone())
    }

    pub fn part<P: ScenePart<S>>(&self, key: PartKey<S::Key>) -> Option<&P> {
        self.brought::<P>(key.node).get(key.nth as usize)
    }

    /// What one node brings of the kind.
    pub fn brought<P: ScenePart<S>>(&self, node: S::Key) -> &[P] {
        self.parts::<P>().brought(node)
    }

    pub fn field<F: SceneField<S>>(&self) -> &F {
        self.seen().field()
    }

    pub fn setting<T: SceneSetting<S>>(&self) -> &T {
        self.seen().setting()
    }

    /// As [`PartSet::setting`], of one that stands only where the scene is judged: none where it isn't.
    pub fn setting_judged<T: SceneSetting<S>>(&self) -> Option<&T> {
        self.is_judged().then(|| self.setting())
    }

    fn is_judged(&self) -> bool {
        matches!(self.to, StoodTo::BeJudged)
    }

    /// The part at a place, made now where nobody looked there since it last changed.
    pub fn at<C: LazyPart<S>>(&self, at: C::At, off: &OffFrame) -> Arc<C> {
        let made = self
            .lazy::<C>()
            .made_at(at, self.seen(), (&self.content, off));
        made.part.clone()
    }

    /// The part at a place where it was made already, for a frame to draw what it has.
    pub fn at_hand<C: LazyPart<S>>(&self, at: C::At) -> Option<Arc<C>> {
        self.lazy::<C>().at_hand(at)
    }

    /// Has the parts at `places` at hand, made now where they aren't, for as long as what this hands
    /// back lives, however little their pool keeps.
    pub fn hold<C: LazyPart<S>>(&self, places: &[C::At], off: &OffFrame) -> AgedHold {
        let lazy = self.lazy::<C>();
        let hold = lazy.hold(places);
        let by = (&self.content, off);
        places
            .par_iter()
            .for_each(|&at| _ = lazy.made_at(at, self.seen(), by));
        hold
    }

    /// What is kept in memory of a kind of lazy part.
    pub fn all_at_hand<C: LazyPart<S>>(&self) -> PartsAtHand {
        self.lazy::<C>().all_at_hand()
    }

    /// Each value the parts tell of the whole scene, once and in order.
    pub fn summed<T: Summed>(&self) -> impl Iterator<Item = &T> {
        told(&self.sums).into_iter()
    }

    /// Those of [`PartSet::summed`] that lie in `range`, none of the others gone over.
    pub fn summed_in<T: Summed>(
        &self,
        range: impl RangeBounds<T> + Clone,
    ) -> impl Iterator<Item = &T> {
        told_in(&self.sums, range).into_iter()
    }

    pub fn node(&self, key: S::Key) -> Option<&Arc<S::Node>> {
        Some(&self.nodes.get(&key)?.node)
    }

    pub fn rank(&self, key: S::Key) -> Option<SceneRank> {
        Some(self.nodes.get(&key)?.rank)
    }

    pub fn given(&self) -> &S::Given {
        &self.given
    }

    /// What the parts were made of besides the nodes.
    pub fn content(&self) -> &Content {
        &self.content
    }

    /// Every node, in the scene's order.
    pub fn nodes(&self) -> Vec<(S::Key, &Arc<S::Node>)> {
        let mut nodes: Vec<_> = self.nodes.iter().collect();
        nodes.sort_unstable_by_key(|(key, stood)| (stood.rank, **key));
        let nodes = nodes.into_iter();
        nodes.map(|(key, stood)| (*key, &stood.node)).collect()
    }

    pub(super) fn nodes_since<T>(&self, was: Option<&PartSet<S>>) -> NodeEdits<T>
    where
        T: PartScene<Key = S::Key, Node = S::Node>,
    {
        let mut edits = NodeEdits::default();
        let none = OrdMap::new();
        for item in was.map_or(&none, |was| &was.nodes).diff(&self.nodes) {
            match item {
                DiffItem::Remove(key, _) => edits.gone.push(*key),
                DiffItem::Add(key, now)
                | DiffItem::Update {
                    new: (key, now), ..
                } => {
                    edits.stand.push((*key, now.rank, now.node.clone()));
                }
            }
        }
        edits
    }

    /// The kinds that would stand otherwise had every part been made just now: none, for as long as
    /// each is made of nothing but what it asks for.
    pub fn stale(&self, off: &OffFrame) -> Vec<&'static str> {
        let nodes = self.nodes.iter();
        let edits = NodeEdits {
            gone: Vec::new(),
            stand: nodes
                .map(|(key, stood)| (*key, stood.rank, stood.node.clone()))
                .collect(),
        };
        let handed = (&self.content, self.given.clone());
        let anew = PartSet::stood((self.kinds, self.to), None, edits, handed, off);
        let kinds = self.kinds.each(self.to).zip(&self.states);
        kinds
            .filter(|((_, kind), stands)| kind.is_stale(stands.as_ref(), &anew, off))
            .map(|((name, _), _)| name)
            .collect()
    }

    /// What the change that led here cost each kind, by its name.
    pub fn work(&self) -> &BTreeMap<&'static str, KindWork> {
        &self.work
    }

    pub(super) fn parts<P: ScenePart<S>>(&self) -> &PartsOf<S, P> {
        self.seen().parts()
    }

    fn lazy<C: LazyPart<S>>(&self) -> &LazyParts<S, C> {
        self.seen().lazy()
    }

    fn seen(&self) -> Seen<'_, S> {
        Seen {
            states: &self.states,
            given: &self.given,
        }
    }
}

impl<S: PartScene> Clone for PartSet<S> {
    fn clone(&self) -> PartSet<S> {
        PartSet {
            kinds: self.kinds,
            content: self.content.clone(),
            given: self.given.clone(),
            nodes: self.nodes.clone(),
            states: self.states.clone(),
            sums: self.sums.clone(),
            work: self.work.clone(),
            to: self.to,
        }
    }
}

/// A set between what stood and what will.
pub(super) struct Changing<'a, S: PartScene> {
    pub content: &'a Content,
    pub off: &'a OffFrame,
    to: StoodTo,
    change: ContentChange<'a>,
    pub given: &'a S::Given,
    nodes: &'a OrdMap<S::Key, StoodNode<S>>,
    changed: &'a BTreeSet<S::Key>,
    moved: &'a [S::Key],
    gone: &'a [S::Key],
    /// The kinds made so far, and what changed of each.
    pub states: Vec<Arc<Stands>>,
    pub sums: Vec<PartSums>,
    pub marks: Vec<Mark<S::Key>>,
}

impl<S: PartScene> Changing<'_, S> {
    pub fn content_changed(&self, ask: &ContentAsk) -> bool {
        self.change.answers_otherwise(ask)
    }
}

/// The parts of a kind.
pub(super) struct PartsOf<S: PartScene, P> {
    pub held: OrdMap<S::Key, Brought<P>>,
    lie: Places<PartKey<S::Key>>,
    named: OrdMap<PartName, OrdSet<PartKey<S::Key>>>,
    asked: AskIndex<S::Key>,
}

/// What a node brings of a kind. Two are alike when they are the very same, which is how what two
/// sets don't share is told.
pub(super) struct Brought<P> {
    rank: SceneRank,
    pub parts: Arc<Vec<P>>,
}

impl<P> Brought<P> {
    pub fn ranks_as(&self, other: &Brought<P>) -> bool {
        self.rank == other.rank
    }
}

impl<P> Clone for Brought<P> {
    fn clone(&self) -> Brought<P> {
        Brought {
            rank: self.rank,
            parts: self.parts.clone(),
        }
    }
}

impl<P> PartialEq for Brought<P> {
    fn eq(&self, other: &Brought<P>) -> bool {
        self.rank == other.rank && Arc::ptr_eq(&self.parts, &other.parts)
    }
}

impl<S: PartScene, P> Clone for PartsOf<S, P> {
    fn clone(&self) -> PartsOf<S, P> {
        PartsOf {
            held: self.held.clone(),
            lie: self.lie.clone(),
            named: self.named.clone(),
            asked: self.asked.clone(),
        }
    }
}

impl<S: PartScene, P> Default for PartsOf<S, P> {
    fn default() -> PartsOf<S, P> {
        PartsOf {
            held: OrdMap::new(),
            lie: Places::default(),
            named: OrdMap::new(),
            asked: AskIndex::default(),
        }
    }
}

impl<S: PartScene, P: ScenePart<S>> PartsOf<S, P> {
    pub fn after(
        was: Option<&PartsOf<S, P>>,
        changing: &Changing<S>,
        sums: &mut PartSums,
    ) -> (PartsOf<S, P>, Mark<S::Key>, KindWork) {
        let mut parts = was.cloned().unwrap_or_default();
        let (mut again, compared) = parts
            .asked
            .asked_for_change(&changing.change, &changing.marks);
        for (kind, mark) in changing.marks.iter().enumerate() {
            again.extend(parts.asked.asked_of_own(kind, &mark.nodes));
        }
        match was {
            Some(_) => again.extend(changing.changed),
            // The kind didn't stand, though what it is made of may have.
            None => again.extend(changing.nodes.keys()),
        }
        let again: Vec<(S::Key, &StoodNode<S>)> = (again.into_iter())
            .filter_map(|key| Some((key, changing.nodes.get(&key)?)))
            .collect();
        let seen = changing.seen();
        let made: Vec<(Vec<P>, (Asks, usize))> = (again.par_iter())
            .map_init(
                || changing.content.recorded(),
                |(content, record), (key, stood)| {
                    let asking = Asking::<S, P>::of(seen, Some(*key), content, changing.off);
                    let made = P::of(&stood.node, &asking);
                    (made, asking.told(record))
                },
            )
            .collect();

        let mut putting = Putting::<S> {
            mark: Mark::default(),
            places: Vec::new(),
            work: KindWork {
                nodes: changing.nodes.len(),
                compared,
                ..KindWork::default()
            },
            sums,
        };
        for &gone in changing.gone {
            parts.asked.take(gone);
            parts.put(gone, None, &mut putting);
        }
        for key in changing.moved {
            if let (Some(was), Some(stood)) = (parts.held.get(key), changing.nodes.get(key)) {
                let moved = Brought {
                    rank: stood.rank,
                    parts: was.parts.clone(),
                };
                parts.put(*key, Some(moved), &mut putting);
            }
        }
        // Most nodes ask for the very same: of themselves and of the scene, and nothing of a place.
        let mut alike: BTreeMap<Box<[AskedThing]>, Arc<Asks>> = BTreeMap::new();
        for ((key, stood), (made, (asks, found))) in again.into_iter().zip(made) {
            putting.work.made += 1;
            putting.work.asked += asks.things.len() + asks.places.len();
            putting.work.found += found;
            let asks = match alike.get(&asks.things).filter(|_| asks.places.is_empty()) {
                Some(alike) => alike.clone(),
                None => {
                    let asks = Arc::new(asks);
                    if asks.places.is_empty() {
                        alike.insert(asks.things.clone(), asks.clone());
                    }
                    asks
                }
            };
            parts.asked.put(key, asks);
            let brought = (!made.is_empty()).then(|| Brought {
                rank: stood.rank,
                parts: Arc::new(made),
            });
            parts.put(key, brought, &mut putting);
        }
        let mark = Mark {
            places: putting.places.into(),
            ..putting.mark
        };
        (parts, mark, putting.work)
    }

    /// Whether every node brings the same in both, at the same place in the scene's order.
    pub fn stands_as(&self, other: &PartsOf<S, P>) -> bool {
        let same = |(node, brought): (&S::Key, &Brought<P>)| {
            let others = other.held.get(node);
            others.is_some_and(|others| {
                brought.ranks_as(others) && brought.parts.as_slice() == others.parts.as_slice()
            })
        };
        self.held.len() == other.held.len() && self.held.iter().all(same)
    }

    /// Holds what `node` brings now in place of what it brought, telling where the two differ.
    fn put(&mut self, node: S::Key, now: Option<Brought<P>>, putting: &mut Putting<S>) {
        let was = self.held.get(&node).cloned();
        let same_rank = was.as_ref().map(|was| was.rank) == now.as_ref().map(|now| now.rank);
        let parts_of = |brought: &Option<Brought<P>>| {
            let parts = brought.as_ref().map(|brought| brought.parts.clone());
            parts.unwrap_or_default()
        };
        let (gone, come) = (parts_of(&was), parts_of(&now));
        let changed = putting.work.changed;
        for nth in 0..gone.len().max(come.len()) {
            let (gone, come) = (gone.get(nth), come.get(nth));
            if same_rank && gone == come {
                continue;
            }
            putting.work.changed += 1;
            let key = PartKey {
                node,
                nth: nth as u32,
            };
            for (part, comes) in [(gone, false), (come, true)] {
                let Some(part) = part else {
                    continue;
                };
                let mut tally = PartTally {
                    sums: putting.sums,
                    comes,
                };
                part.tally(key, &mut tally);
                if let Some(name) = part.goes_by() {
                    putting.mark.names.insert(name);
                    let mut named = self.named.remove(&name).unwrap_or_default();
                    if comes {
                        named.insert(key);
                    } else {
                        named.remove(&key);
                    }
                    if !named.is_empty() {
                        self.named.insert(name, named);
                    }
                }
                let Some(covers) = part.covers() else {
                    putting.mark.nowhere = true;
                    continue;
                };
                putting.places.push(covers);
                if comes {
                    self.lie.put(key, covers);
                } else {
                    self.lie.take(key, covers);
                }
            }
        }
        if putting.work.changed == changed {
            return;
        }
        putting.mark.nodes.push(node);
        match now {
            Some(now) => _ = self.held.insert(node, now),
            None => _ = self.held.remove(&node),
        }
    }

    pub fn brought(&self, node: S::Key) -> &[P] {
        let brought = self.held.get(&node);
        brought.map_or(&[], |brought| brought.parts.as_slice())
    }

    pub fn near(&self, within: Rect<Meters>) -> Vec<(PartKey<S::Key>, &P)> {
        let lies = |part: &P| part.covers().is_some_and(|covers| meet(covers, within));
        self.in_order(self.lie.within(within), lies)
    }

    pub fn named(&self, name: PartName) -> Vec<(PartKey<S::Key>, &P)> {
        let named = self.named.get(&name).into_iter().flatten();
        self.in_order(named.copied(), |_| true)
    }

    /// The parts of `keys` that are `among` those asked for, in the scene's order.
    fn in_order(
        &self,
        keys: impl IntoIterator<Item = PartKey<S::Key>>,
        among: impl Fn(&P) -> bool,
    ) -> Vec<(PartKey<S::Key>, &P)> {
        let mut parts: Vec<(SceneRank, PartKey<S::Key>, &P)> = (keys.into_iter())
            .filter_map(|key| {
                let brought = self.held.get(&key.node)?;
                let part = brought.parts.get(key.nth as usize)?;
                among(part).then_some((brought.rank, key, part))
            })
            .collect();
        parts.sort_unstable_by_key(|(rank, key, _)| (*rank, *key));
        parts
            .into_iter()
            .map(|(_, key, part)| (key, part))
            .collect()
    }

    /// Where `node` stands in the scene's order, while it brings any of the kind.
    pub fn rank(&self, node: S::Key) -> Option<SceneRank> {
        Some(self.held.get(&node)?.rank)
    }

    pub fn every(&self) -> Vec<(PartKey<S::Key>, &P)> {
        let mut held: Vec<(&S::Key, &Brought<P>)> = self.held.iter().collect();
        held.sort_unstable_by_key(|(node, brought)| (brought.rank, **node));
        let held = held.into_iter();
        held.flat_map(|(node, brought)| numbered(*node, &brought.parts))
            .collect()
    }
}

/// What is kept in memory of a kind of lazy part: how many parts, the bytes they take, and how many
/// places someone holds, whose parts stay however long nobody asks about them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartsAtHand {
    pub parts: usize,
    pub bytes: Bytes,
    pub held: usize,
}

/// `parts`, each with its key as one that `node` brings.
pub(super) fn numbered<K: Copy, P>(node: K, parts: &[P]) -> impl Iterator<Item = (PartKey<K>, &P)> {
    let keys = (0..).map(move |nth| PartKey { node, nth });
    keys.zip(parts)
}

struct Putting<'s, S: PartScene> {
    mark: Mark<S::Key>,
    places: Vec<Rect<Meters>>,
    work: KindWork,
    sums: &'s mut PartSums,
}

/// The parts of a kind that were looked at since they last changed, as far as their pool keeps them.
pub(super) struct LazyParts<S: PartScene, C: LazyPart<S>> {
    kept: Arc<Aged<C::At, MadeAt<C>>>,
    making: Mutex<Makings<C::At, C>>,
    filed: RwLock<FiledAsks<C::At>>,
}

/// What the parts kept of a kind asked for, so that a change is held against what it meets of that alone.
#[derive(Clone)]
struct FiledAsks<At> {
    asked: AskIndex<At>,
    /// The places the parts of a node rest on. What was asked there stays filed for as long as the part
    /// would stand: also where the pool has let go of the part itself.
    rested_on: OrdSet<At>,
}

impl<At> Default for FiledAsks<At> {
    fn default() -> FiledAsks<At> {
        FiledAsks {
            asked: AskIndex::default(),
            rested_on: OrdSet::new(),
        }
    }
}

impl<At: SceneKey> FiledAsks<At> {
    /// Lets go of what nobody rests on and `is_kept` no more, once that is the most of what is filed.
    fn tidy(&mut self, kept: usize, is_kept: impl Fn(At) -> bool) {
        const FEW: usize = 64;
        if self.asked.many() <= 2 * (kept + self.rested_on.len()) + FEW {
            return;
        }
        let gone = self.asked.askers();
        let gone = gone.filter(|at| !self.rested_on.contains(at) && !is_kept(*at));
        for at in gone.collect::<Vec<_>>() {
            self.asked.take(at);
        }
    }
}

/// The parts being made, each of which whoever else asks for it waits for.
type Makings<At, C> = BTreeMap<At, Arc<OnceLock<Arc<MadeAt<C>>>>>;

/// A part of a place, and all it asked for.
pub(super) struct MadeAt<C> {
    pub part: Arc<C>,
    pub asks: Arc<Asks>,
    bytes: Taken,
}

impl<C: Send + Sync + 'static> Kept for MadeAt<C> {
    fn bytes(&self) -> Bytes {
        self.bytes.bytes()
    }
}

/// The lazy parts of a kind after a change.
pub(super) struct LazyAfter<S: PartScene, C: LazyPart<S>> {
    /// Those that still stand.
    pub parts: LazyParts<S, C>,
    /// How many went, or came out another where they were made again.
    pub changed: usize,
    /// How many were made again, as something rests on them.
    pub made: usize,
    /// How many of the things they asked for were held against what changed.
    pub compared: usize,
    /// The middle of every one something rests on that came out another, or that its pool had let go of,
    /// so that nobody can tell.
    pub otherwise: Vec<Pos<Meters>>,
}

impl<S: PartScene, C: LazyPart<S>> LazyParts<S, C> {
    pub fn after(was: Option<&LazyParts<S, C>>, changing: &Changing<S>) -> LazyAfter<S, C> {
        let Some(was) = was else {
            let none = LazyParts {
                kept: Aged::new(C::AGES),
                making: Mutex::default(),
                filed: RwLock::default(),
            };
            return LazyAfter {
                parts: none,
                changed: 0,
                made: 0,
                compared: 0,
                otherwise: Vec::new(),
            };
        };
        let filed = was.filed.read();
        let mut filed = filed.unwrap_or_else(PoisonError::into_inner).clone();
        let (gone, compared) = filed
            .asked
            .asked_for_change(&changing.change, &changing.marks);
        let went = gone.iter().filter(|&&at| was.kept.contains(at)).count();
        // Whatever is made of what was while this is told apart isn't filed here, and doesn't stand.
        let stands = |at| filed.asked.holds(at) && !gone.contains(&at);
        let kept = was.kept.fork(stands);
        let mut rested_on = Vec::new();
        for at in gone {
            filed.asked.take(at);
            if filed.rested_on.remove(&at).is_some() {
                rested_on.push(at);
            }
        }
        let parts = LazyParts {
            kept,
            making: Mutex::default(),
            filed: RwLock::new(filed),
        };
        // Only what a scene is judged by rests on a part of a place.
        let is_told = matches!(changing.to, StoodTo::BeJudged);
        let by = (changing.content, changing.off);
        let again: Vec<Option<bool>> = (rested_on.par_iter())
            .map(|&at| {
                let was = was.kept.get(at).filter(|_| is_told)?;
                let made = parts.make(at, changing.seen(), by);
                parts.rest_on(at, &made.asks);
                Some(made.part == was.part)
            })
            .collect();
        let otherwise = (rested_on.iter().zip(&again))
            .filter(|(_, alike)| **alike != Some(true))
            .map(|(&at, _)| C::middle(at));
        LazyAfter {
            otherwise: otherwise.collect(),
            parts,
            changed: went - again.iter().filter(|alike| **alike == Some(true)).count(),
            made: again.iter().flatten().count(),
            compared,
        }
    }

    /// Notes that parts of a node rest on the one at `at`, which asked for `asks`.
    pub fn rest_on(&self, at: C::At, asks: &Arc<Asks>) {
        let filed = self.filed.read();
        let known = filed.unwrap_or_else(PoisonError::into_inner);
        if known.rested_on.contains(&at) {
            return;
        }
        drop(known);
        let mut filed = self.filed_now();
        filed.rested_on.insert(at);
        filed.asked.put(at, asks.clone());
    }

    /// Every part at hand.
    pub fn at_hands(&self) -> Vec<(C::At, Arc<C>)> {
        let every = self.kept.every().into_iter();
        every.map(|(at, made)| (at, made.part.clone())).collect()
    }

    fn at_hand(&self, at: C::At) -> Option<Arc<C>> {
        Some(self.kept.get(at)?.part.clone())
    }

    fn all_at_hand(&self) -> PartsAtHand {
        PartsAtHand {
            parts: self.kept.len(),
            bytes: self.kept.bytes(),
            held: self.kept.held(),
        }
    }

    fn hold(&self, places: &[C::At]) -> AgedHold {
        self.kept.hold(places.iter().copied())
    }

    /// The part at a place, made now where it isn't at hand.
    pub(super) fn made_at(
        &self,
        at: C::At,
        seen: Seen<S>,
        by: (&Content, &OffFrame),
    ) -> Arc<MadeAt<C>> {
        if let Some(made) = self.kept.get(at) {
            return made;
        }
        // A thread of a pool that waited could be the very one whose work the maker waits for.
        if rayon::current_thread_index().is_some() {
            return self.make(at, seen, by);
        }
        let making = self.making().entry(at).or_default().clone();
        let made = making.get_or_init(|| {
            let made = self.kept.get(at);
            made.unwrap_or_else(|| self.make(at, seen, by))
        });
        self.making().remove(&at);
        made.clone()
    }

    fn make(
        &self,
        at: C::At,
        seen: Seen<S>,
        (content, off): (&Content, &OffFrame),
    ) -> Arc<MadeAt<C>> {
        let (content, record) = content.recorded();
        let asking = Asking::<S, C>::of(seen, None, &content, off);
        let part = Arc::new(C::of(at, &asking));
        let (asks, _) = asking.told(&record);
        let made = Arc::new(MadeAt {
            bytes: C::AGES.take(Bytes(part.bytes().0 + asks.bytes().0)),
            part,
            asks: Arc::new(asks),
        });
        let mut filed = self.filed_now();
        filed.asked.put(at, made.asks.clone());
        self.kept.insert(at, made.clone());
        filed.tidy(self.kept.len(), |at| self.kept.contains(at));
        made
    }

    fn filed_now(&self) -> RwLockWriteGuard<'_, FiledAsks<C::At>> {
        self.filed.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn making(&self) -> MutexGuard<'_, Makings<C::At, C>> {
        self.making.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
