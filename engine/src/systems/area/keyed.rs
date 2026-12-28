//! Which node of a scene is which from one standing of it to the next.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::sync::Arc;

use imbl::ordmap::DiffItem;
use imbl::{OrdMap, Vector};
use rayon::prelude::*;

use super::{AreaModule, SceneNode};
use crate::core::content::text::REF;
use crate::core::content::{Content, ContentScope, with_content};
use crate::core::parts::{NodeEdits, PartScene, SceneRank};

/// What a module node of a scene goes by for as long as it stands: through every edit of it where
/// it is, and wherever it is moved to. A scene opened gives them in its order, so whoever opens the
/// same files gives the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneNodeKey(pub u32);

/// The module nodes of a scene, each with its key. What follows from an edit shares all the edit left
/// as it was.
#[derive(Clone, Default)]
pub struct KeyedNodes {
    /// The scene they are of, as it was read.
    scene: Arc<Vec<SceneNode>>,
    nodes: OrdMap<SceneNodeKey, KeyedNode>,
    paths: NodePaths,
    /// In the scene's order.
    order: Vector<SceneNodeKey>,
    /// The key the next node that comes is given.
    next: u32,
    /// How many nodes were looked into to tell them from those they came after.
    looked_into: usize,
}

/// The pointer in a scene that each of its module nodes is at. A node that comes or goes moves that of
/// every one after it, so nothing that is kept from one scene to the next holds one.
pub type NodePaths = OrdMap<SceneNodeKey, Arc<str>>;

#[derive(Clone)]
pub struct KeyedNode {
    pub rank: SceneRank,
    module: Arc<AreaModule>,
}

/// Two are alike when they are the very same node, standing in the same place among the others.
impl PartialEq for KeyedNode {
    fn eq(&self, other: &KeyedNode) -> bool {
        self.rank == other.rank && Arc::ptr_eq(&self.module, &other.module)
    }
}

/// How far apart the ranks of neighbours are given, so many can come between two before any has to
/// be ranked anew.
const RANK_GAP: u64 = 1 << 32;

impl KeyedNodes {
    /// The nodes of `scene`, read among the files of `content`, those that were among these by the
    /// keys they had. What stands where it stood and is another module now is the same node, edited.
    pub fn after(&self, content: &Content, scene: &Arc<Vec<SceneNode>>) -> KeyedNodes {
        let mut keyed = KeyedNodes {
            scene: scene.clone(),
            looked_into: 0,
            ..self.clone()
        };
        if Arc::ptr_eq(&self.scene, scene) {
            return keyed;
        }
        let mut runs = runs_apart(&self.scene, scene);
        let was = |run: &Run| (run.from..run.from + run.gone).map(|at| self.order[at]);
        let was: Vec<SceneNodeKey> = runs.iter().flat_map(was).collect();
        keyed.looked_into = was.len() + runs.iter().map(|run| run.come.len()).sum::<usize>();
        self.take_alike(content, &was, &mut runs);
        let mut keys = keyed.keys_of(&was, &runs);
        for key in &was {
            keyed.nodes.remove(key);
            keyed.paths.remove(key);
        }
        let mut ranked = true;
        // From the last, so that each of those before is still where it was.
        for run in runs.into_iter().rev() {
            let keys = keys.split_off(keys.len() - run.come.len());
            let rest = keyed.order.split_off(run.from).split_off(run.gone);
            let rank = |key: &SceneNodeKey| Some(self.nodes.get(key)?.rank.0);
            let low = keyed.order.last().and_then(rank).unwrap_or(0);
            let ranks = ranks_between(
                keys.iter().map(rank).collect(),
                (low, rest.front().and_then(rank)),
            );
            ranked &= ranks.is_some();
            let ranks = ranks.unwrap_or_else(|| vec![0; keys.len()]);
            let come = keys.iter().zip(ranks).zip(run.come);
            for ((key, rank), (pointer, module)) in come {
                let node = KeyedNode {
                    rank: SceneRank(rank, 0),
                    module,
                };
                keyed.paths.insert(*key, pointer);
                keyed.nodes.insert(*key, node);
            }
            keyed.order.extend(keys);
            keyed.order.append(rest);
        }
        if !ranked {
            for (key, nth) in keyed.order.iter().zip(1..) {
                let node = keyed.nodes.get_mut(key).expect("a node in order stands");
                node.rank = SceneRank(nth * RANK_GAP, 0);
            }
        }
        keyed
    }

    /// Has each of what comes in `runs` that was read again and says just what one of these at `was`
    /// said be that very one, as it is in a scene that was edited where it stood: both told by how they
    /// are written among the files of `content`, which names every thing apart that they name apart.
    fn take_alike(&self, content: &Content, was: &[SceneNodeKey], runs: &mut [Run]) {
        let comes = runs.iter().flat_map(|run| &run.come);
        let comes: HashSet<*const AreaModule> =
            comes.map(|(_, module)| Arc::as_ptr(module)).collect();
        let stood = was.iter().map(|key| &self.nodes[key].module);
        let (kept, left): (Vec<_>, Vec<_>) =
            stood.partition(|module| comes.contains(&Arc::as_ptr(module)));
        let kept: HashSet<*const AreaModule> = kept.into_iter().map(Arc::as_ptr).collect();
        let read = (runs.iter_mut().flat_map(|run| &mut run.come))
            .map(|(_, module)| module)
            .filter(|module| !kept.contains(&Arc::as_ptr(module)));
        let read: Vec<&mut Arc<AreaModule>> = read.collect();
        if left.is_empty() || read.is_empty() {
            return;
        }
        let left: HashMap<String, &Arc<AreaModule>> = left
            .into_par_iter()
            .filter_map(|module| Some((written(content, module)?, module)))
            .collect();
        read.into_par_iter().for_each(|module| {
            let was = written(content, module).and_then(|written| left.get(&written));
            if let Some(was) = was {
                *module = (*was).clone();
            }
        });
    }

    /// The keys of all that comes in `runs`, which stands in place of the nodes `was`.
    fn keys_of(&mut self, was: &[SceneNodeKey], runs: &[Run]) -> Vec<SceneNodeKey> {
        let mut left: HashMap<*const AreaModule, VecDeque<SceneNodeKey>> = HashMap::new();
        for key in was {
            let of = left
                .entry(Arc::as_ptr(&self.nodes[key].module))
                .or_default();
            of.push_back(*key);
        }
        let take = |(_, module): &(Arc<str>, Arc<AreaModule>)| {
            left.get_mut(&Arc::as_ptr(module))?.pop_front()
        };
        let come = runs.iter().flat_map(|run| &run.come);
        let known: Vec<Option<SceneNodeKey>> = come.map(take).collect();
        let left: HashSet<SceneNodeKey> = left.into_values().flatten().collect();
        let edited = was.iter().filter(|key| left.contains(key));
        let edited: Vec<SceneNodeKey> = edited.copied().collect();
        let new = known.iter().filter(|key| key.is_none()).count();
        let mut edited = (edited.len() == new)
            .then_some(edited)
            .into_iter()
            .flatten();
        let keys = known.into_iter().map(|key| {
            key.or_else(|| edited.next()).unwrap_or_else(|| {
                self.next += 1;
                SceneNodeKey(self.next - 1)
            })
        });
        keys.collect()
    }

    /// The key of each node, in the scene's order.
    pub fn in_order(&self) -> impl Iterator<Item = SceneNodeKey> {
        self.order.iter().copied()
    }

    /// Where in the scene each of them is.
    pub fn paths(&self) -> &NodePaths {
        &self.paths
    }

    /// Every node that is otherwise than it `was`, stands at another place among the others, came or went.
    pub fn apart<'n>(&'n self, was: &'n KeyedNodes) -> impl Iterator<Item = SceneNodeKey> + 'n {
        was.nodes.diff(&self.nodes).map(|apart| match apart {
            DiffItem::Add(key, _) | DiffItem::Remove(key, _) => *key,
            DiffItem::Update { new: (key, _), .. } => *key,
        })
    }

    /// What leads from the nodes `was` to these.
    pub fn edits_since<S>(&self, was: &KeyedNodes) -> NodeEdits<S>
    where
        S: PartScene<Key = SceneNodeKey, Node = AreaModule>,
    {
        let mut edits = NodeEdits::default();
        for key in self.apart(was) {
            match self.nodes.get(&key) {
                Some(node) => edits.stand.push((key, node.rank, node.module.clone())),
                None => edits.gone.push(key),
            }
        }
        edits
    }

    /// How many nodes were looked into to tell these from those they came after.
    pub fn looked_into(&self) -> usize {
        self.looked_into
    }
}

/// Nodes that come in a scene in place of others next to one another in it.
struct Run {
    /// How many module nodes that stand on lie before it, and how many those of the scene before it
    /// has in its place.
    from: usize,
    gone: usize,
    come: Vec<(Arc<str>, Arc<AreaModule>)>,
}

/// Where the module nodes of the scene `now` are otherwise than those at the same pointers of the scene
/// it `was`. Each node costs a look at which module it is and no more.
fn runs_apart(was: &[SceneNode], now: &[SceneNode]) -> Vec<Run> {
    let mut comparing = Comparing::default();
    comparing.compare((was, now), None);
    comparing.runs
}

#[derive(Default)]
struct Comparing {
    runs: Vec<Run>,
    /// How many module nodes of the scene before were met.
    met: usize,
    /// Whether the last node met is part of the last run.
    runs_on: bool,
}

impl Comparing {
    fn compare(&mut self, (was, now): (&[SceneNode], &[SceneNode]), within: Option<&Held>) {
        for index in 0..was.len().max(now.len()) {
            let held = Held { within, index };
            match (was.get(index), now.get(index)) {
                (Some(SceneNode::Module(was)), Some(SceneNode::Module(now)))
                    if Arc::ptr_eq(was, now) =>
                {
                    self.met += 1;
                    self.runs_on = false;
                }
                (Some(SceneNode::Group(was)), Some(SceneNode::Group(now))) => {
                    self.compare((&was.children, &now.children), Some(&held));
                }
                (was, now) => {
                    self.goes(was);
                    self.comes(now, &held);
                }
            }
        }
    }

    fn goes(&mut self, was: Option<&SceneNode>) {
        match was {
            Some(SceneNode::Module(_)) => {
                self.run().gone += 1;
                self.met += 1;
            }
            Some(SceneNode::Group(group)) => {
                (group.children.iter()).for_each(|child| self.goes(Some(child)));
            }
            None => {}
        }
    }

    fn comes(&mut self, now: Option<&SceneNode>, held: &Held) {
        match now {
            Some(SceneNode::Module(module)) => {
                let come = (held.pointer().into(), module.clone());
                self.run().come.push(come);
            }
            Some(SceneNode::Group(group)) => {
                for (index, child) in group.children.iter().enumerate() {
                    let within = Some(held);
                    self.comes(Some(child), &Held { within, index });
                }
            }
            None => {}
        }
    }

    /// The run the nodes being met are part of.
    fn run(&mut self) -> &mut Run {
        if !self.runs_on {
            self.runs_on = true;
            self.runs.push(Run {
                from: self.met,
                gone: 0,
                come: Vec::new(),
            });
        }
        self.runs.last_mut().expect("the run just begun")
    }
}

/// Where a node is held: at a place among the children of another, or of the scene.
struct Held<'a> {
    within: Option<&'a Held<'a>>,
    index: usize,
}

impl Held<'_> {
    fn pointer(&self) -> String {
        let mut pointer = match self.within {
            Some(within) => within.pointer() + "/children",
            None => String::new(),
        };
        write!(pointer, "/{}", self.index).expect("a string takes all that is written");
        pointer
    }
}

/// How `module` is written among the files of `content`, where that tells all it says: none for one
/// that names something they don't hold, or whose words refer to a thing, as they are read with the
/// name it had.
fn written(content: &Content, module: &AreaModule) -> Option<String> {
    let written = || serde_json::to_string(module).ok();
    let (written, _) = with_content(ContentScope::of(content), written);
    written.filter(|written| !written.contains(&format!("<{REF}>")))
}

/// A rank for each of as many nodes as `had` tells the ranks of, rising between `low` and `high`: the
/// one it had for as many as can keep it, since a node ranked otherwise is one that changed. None where
/// there is no room between two that keep theirs.
fn ranks_between(had: Vec<Option<u64>>, (low, high): (u64, Option<u64>)) -> Option<Vec<u64>> {
    // One that comes from elsewhere in the scene had a rank of there.
    let is_between = |rank: &u64| *rank > low && high.is_none_or(|high| *rank < high);
    let had: Vec<Option<u64>> = (had.into_iter())
        .map(|rank| rank.filter(is_between))
        .collect();
    let keep = longest_rising(&had);
    let mut ranks = Vec::with_capacity(had.len());
    let (mut from, mut at) = (low, 0);
    while at < had.len() {
        if keep[at] {
            from = had[at]?;
            ranks.push(from);
            at += 1;
            continue;
        }
        let between = keep[at..].iter().take_while(|keep| !**keep).count();
        let to = had.get(at + between).copied().flatten().or(high);
        let to = to.unwrap_or(from + (between as u64 + 1) * RANK_GAP);
        let step = (to - from) / (between as u64 + 1);
        if step == 0 {
            return None;
        }
        ranks.extend((1..=between as u64).map(|nth| from + nth * step));
        from += between as u64 * step;
        at += between;
    }
    Some(ranks)
}

/// Which of `ranks` to keep for the most of them to rise from each to the next.
fn longest_rising(ranks: &[Option<u64>]) -> Vec<bool> {
    // The place of the lowest rank a run of each length ends on, and what comes before each in its
    // run.
    let (mut ends, mut before) = (Vec::<usize>::new(), vec![None; ranks.len()]);
    for (at, rank) in ranks.iter().enumerate() {
        if rank.is_none() {
            continue;
        }
        let length = ends.partition_point(|&end| ranks[end] < *rank);
        before[at] = length.checked_sub(1).map(|shorter| ends[shorter]);
        if length == ends.len() {
            ends.push(at);
        } else {
            ends[length] = at;
        }
    }
    let mut keep = vec![false; ranks.len()];
    let mut at = ends.last().copied();
    while let Some(kept) = at {
        keep[kept] = true;
        at = before[kept];
    }
    keep
}
