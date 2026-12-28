//! The nodes of a scene by their ids, and where each lies: a scene after an edit shares with the one
//! before all of it that the edit left as it was.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use engine::systems::area::group::GroupId;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, AreaModuleKind};
use imbl::Vector;
use smallvec::SmallVec;

use super::DocHeld;
use super::edit::{NodesChanged, node_at};
use super::ids::{self, NodeId};
use super::ops::{Held, NodeMove, NodePath};

/// How a scene's nodes lie: shared by the documents of scenes whose nodes lie alike, whatever each of
/// them states.
pub(super) struct DocTree {
    nodes: TreeNodes,
    /// Where the scene file holds each node, worked out once it is first asked for.
    pointers: Pointers,
}

/// What a module is listed by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ModuleIs {
    pub kind: AreaModuleKind,
    /// The saved group it is a copy of.
    pub copies: Option<GroupId>,
}

impl ModuleIs {
    fn of(module: &AreaModule) -> ModuleIs {
        ModuleIs {
            kind: module.kind(),
            copies: match module {
                AreaModule::Group(copy) => Some(copy.based_on),
                _ => None,
            },
        }
    }
}

impl DocTree {
    /// The tree of `scene`, what each module is told to `held`.
    pub fn of(scene: &[SceneNode], held: &mut DocHeld) -> DocTree {
        let mut nodes = TreeNodes {
            scene: ids::next_scene(),
            standing: Vector::new(),
            top: Siblings::default(),
        };
        nodes.top = nodes.read(None, scene, held);
        DocTree::with(nodes)
    }

    /// The tree after `changed`, which left the scene as `scene`, what modules came, went or are
    /// otherwise told to `held`: `Some(None)` where every node lies as it does here, and none where
    /// it isn't told what became of them.
    pub fn led(
        &self,
        changed: &NodesChanged,
        scene: &[SceneNode],
        held: &mut DocHeld,
    ) -> Option<Option<DocTree>> {
        let mut nodes = self.nodes.clone();
        nodes.moved(&changed.moves, scene, held)?;
        let mut is_other = !changed.moves.is_empty();
        for path in &changed.changed {
            is_other |= nodes.changed(path, scene, held)?;
        }
        Some(is_other.then(|| DocTree::with(nodes)))
    }

    fn with(nodes: TreeNodes) -> DocTree {
        DocTree {
            pointers: Pointers::to_hold(nodes.standing.len()),
            nodes,
        }
    }

    /// Whether the ids of the one stand for the same nodes in the other.
    pub fn knows_as(&self, other: &DocTree) -> bool {
        self.nodes.scene == other.nodes.scene
    }

    pub fn holds(&self, id: NodeId) -> bool {
        self.nodes.node(id).is_some()
    }

    /// `id` and every group that holds it, the innermost first.
    pub fn line(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.line(id)
    }

    pub fn at(&self, path: &[usize]) -> Option<NodeId> {
        match self.nodes.reach(path)? {
            Reached::Node(id) => Some(id),
            Reached::Unread => None,
        }
    }

    /// The group that holds `id`, none at the top of the scene, and its place among what that holds.
    pub fn stands(&self, id: NodeId) -> Option<(Option<NodeId>, usize)> {
        Some((self.nodes.node(id)?.parent, self.nodes.place(id)?))
    }

    pub fn pointer(&self, id: NodeId) -> Option<&str> {
        let place = self.nodes.place(id)?;
        let within = match self.nodes.node(id)?.parent {
            Some(group) => Some(self.pointer(group)?),
            None => None,
        };
        Some(self.pointers.of(id, || match within {
            None => format!("/{place}"),
            Some(group) => format!("{group}/children/{place}"),
        }))
    }

    pub fn modules_inside(&self, id: NodeId) -> usize {
        self.nodes.siblings(Some(id)).map_or(0, |held| held.modules)
    }

    pub fn module_count(&self) -> usize {
        self.nodes.top.modules
    }

    /// Every node under `group`, the whole scene for none, each before what it holds.
    pub fn under(&self, group: Option<NodeId>) -> impl Iterator<Item = NodeId> + '_ {
        let held = |group| self.nodes.siblings(group).map(|held| held.ids.iter());
        let mut within: Vec<_> = held(group).into_iter().collect();
        std::iter::from_fn(move || {
            loop {
                let Some(&id) = within.last_mut()?.next() else {
                    within.pop();
                    continue;
                };
                within.extend(held(Some(id)));
                return Some(id);
            }
        })
    }

    pub fn in_order(&self, ids: impl IntoIterator<Item = NodeId>) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = ids.into_iter().collect();
        ids.sort_by_cached_key(|&id| self.nodes.ranks(id));
        ids
    }
}

/// The nodes of a scene, each by its id. A copy costs the same however many there are, and what is
/// changed in it only what lies on the way to that.
#[derive(Clone)]
struct TreeNodes {
    scene: u32,
    /// Each at the index of its id: none where one stood that doesn't any more.
    standing: Vector<Option<TreeNode>>,
    top: Siblings,
}

#[derive(Clone)]
struct TreeNode {
    parent: Option<NodeId>,
    /// Orders it among its siblings, so what is put beside it leaves it as it is.
    rank: i64,
    is: TreeNodeIs,
}

#[derive(Clone)]
enum TreeNodeIs {
    Module(ModuleIs),
    Group(Arc<Siblings>),
    /// It came with the edit being followed, which tells only where it stands: what it is and holds is
    /// read from the scene the edit leaves.
    Unread,
}

/// What a group holds, or the scene at its top.
#[derive(Clone, Default)]
struct Siblings {
    ids: Vector<NodeId>,
    /// How many modules lie among them, however deep.
    modules: usize,
}

enum Reached {
    Node(NodeId),
    /// It lies in one that is yet to be read.
    Unread,
}

/// The ranks of a node and of all that holds it, the outermost first: in place down to where scenes
/// seldom go deeper, since a frame orders every node in sight by them.
type Ranks = SmallVec<[i64; 6]>;

/// How far apart the ranks of neighbours are given, so many can come between two before all beside
/// them have to be ranked anew.
const RANK_GAP: i64 = 1 << 32;

impl TreeNodes {
    fn node(&self, id: NodeId) -> Option<&TreeNode> {
        let known = id.scene == self.scene;
        self.standing
            .get(id.index as usize)
            .filter(|_| known)?
            .as_ref()
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut TreeNode> {
        self.standing.get_mut(id.index as usize)?.as_mut()
    }

    fn siblings(&self, group: Option<NodeId>) -> Option<&Siblings> {
        match group {
            None => Some(&self.top),
            Some(group) => match &self.node(group)?.is {
                TreeNodeIs::Group(held) => Some(held),
                TreeNodeIs::Module(_) | TreeNodeIs::Unread => None,
            },
        }
    }

    fn siblings_mut(&mut self, group: Option<NodeId>) -> Option<&mut Siblings> {
        match group {
            None => Some(&mut self.top),
            Some(group) => match &mut self.node_mut(group)?.is {
                TreeNodeIs::Group(held) => Some(Arc::make_mut(held)),
                TreeNodeIs::Module(_) | TreeNodeIs::Unread => None,
            },
        }
    }

    fn reach(&self, path: &[usize]) -> Option<Reached> {
        let (first, inner) = path.split_first()?;
        let mut id = *self.top.ids.get(*first)?;
        for &place in inner {
            if matches!(self.node(id)?.is, TreeNodeIs::Unread) {
                return Some(Reached::Unread);
            }
            id = *self.siblings(Some(id))?.ids.get(place)?;
        }
        Some(Reached::Node(id))
    }

    fn rank(&self, id: NodeId) -> i64 {
        self.node(id).map_or(0, |node| node.rank)
    }

    fn place(&self, id: NodeId) -> Option<usize> {
        let node = self.node(id)?;
        let beside = &self.siblings(node.parent)?.ids;
        let place = beside.binary_search_by(|&other| self.rank(other).cmp(&node.rank));
        place.ok()
    }

    fn line(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(id), |id| self.node(*id)?.parent)
    }

    fn path(&self, id: NodeId) -> Option<NodePath> {
        let mut path: NodePath = self
            .line(id)
            .map(|id| self.place(id))
            .collect::<Option<_>>()?;
        path.reverse();
        Some(path)
    }

    /// What orders `id` among the whole scene, one before what it holds.
    fn ranks(&self, id: NodeId) -> Ranks {
        let mut ranks: Ranks = self.line(id).map(|id| self.rank(id)).collect();
        ranks.reverse();
        ranks
    }

    /// Takes in `scene`, what `parent` holds.
    fn read(
        &mut self,
        parent: Option<NodeId>,
        scene: &[SceneNode],
        held: &mut DocHeld,
    ) -> Siblings {
        let mut siblings = Siblings::default();
        for (node, rank) in scene.iter().zip(1..) {
            let id = self.stand(parent, rank * RANK_GAP);
            siblings.modules += self.read_as(id, node, held);
            siblings.ids.push_back(id);
        }
        siblings
    }

    /// Takes in what `id` is, `node`: how many modules that comes to.
    fn read_as(&mut self, id: NodeId, node: &SceneNode, held: &mut DocHeld) -> usize {
        let (is, modules) = match node {
            SceneNode::Module(module) => {
                let is = ModuleIs::of(module);
                held.list(id, is);
                (TreeNodeIs::Module(is), 1)
            }
            SceneNode::Group(group) => {
                let siblings = self.read(Some(id), &group.children, held);
                let modules = siblings.modules;
                (TreeNodeIs::Group(Arc::new(siblings)), modules)
            }
        };
        if let Some(node) = self.node_mut(id) {
            node.is = is;
        }
        modules
    }

    fn stand(&mut self, parent: Option<NodeId>, rank: i64) -> NodeId {
        let id = NodeId {
            index: self.standing.len() as u32,
            scene: self.scene,
        };
        self.standing.push_back(Some(TreeNode {
            parent,
            rank,
            is: TreeNodeIs::Unread,
        }));
        id
    }

    /// Follows `moves`, which left the scene as `scene`: none where one of them names nothing.
    fn moved(&mut self, moves: &[NodeMove], scene: &[SceneNode], held: &mut DocHeld) -> Option<()> {
        let mut hand: HashMap<Held, Option<NodeId>> = HashMap::new();
        let mut come = Vec::new();
        for change in moves {
            match change {
                NodeMove::Inserted(at) => come.extend(self.put(at, None, held)?),
                NodeMove::Removed(at) => {
                    if let Some(gone) = self.lift(at)? {
                        self.forget(gone, held);
                    }
                }
                NodeMove::Lifted(at, by) => _ = hand.insert(*by, self.lift(at)?),
                NodeMove::Landed(at, by) => {
                    let landing = hand.remove(by)?;
                    let landed = self.put(at, landing, held)?;
                    come.extend(landed.filter(|_| landing.is_none()));
                }
            }
        }
        for left in hand.into_values().flatten() {
            self.forget(left, held);
        }
        for id in come {
            if self.node(id).is_none() {
                continue;
            }
            let node = node_at(scene, &self.path(id)?)?;
            let modules = self.read_as(id, node, held);
            held.come.push(id);
            self.count(self.node(id)?.parent, modules as isize);
        }
        Some(())
    }

    /// Takes in what the node at `path` of `scene` is now: whether it is of another kind.
    fn changed(&mut self, path: &[usize], scene: &[SceneNode], held: &mut DocHeld) -> Option<bool> {
        let Reached::Node(id) = self.reach(path)? else {
            return None;
        };
        let SceneNode::Module(module) = node_at(scene, path)? else {
            return Some(false);
        };
        let now = ModuleIs::of(module);
        let node = self.node_mut(id)?;
        let TreeNodeIs::Module(is) = &mut node.is else {
            return None;
        };
        if *is == now {
            return Some(false);
        }
        held.unlist(id, std::mem::replace(is, now));
        held.list(id, now);
        Some(true)
    }

    /// Takes the node at `at` from where it lies: none of one that is yet to be read with what holds it.
    fn lift(&mut self, at: &[usize]) -> Option<Option<NodeId>> {
        let Reached::Node(id) = self.reach(at)? else {
            return Some(None);
        };
        let (&place, _) = at.split_last()?;
        let parent = self.node(id)?.parent;
        self.siblings_mut(parent)?.ids.remove(place);
        let modules = self.weighs(id);
        self.count(parent, -(modules as isize));
        // One that was yet to be read comes where it is put down as if it came there.
        if matches!(self.node(id)?.is, TreeNodeIs::Unread) {
            self.standing.set(id.index as usize, None);
            return Some(None);
        }
        Some(Some(id))
    }

    /// Has `id`, or one that comes there, lie at `at`, and gives which does: none in one that is yet to
    /// be read, which is read with all it holds.
    fn put(
        &mut self,
        at: &[usize],
        id: Option<NodeId>,
        held: &mut DocHeld,
    ) -> Option<Option<NodeId>> {
        let (&place, holder) = at.split_last()?;
        let parent = match holder {
            [] => None,
            holder => match self.reach(holder)? {
                Reached::Node(parent) => Some(parent),
                Reached::Unread => return Some(self.lost(id, held)),
            },
        };
        if let Some(parent) = parent
            && matches!(self.node(parent)?.is, TreeNodeIs::Unread)
        {
            return Some(self.lost(id, held));
        }
        if place > self.siblings(parent)?.ids.len() {
            return None;
        }
        let rank = self.rank_at(parent, place)?;
        let id = match id {
            Some(id) => {
                let node = self.node_mut(id)?;
                (node.parent, node.rank) = (parent, rank);
                id
            }
            None => self.stand(parent, rank),
        };
        self.siblings_mut(parent)?.ids.insert(place, id);
        self.count(parent, self.weighs(id) as isize);
        Some(Some(id))
    }

    fn lost(&mut self, id: Option<NodeId>, held: &mut DocHeld) -> Option<NodeId> {
        if let Some(id) = id {
            self.forget(id, held);
        }
        None
    }

    /// A rank for one put at `place` among what `parent` holds.
    fn rank_at(&mut self, parent: Option<NodeId>, place: usize) -> Option<i64> {
        let between = |nodes: &TreeNodes| {
            let beside = &nodes.siblings(parent)?.ids;
            let rank = |at: usize| beside.get(at).map(|&id| nodes.rank(id));
            match (place.checked_sub(1).and_then(rank), rank(place)) {
                (Some(low), Some(high)) => Some(low + (high - low) / 2).filter(|&rank| rank > low),
                (Some(last), None) => Some(last + RANK_GAP),
                (None, first) => Some(first.map_or(RANK_GAP, |first| first - RANK_GAP)),
            }
        };
        between(self).or_else(|| {
            let beside = self.siblings(parent)?.ids.clone();
            for (&id, rank) in beside.iter().zip(1..) {
                self.node_mut(id)?.rank = rank * RANK_GAP;
            }
            between(self)
        })
    }

    /// How many modules `id` comes to with all it holds.
    fn weighs(&self, id: NodeId) -> usize {
        match self.node(id).map(|node| &node.is) {
            Some(TreeNodeIs::Module(_)) => 1,
            Some(TreeNodeIs::Group(held)) => held.modules,
            Some(TreeNodeIs::Unread) | None => 0,
        }
    }

    /// Takes in that `more` modules lie in `group`, and so in all that hold it.
    fn count(&mut self, group: Option<NodeId>, more: isize) {
        let mut above = group;
        while let Some(group) = above {
            if let Some(held) = self.siblings_mut(Some(group)) {
                held.modules = held.modules.saturating_add_signed(more);
            }
            above = self.node(group).and_then(|node| node.parent);
        }
        self.top.modules = self.top.modules.saturating_add_signed(more);
    }

    fn forget(&mut self, id: NodeId, held: &mut DocHeld) {
        let gone = self.standing.set(id.index as usize, None);
        match gone.map(|gone| gone.is) {
            Some(TreeNodeIs::Module(is)) => {
                held.unlist(id, is);
                held.gone.push(id);
            }
            Some(TreeNodeIs::Group(holds)) => {
                for &id in &holds.ids {
                    self.forget(id, held);
                }
            }
            Some(TreeNodeIs::Unread) | None => {}
        }
    }
}

/// The pointers of nodes by the index of their ids, room for them made only along the way to each that
/// is asked for.
struct Pointers {
    /// How many pages lie over that of a pointer.
    over: u32,
    top: OnceLock<PointerPage>,
}

enum PointerPage {
    Over(Box<[OnceLock<PointerPage>]>),
    Of(Box<[OnceLock<Box<str>>]>),
}

const PAGE: usize = 64;

impl Pointers {
    fn to_hold(nodes: usize) -> Pointers {
        Pointers {
            over: nodes.saturating_sub(1).checked_ilog(PAGE).unwrap_or(0),
            top: OnceLock::new(),
        }
    }

    fn of(&self, id: NodeId, pointer: impl FnOnce() -> String) -> &str {
        let index = id.index as usize;
        let (mut page, mut over) = (&self.top, self.over);
        loop {
            match page.get_or_init(|| PointerPage::under(over)) {
                PointerPage::Over(pages) => {
                    page = &pages[index / PAGE.pow(over) % PAGE];
                    over -= 1;
                }
                PointerPage::Of(pointers) => {
                    return pointers[index % PAGE].get_or_init(|| pointer().into());
                }
            }
        }
    }
}

impl PointerPage {
    /// A page with `over` pages between it and the pointers.
    fn under(over: u32) -> PointerPage {
        if over == 0 {
            PointerPage::Of((0..PAGE).map(|_| OnceLock::new()).collect())
        } else {
            PointerPage::Over((0..PAGE).map(|_| OnceLock::new()).collect())
        }
    }
}
