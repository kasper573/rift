//! Which nodes of a scene are which of the scene it was, told from what they state alone: for a scene
//! changed by something else than an edit, which says what it did.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use engine::core::content::{ContentScope, with_content};
use engine::systems::area::AreaModuleKind;
use engine::systems::area::scene::SceneNode;
use serde::{Deserialize, Serialize};

use super::ops::NodePath;

/// Where each node of a scene stands in another reading of it.
pub struct NodesMatched {
    now: Arc<HashMap<NodePath, NodePath>>,
    was: Arc<HashMap<NodePath, NodePath>>,
    changed: Vec<NodePath>,
    changed_from: Vec<NodePath>,
}

impl NodesMatched {
    /// Matches the nodes of `was` with those of `now`, each with the paths its ids are among: a node
    /// is first the one that states the same, then among its siblings the one of its kind of the same name,
    /// then the one of its kind between the same neighbours.
    pub fn of(
        was: (&[SceneNode], &ContentScope),
        now: (&[SceneNode], &ContentScope),
    ) -> NodesMatched {
        let mut pairs = Pairs {
            was: Listed::of(was),
            now: Listed::of(now),
            now_of: HashMap::new(),
            was_of: HashMap::new(),
            changed: Vec::new(),
        };
        pairs.pair_alike(|was, now| was == now);
        pairs.pair_among(None, None);
        pairs.pair_alike(|_, _| true);
        pairs.matched()
    }

    /// Where the node standing at `path` stands now, none where it is gone.
    pub fn follow(&self, path: &[usize]) -> Option<NodePath> {
        self.now.get(path).cloned()
    }

    /// Where those that state something else, or weren't there, stand now.
    pub fn changed(&self) -> &[NodePath] {
        &self.changed
    }

    pub(crate) fn taken_back(&self) -> NodesMatched {
        NodesMatched {
            now: self.was.clone(),
            was: self.now.clone(),
            changed: self.changed_from.clone(),
            changed_from: self.changed.clone(),
        }
    }
}

/// What tells a node from others while nothing holds the scene it is of.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NodeTold {
    /// What its kind goes by in a scene file.
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Told from all it states, and for a group from what it holds goes by.
    states: String,
}

impl NodeTold {
    /// What `node`, whose ids are among `scope`'s paths, is told by.
    pub fn of(node: &SceneNode, scope: &ContentScope) -> NodeTold {
        with_content(scope.clone(), || NodeTold::here(node)).0
    }

    /// Where those `told` tells of, each by where it stood, stand among `nodes`: where it stood if
    /// the one there is told the same, else where the only one that is does, else where it stood if
    /// the one there is of its kind and name. Each is given with what the one there is told by.
    pub(crate) fn find(
        told: &BTreeMap<NodePath, NodeTold>,
        (nodes, scope): (&[SceneNode], &ContentScope),
    ) -> HashMap<NodePath, (NodePath, NodeTold)> {
        let mut there: HashMap<NodePath, NodeTold> = HashMap::new();
        let mut alike: HashMap<NodeTold, Vec<NodePath>> = HashMap::new();
        with_content(scope.clone(), || {
            each_node(nodes, &mut NodePath::new(), &mut |path, node| {
                let node = NodeTold::here(node);
                there.insert(path.to_vec(), node.clone());
                alike.entry(node).or_default().push(path.to_vec());
            });
        });
        let find = |(stood, node): (&NodePath, &NodeTold)| {
            let there_now = there.get(stood);
            let only = || match alike.get(node).map(Vec::as_slice) {
                Some([only]) => Some(only),
                _ => None,
            };
            let is_it = |there: &&NodeTold| there.kind == node.kind && there.name == node.name;
            let stands = there_now.filter(|there| *there == node).map(|_| stood);
            let now = stands
                .or_else(only)
                .or_else(|| there_now.filter(is_it).map(|_| stood))?;
            Some((stood.clone(), (now.clone(), there.get(now)?.clone())))
        };
        told.iter().filter_map(find).collect()
    }

    fn here(node: &SceneNode) -> NodeTold {
        let mut hasher = blake3::Hasher::new();
        match node {
            SceneNode::Module(module) => {
                serde_json::to_writer(&mut hasher, &**module)
                    .expect("a module of a scene read writes");
            }
            SceneNode::Group(group) => {
                let held = group.children.iter();
                let held: Vec<_> = held.map(|held| (kind(held), held.name())).collect();
                serde_json::to_writer(&mut hasher, &held).expect("kinds and names write");
            }
        }
        NodeTold {
            kind: kind(node).map_or("group", <&str>::from).to_owned(),
            name: node.name().map(str::to_owned),
            states: hasher.finalize().to_hex()[..16].to_owned(),
        }
    }
}

fn each_node(
    nodes: &[SceneNode],
    within: &mut NodePath,
    each: &mut impl FnMut(&[usize], &SceneNode),
) {
    for (nth, node) in nodes.iter().enumerate() {
        within.push(nth);
        each(within, node);
        each_node(node.children(), within, each);
        within.pop();
    }
}

/// The nodes of a scene in tree order, each known by its place among them.
struct Listed<'s> {
    nodes: Vec<ListedNode<'s>>,
    top: Vec<usize>,
}

struct ListedNode<'s> {
    node: &'s SceneNode,
    path: NodePath,
    /// Tells what it and all it holds state from anything else they could.
    told: blake3::Hash,
    children: Vec<usize>,
    /// How many nodes it is with all it holds.
    count: usize,
}

impl<'s> Listed<'s> {
    fn of((nodes, scope): (&'s [SceneNode], &ContentScope)) -> Listed<'s> {
        let mut listed = Listed {
            nodes: Vec::new(),
            top: Vec::new(),
        };
        listed.top = with_content(scope.clone(), || listed.list(nodes, &NodePath::new())).0;
        listed
    }

    fn list(&mut self, nodes: &'s [SceneNode], within: &[usize]) -> Vec<usize> {
        let mut places = Vec::with_capacity(nodes.len());
        for (nth, node) in nodes.iter().enumerate() {
            let place = self.nodes.len();
            places.push(place);
            let mut path = within.to_vec();
            path.push(nth);
            self.nodes.push(ListedNode {
                node,
                path: path.clone(),
                told: blake3::Hash::from_bytes([0; 32]),
                children: Vec::new(),
                count: 1,
            });
            let mut hasher = blake3::Hasher::new();
            let mut children = Vec::new();
            match node {
                SceneNode::Module(module) => {
                    serde_json::to_writer(&mut hasher, &**module)
                        .expect("a module of a scene read writes");
                }
                SceneNode::Group(group) => {
                    children = self.list(&group.children, &path);
                    serde_json::to_writer(&mut hasher, &group.name).expect("a name writes");
                    for &child in &children {
                        hasher.update(self.nodes[child].told.as_bytes());
                    }
                }
            }
            let count = self.nodes.len() - place;
            let listed = &mut self.nodes[place];
            (listed.told, listed.children, listed.count) = (hasher.finalize(), children, count);
        }
        places
    }

    fn within(&self, group: Option<usize>) -> &[usize] {
        group.map_or(&self.top, |group| &self.nodes[group].children)
    }

    /// The nodes `paired` doesn't tell of by what they state, in tree order.
    fn unpaired(&self, paired: &HashMap<usize, usize>) -> BTreeMap<[u8; 32], Vec<usize>> {
        let mut unpaired: BTreeMap<[u8; 32], Vec<usize>> = BTreeMap::new();
        for (place, listed) in self.nodes.iter().enumerate() {
            if !paired.contains_key(&place) {
                unpaired
                    .entry(*listed.told.as_bytes())
                    .or_default()
                    .push(place);
            }
        }
        unpaired
    }
}

struct Pairs<'s> {
    was: Listed<'s>,
    now: Listed<'s>,
    now_of: HashMap<usize, usize>,
    was_of: HashMap<usize, usize>,
    /// Those of the scene now that state something else than the one they are paired with.
    changed: Vec<usize>,
}

impl Pairs<'_> {
    /// Pairs, in their order, those left that state the same, where `goes` says so of how many of
    /// them either scene has: the groups that hold most first, so what one holds stays with it.
    fn pair_alike(&mut self, goes: impl Fn(usize, usize) -> bool) {
        let was = self.was.unpaired(&self.now_of);
        let mut now = self.now.unpaired(&self.was_of);
        let mut alike: Vec<(Vec<usize>, Vec<usize>)> = was
            .into_iter()
            .filter_map(|(told, was)| Some((was, now.remove(&told)?)))
            .filter(|(was, now)| goes(was.len(), now.len()))
            .collect();
        alike.sort_by_key(|(was, _)| std::cmp::Reverse((self.was.nodes[was[0]].count, was[0])));
        for (was, now) in alike {
            let was = was.into_iter().filter(|was| !self.now_of.contains_key(was));
            let was: Vec<usize> = was.collect();
            let now = now.into_iter().filter(|now| !self.was_of.contains_key(now));
            let now: Vec<usize> = now.collect();
            for (was, now) in was.into_iter().zip(now) {
                self.pair_whole(was, now);
            }
        }
    }

    /// Pairs two that state the same, with all they hold but what is paired already.
    fn pair_whole(&mut self, was: usize, now: usize) {
        for (was, now) in (was..).zip(now..).take(self.was.nodes[was].count) {
            if !self.now_of.contains_key(&was) && !self.was_of.contains_key(&now) {
                self.pair(was, now);
            }
        }
    }

    fn pair(&mut self, was: usize, now: usize) {
        self.now_of.insert(was, now);
        self.was_of.insert(now, was);
    }

    /// Pairs two that state something else, and then those left within them.
    fn pair_changed(&mut self, was: usize, now: usize) {
        self.pair(was, now);
        self.changed.push(now);
        self.pair_among(Some(was), Some(now));
    }

    /// Those left of the siblings `was` and `now` that are told alike by `told`, in their order.
    fn left_alike<Told: Hash + Eq>(
        &self,
        (was, now): (&[usize], &[usize]),
        told: impl Fn(&ListedNode) -> Option<Told>,
    ) -> Vec<(usize, usize)> {
        let mut left: HashMap<Told, Vec<usize>> = HashMap::new();
        for &was in was.iter().rev() {
            if let Some(told) = told(&self.was.nodes[was])
                && !self.now_of.contains_key(&was)
            {
                left.entry(told).or_default().push(was);
            }
        }
        (now.iter())
            .filter(|now| !self.was_of.contains_key(now))
            .filter_map(|&now| {
                let told = told(&self.now.nodes[now])?;
                Some((left.get_mut(&told)?.pop()?, now))
            })
            .collect()
    }

    /// Pairs those left that the groups `was` and `now`, the whole scenes for none, hold themselves,
    /// and then those within them.
    fn pair_among(&mut self, was: Option<usize>, now: Option<usize>) {
        let left_was = self.was.within(was).to_vec();
        let left_now = self.now.within(now).to_vec();
        let siblings = (left_was.as_slice(), left_now.as_slice());
        for (was, now) in self.left_alike(siblings, |listed| Some(listed.told)) {
            self.pair_whole(was, now);
        }
        for (was, now) in self.left_alike(siblings, |listed| {
            Some((kind(listed.node), listed.node.name()?.to_owned()))
        }) {
            self.pair_changed(was, now);
        }
        let place_was: HashMap<usize, usize> = (left_was.iter().enumerate())
            .map(|(nth, &was)| (was, nth))
            .collect();
        let mut from = 0;
        for &now in &left_now {
            if let Some(was) = self.was_of.get(&now) {
                from = place_was.get(was).map_or(from, |nth| nth + 1);
                continue;
            }
            let between = left_was[from..].iter().enumerate();
            let mut between = between.take_while(|(_, was)| !self.now_of.contains_key(was));
            let is_of_kind = |&(_, &was): &(usize, &usize)| {
                kind(self.was.nodes[was].node) == kind(self.now.nodes[now].node)
            };
            if let Some((nth, &was)) = between.find(is_of_kind) {
                from += nth + 1;
                self.pair_changed(was, now);
            }
        }
    }

    fn matched(self) -> NodesMatched {
        let paths = |from: &Listed, to: &Listed, pairs: &HashMap<usize, usize>| {
            let path = |(&from_at, &to_at): (&usize, &usize)| {
                let (from, to) = (&from.nodes[from_at], &to.nodes[to_at]);
                (from.path.clone(), to.path.clone())
            };
            Arc::new(pairs.iter().map(path).collect::<HashMap<_, _>>())
        };
        let otherwise =
            |listed: &Listed, paired: &HashMap<usize, usize>, changed: HashSet<usize>| {
                let nodes = listed.nodes.iter().enumerate();
                nodes
                    .filter(|(place, _)| changed.contains(place) || !paired.contains_key(place))
                    .map(|(_, listed)| listed.path.clone())
                    .collect()
            };
        let changed_from = self.changed.iter().map(|now| self.was_of[now]).collect();
        let changed = self.changed.iter().copied().collect();
        NodesMatched {
            now: paths(&self.was, &self.now, &self.now_of),
            was: paths(&self.now, &self.was, &self.was_of),
            changed: otherwise(&self.now, &self.was_of, changed),
            changed_from: otherwise(&self.was, &self.now_of, changed_from),
        }
    }
}

fn kind(node: &SceneNode) -> Option<AreaModuleKind> {
    node.as_module().map(|module| module.kind())
}
