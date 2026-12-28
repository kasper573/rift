//! Changes to a scene's nodes, each made by its place in the tree and each answering, as it is
//! made, the change that takes it back: undoing a step is making its changes' answers in the
//! reverse order, which answer the step again.

use std::collections::HashMap;
use std::sync::Arc;

use engine::systems::area::AreaModule;
use engine::systems::area::scene::SceneNode;

/// Where a node stands in a scene: its index among its siblings, and those of each group above
/// it, from the top.
pub type NodePath = Vec<usize>;

/// One change to a scene's nodes.
#[derive(Clone)]
pub enum SceneOp {
    /// Puts `node` at `at`, the nodes from there on among its siblings one further.
    Insert { at: NodePath, node: SceneNode },
    /// Takes the node at `at` away.
    Remove { at: NodePath },
    /// Takes the node at `at` into the hand as `held`, to be put down elsewhere by the same step.
    Lift { at: NodePath, held: Held },
    /// Puts the node held as `held` down at `at`.
    Land { at: NodePath, held: Held },
    /// Puts `node` in place of the module at `at`.
    Replace { at: NodePath, node: Arc<AreaModule> },
    /// Calls the node at `at` by `name`, keeping what a group holds.
    Rename { at: NodePath, name: Option<String> },
}

/// A node a step holds between lifting it and landing it elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Held(pub u32);

/// Why a change could not be made to a scene: the place it names is not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpMissed {
    pub at: NodePath,
}

/// The nodes a step holds between lifting and landing them.
#[derive(Default)]
pub struct Hand(HashMap<Held, SceneNode>);

impl Hand {
    pub fn get(&self, held: Held) -> Option<&SceneNode> {
        self.0.get(&held)
    }

    /// The nodes still held, which the step lifted and never landed.
    pub fn into_left(self) -> impl Iterator<Item = (Held, SceneNode)> {
        self.0.into_iter()
    }
}

impl SceneOp {
    /// How the change moves nodes about, where it does.
    pub fn moved(&self) -> Option<NodeMove> {
        match self {
            SceneOp::Insert { at, .. } => Some(NodeMove::Inserted(at.clone())),
            SceneOp::Remove { at } => Some(NodeMove::Removed(at.clone())),
            SceneOp::Lift { at, held } => Some(NodeMove::Lifted(at.clone(), *held)),
            SceneOp::Land { at, held } => Some(NodeMove::Landed(at.clone(), *held)),
            SceneOp::Replace { .. } | SceneOp::Rename { .. } => None,
        }
    }

    /// Makes this change to `nodes`, holding what it lifts in `hand`; answers the change that
    /// takes it back.
    pub fn apply(self, nodes: &mut Vec<SceneNode>, hand: &mut Hand) -> Result<SceneOp, OpMissed> {
        match self {
            SceneOp::Insert { at, node } => {
                let (siblings, index) = slot(nodes, &at)?;
                siblings.insert(index, node);
                Ok(SceneOp::Remove { at })
            }
            SceneOp::Remove { at } => {
                let node = take(nodes, &at)?;
                Ok(SceneOp::Insert { at, node })
            }
            SceneOp::Lift { at, held } => {
                let node = take(nodes, &at)?;
                hand.0.insert(held, node);
                Ok(SceneOp::Land { at, held })
            }
            SceneOp::Land { at, held } => {
                let (siblings, index) = slot(nodes, &at)?;
                let node = hand.0.remove(&held).ok_or(OpMissed { at: at.clone() })?;
                siblings.insert(index, node);
                Ok(SceneOp::Lift { at, held })
            }
            SceneOp::Replace { at, node } => match node_at_mut(nodes, &at) {
                Some(SceneNode::Module(module)) => {
                    let was = std::mem::replace(module, node);
                    Ok(SceneOp::Replace { at, node: was })
                }
                _ => Err(OpMissed { at }),
            },
            SceneOp::Rename { at, name } => {
                let named = node_at_mut(nodes, &at).map(SceneNode::name_mut);
                let was = named.ok_or(OpMissed { at: at.clone() })?;
                let name = std::mem::replace(was, name);
                Ok(SceneOp::Rename { at, name })
            }
        }
    }
}

/// Makes `ops` to `nodes` in order; answers the changes that take them back, in the order they
/// take them back. A change that can't be made stops the rest, the changes made so far taken back
/// first.
pub fn apply_all(nodes: &mut Vec<SceneNode>, ops: Vec<SceneOp>) -> Result<Vec<SceneOp>, OpMissed> {
    let mut hand = Hand::default();
    let mut undo = Vec::with_capacity(ops.len());
    for op in ops {
        match op.apply(nodes, &mut hand) {
            Ok(back) => undo.push(back),
            Err(missed) => {
                for back in undo.into_iter().rev() {
                    let _ = back.apply(nodes, &mut hand);
                }
                return Err(missed);
            }
        }
    }
    undo.reverse();
    Ok(undo)
}

/// How a change moves nodes about, apart from what it puts where: what following a node through
/// it needs.
#[derive(Clone, Debug)]
pub enum NodeMove {
    Inserted(NodePath),
    Removed(NodePath),
    Lifted(NodePath, Held),
    Landed(NodePath, Held),
}

impl NodeMove {
    /// Where the node moved from or to.
    pub fn at(&self) -> &[usize] {
        match self {
            NodeMove::Inserted(at)
            | NodeMove::Removed(at)
            | NodeMove::Lifted(at, _)
            | NodeMove::Landed(at, _) => at,
        }
    }

    /// The move that takes this one back.
    pub(super) fn taken_back(&self) -> NodeMove {
        match self.clone() {
            NodeMove::Inserted(at) => NodeMove::Removed(at),
            NodeMove::Removed(at) => NodeMove::Inserted(at),
            NodeMove::Lifted(at, held) => NodeMove::Landed(at, held),
            NodeMove::Landed(at, held) => NodeMove::Lifted(at, held),
        }
    }

    /// How `ops` move nodes about, made in order.
    pub fn of(ops: &[SceneOp]) -> Vec<NodeMove> {
        ops.iter().filter_map(SceneOp::moved).collect()
    }
}

/// Where the node standing at `path` before `moves` stands after them, none once they took it
/// away.
pub fn follow_through(moves: &[NodeMove], path: &[usize]) -> Option<NodePath> {
    let mut at = path.to_vec();
    let mut lifted: Option<(Held, NodePath)> = None;
    for change in moves {
        match (&mut lifted, change) {
            (Some((held, below)), NodeMove::Landed(landed, landing)) if held == landing => {
                at = landed.clone();
                at.append(below);
                lifted = None;
            }
            (Some(_), _) => {}
            (None, NodeMove::Inserted(put) | NodeMove::Landed(put, _)) => {
                at = shifted_by_insert(&at, put);
            }
            (None, NodeMove::Removed(taken)) => at = shifted_by_removal(&at, taken)?,
            (None, NodeMove::Lifted(taken, held)) => match shifted_by_removal(&at, taken) {
                Some(path) => at = path,
                None => lifted = Some((*held, at[taken.len()..].to_vec())),
            },
        }
    }
    lifted.is_none().then_some(at)
}

/// Where a node at `path` stands once a node is put at `at`.
fn shifted_by_insert(path: &[usize], at: &[usize]) -> NodePath {
    let mut path = path.to_vec();
    let Some(depth) = at.len().checked_sub(1) else {
        return path;
    };
    if path.len() > depth && path[..depth] == at[..depth] && path[depth] >= at[depth] {
        path[depth] += 1;
    }
    path
}

/// Where a node at `path` stands once the node at `at` is taken away: none when it is that node
/// or one it holds.
fn shifted_by_removal(path: &[usize], at: &[usize]) -> Option<NodePath> {
    if path.starts_with(at) {
        return None;
    }
    let mut path = path.to_vec();
    let Some(depth) = at.len().checked_sub(1) else {
        return Some(path);
    };
    if path.len() > depth && path[..depth] == at[..depth] && path[depth] > at[depth] {
        path[depth] -= 1;
    }
    Some(path)
}

/// Where a node is put to stand at `at`: among which siblings, and before which of them.
fn slot<'a>(
    nodes: &'a mut Vec<SceneNode>,
    at: &[usize],
) -> Result<(&'a mut Vec<SceneNode>, usize), OpMissed> {
    let missed = || OpMissed { at: at.to_vec() };
    let (&index, holder) = at.split_last().ok_or_else(missed)?;
    let siblings = siblings_at_mut(nodes, holder).ok_or_else(missed)?;
    if index > siblings.len() {
        return Err(missed());
    }
    Ok((siblings, index))
}

fn take(nodes: &mut Vec<SceneNode>, at: &[usize]) -> Result<SceneNode, OpMissed> {
    let (siblings, index) = slot(nodes, at)?;
    if index == siblings.len() {
        return Err(OpMissed { at: at.to_vec() });
    }
    Ok(siblings.remove(index))
}

pub(crate) fn node_at_mut<'a>(
    nodes: &'a mut [SceneNode],
    path: &[usize],
) -> Option<&'a mut SceneNode> {
    let (&first, rest) = path.split_first()?;
    let node = nodes.get_mut(first)?;
    if rest.is_empty() {
        return Some(node);
    }
    match node {
        SceneNode::Group(group) => node_at_mut(&mut Arc::make_mut(group).children, rest),
        SceneNode::Module(_) => None,
    }
}

pub(crate) fn siblings_at_mut<'a>(
    nodes: &'a mut Vec<SceneNode>,
    holder: &[usize],
) -> Option<&'a mut Vec<SceneNode>> {
    let Some((&first, rest)) = holder.split_first() else {
        return Some(nodes);
    };
    match nodes.get_mut(first)? {
        SceneNode::Group(group) => siblings_at_mut(&mut Arc::make_mut(group).children, rest),
        SceneNode::Module(_) => None,
    }
}
