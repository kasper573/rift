//! Which node of a scene is which from one standing of it to the next.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use rayon::prelude::*;

use super::{AreaModule, SceneNode, scene};
use crate::core::content::text::REF;
use crate::core::content::{Content, ContentScope, with_content};
use crate::core::parts::{NodeEdits, PartScene, SceneRank};

/// What a module node of a scene goes by for as long as it stands: through every edit of it where
/// it is, and wherever it is moved to. A scene opened gives them in its order, so whoever opens the
/// same files gives the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneNodeKey(pub u32);

/// The module nodes of a scene, each with its key, in the scene's order.
#[derive(Clone, Default)]
pub struct KeyedNodes {
    nodes: Vec<KeyedNode>,
    /// The pointer in the scene each is at.
    pointers: Vec<String>,
    /// The key the next node that comes is given.
    next: u32,
}

#[derive(Clone)]
struct KeyedNode {
    key: SceneNodeKey,
    rank: SceneRank,
    module: Arc<AreaModule>,
}

/// How far apart the ranks of neighbours are given, so many can come between two before any has to
/// be ranked anew.
const RANK_GAP: u64 = 1 << 32;

impl KeyedNodes {
    /// The nodes of `scene`, read among the files of `content`, those that were among these by the
    /// keys they had. What stands where it stood and is another module now is the same node, edited.
    pub fn after(&self, content: &Content, scene: &[SceneNode]) -> KeyedNodes {
        let (mut now, mut pointers) = (Vec::new(), Vec::new());
        scene::walk(scene, &mut |pointer, node, _| {
            if let SceneNode::Module(module) = node {
                now.push(module.clone());
                pointers.push(pointer.to_owned());
            }
        });
        self.take_alike(content, &mut now);
        let alike = |(was, now): &(&KeyedNode, &Arc<AreaModule>)| Arc::ptr_eq(&was.module, now);
        let before = self.nodes.iter().zip(&now).take_while(alike).count();
        let (was, come) = (&self.nodes[before..], &now[before..]);
        let after = was
            .iter()
            .rev()
            .zip(come.iter().rev())
            .take_while(alike)
            .count();
        let (was, come) = (&was[..was.len() - after], &come[..come.len() - after]);

        let mut keyed = KeyedNodes {
            nodes: self.nodes[..before].to_vec(),
            pointers,
            next: self.next,
        };
        let keys = keyed.keys_of(was, come);
        let low = keyed.nodes.last().map_or(0, |node| node.rank.0);
        let rest = &self.nodes[self.nodes.len() - after..];
        let high = rest.first().map(|node| node.rank.0);
        let ranks = ranks_between(was, &keys, (low, high));
        let ranked = ranks.is_some();
        let ranks = ranks.unwrap_or_else(|| vec![0; come.len()]);
        let come = keys.into_iter().zip(ranks).zip(come);
        keyed
            .nodes
            .extend(come.map(|((key, rank), module)| KeyedNode {
                key,
                rank: SceneRank(rank, 0),
                module: module.clone(),
            }));
        keyed.nodes.extend_from_slice(rest);
        if !ranked {
            for (node, rank) in keyed.nodes.iter_mut().zip(1..) {
                node.rank = SceneRank(rank * RANK_GAP, 0);
            }
        }
        keyed
    }

    /// Has each of `now` that was read again and says just what one of these said be that very one, as
    /// it is in a scene that was edited where it stood: both told by how they are written among the
    /// files of `content`, which names every thing apart that they name apart.
    fn take_alike(&self, content: &Content, now: &mut [Arc<AreaModule>]) {
        let stands: HashSet<*const AreaModule> = now.iter().map(Arc::as_ptr).collect();
        let stood = self.nodes.iter().map(|node| &node.module);
        let (kept, left): (Vec<_>, Vec<_>) =
            stood.partition(|module| stands.contains(&Arc::as_ptr(module)));
        if left.is_empty() {
            return;
        }
        let kept: HashSet<*const AreaModule> = kept.into_iter().map(Arc::as_ptr).collect();
        let read = now
            .iter_mut()
            .filter(|module| !kept.contains(&Arc::as_ptr(module)));
        let read: Vec<&mut Arc<AreaModule>> = read.collect();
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

    /// The keys of `come`, which stands in place of `was`.
    fn keys_of(&mut self, was: &[KeyedNode], come: &[Arc<AreaModule>]) -> Vec<SceneNodeKey> {
        let mut left: HashMap<*const AreaModule, VecDeque<SceneNodeKey>> = HashMap::new();
        for node in was {
            let of = left.entry(Arc::as_ptr(&node.module)).or_default();
            of.push_back(node.key);
        }
        let take = |module: &Arc<AreaModule>| left.get_mut(&Arc::as_ptr(module))?.pop_front();
        let known: Vec<Option<SceneNodeKey>> = come.iter().map(take).collect();
        let left: HashSet<SceneNodeKey> = left.into_values().flatten().collect();
        let edited: Vec<SceneNodeKey> = (was.iter().map(|node| node.key))
            .filter(|key| left.contains(key))
            .collect();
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

    /// Each node's key with the pointer in the scene it is at, in the scene's order.
    pub fn pointed(&self) -> impl Iterator<Item = (SceneNodeKey, &str)> {
        let pointers = self.pointers.iter().map(String::as_str);
        self.nodes.iter().map(|node| node.key).zip(pointers)
    }

    /// What leads from the nodes `was` to these.
    pub fn edits_since<S>(&self, was: &KeyedNodes) -> NodeEdits<S>
    where
        S: PartScene<Key = SceneNodeKey, Node = AreaModule>,
    {
        let stood: HashMap<SceneNodeKey, &KeyedNode> =
            was.nodes.iter().map(|node| (node.key, node)).collect();
        let stands: HashMap<SceneNodeKey, &KeyedNode> =
            self.nodes.iter().map(|node| (node.key, node)).collect();
        let gone = was.nodes.iter().map(|node| node.key);
        let differs = |node: &&KeyedNode| {
            let was = stood.get(&node.key);
            was.is_none_or(|was| was.rank != node.rank || !Arc::ptr_eq(&was.module, &node.module))
        };
        NodeEdits {
            gone: gone.filter(|key| !stands.contains_key(key)).collect(),
            stand: (self.nodes.iter().filter(differs))
                .map(|node| (node.key, node.rank, node.module.clone()))
                .collect(),
        }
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

/// A rank for each of `keys`, rising between `low` and `high`: the one it had among `was` for as
/// many as can keep it, since a node ranked otherwise is one that changed. None where there is no
/// room between two that keep theirs.
fn ranks_between(
    was: &[KeyedNode],
    keys: &[SceneNodeKey],
    (low, high): (u64, Option<u64>),
) -> Option<Vec<u64>> {
    let had: HashMap<SceneNodeKey, u64> = was.iter().map(|node| (node.key, node.rank.0)).collect();
    let had: Vec<Option<u64>> = keys.iter().map(|key| had.get(key).copied()).collect();
    let keep = longest_rising(&had);
    let mut ranks = Vec::with_capacity(keys.len());
    let (mut from, mut at) = (low, 0);
    while at < keys.len() {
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
