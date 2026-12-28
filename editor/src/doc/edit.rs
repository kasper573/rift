use engine::core::content::{ContentScope, with_content};
use engine::systems::area::AreaModule;
use engine::systems::area::scene::SceneNode;

use super::ops::{
    Hand, Held, NodeMove, NodePath, OpMissed, SceneOp, apply_all, follow_through, node_at_mut,
};

/// A scene's nodes being changed, every change kept as the change that takes it back, so the
/// whole edit is undone by making those in reverse.
pub struct SceneEdit<'a> {
    nodes: &'a mut Vec<SceneNode>,
    undo: Vec<SceneOp>,
    made: Vec<Made>,
    moves: Vec<NodeMove>,
    /// Each node the edit made or changed, where it was then, and how many moves were made by
    /// then.
    touched: Vec<(usize, NodePath)>,
    hand: Hand,
    next_held: u32,
}

/// What an edit to a scene did: the changes that take it back, in the order they do, the changes
/// that make it again from the scene as it was, in the order they do, how it moved nodes about,
/// and where the nodes it made or changed stand after it.
#[derive(Clone, Default)]
pub struct SceneChanges {
    pub undo: Vec<SceneOp>,
    pub redo: Vec<SceneOp>,
    pub moves: Vec<NodeMove>,
    pub touched: Vec<NodePath>,
}

impl SceneChanges {
    /// Makes `ops` in `nodes`, in order, telling what they did: nothing where one can't be made.
    pub(crate) fn made(
        nodes: &mut Vec<SceneNode>,
        ops: Vec<SceneOp>,
    ) -> Result<SceneChanges, OpMissed> {
        let undo = apply_all(nodes, ops.clone())?;
        let moves = NodeMove::of(&ops);
        let mut made = 0;
        let mut touched = Vec::new();
        for op in &ops {
            made += usize::from(op.moved().is_some());
            if let SceneOp::Insert { at, .. } | SceneOp::Replace { at, .. } = op {
                touched.push((made, at.clone()));
            }
        }
        Ok(SceneChanges {
            undo,
            redo: ops,
            touched: standing(touched, &moves),
            moves,
        })
    }

    /// These changes and `later`, made after them, as one.
    pub(crate) fn then(self, later: SceneChanges) -> SceneChanges {
        let mut undo = later.undo;
        undo.extend(self.undo);
        let mut redo = self.redo;
        redo.extend(later.redo);
        let stand = self.touched.iter();
        let mut touched: Vec<NodePath> = stand
            .filter_map(|at| follow_through(&later.moves, at))
            .chain(later.touched)
            .collect();
        touched.sort();
        touched.dedup();
        let mut moves = self.moves;
        moves.extend(later.moves);
        SceneChanges {
            undo,
            redo,
            moves,
            touched,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty()
    }

    /// Which nodes the edit moved, made or changed.
    pub(crate) fn nodes(&self) -> NodesChanged {
        let mut moved = 0;
        let mut renamed = Vec::new();
        for op in &self.redo {
            moved += usize::from(op.moved().is_some());
            if let SceneOp::Rename { at, .. } = op {
                renamed.push((moved, at.clone()));
            }
        }
        let mut changed = standing(renamed, &self.moves);
        changed.extend(self.touched.iter().cloned());
        NodesChanged {
            moves: self.moves.clone(),
            changed,
        }
    }
}

/// Which nodes of a scene an edit left otherwise, for what is kept of the scene to follow it.
#[derive(Default)]
pub struct NodesChanged {
    pub moves: Vec<NodeMove>,
    /// Where those it made, changed or named otherwise stand after it.
    pub changed: Vec<NodePath>,
}

impl NodesChanged {
    /// What taking the edit back leaves otherwise.
    pub(crate) fn taken_back(&self) -> NodesChanged {
        let moves: Vec<NodeMove> = self.moves.iter().rev().map(NodeMove::taken_back).collect();
        let stood = (self.changed.iter()).filter_map(|at| follow_through(&moves, at));
        let put_back = moves
            .iter()
            .enumerate()
            .filter_map(|(nth, change)| match change {
                NodeMove::Inserted(at) => follow_through(&moves[nth + 1..], at),
                _ => None,
            });
        let changed = stood.chain(put_back).collect();
        NodesChanged { moves, changed }
    }

    /// These changes and `later`, made after them, as one.
    pub(crate) fn then(&self, later: &NodesChanged) -> NodesChanged {
        let stand = (self.changed.iter()).filter_map(|at| later.follow(at));
        NodesChanged {
            changed: stand.chain(later.changed.iter().cloned()).collect(),
            moves: self.moves.iter().chain(&later.moves).cloned().collect(),
        }
    }

    /// Where the node standing at `path` before the edit stands after it, none once it took it away.
    pub fn follow(&self, path: &[usize]) -> Option<NodePath> {
        follow_through(&self.moves, path)
    }
}

/// The nodes as the edit has left them so far: changed only through the edit, so every change is
/// kept.
impl std::ops::Deref for SceneEdit<'_> {
    type Target = [SceneNode];

    fn deref(&self) -> &[SceneNode] {
        self.nodes
    }
}

impl<'a> SceneEdit<'a> {
    pub fn new(nodes: &'a mut Vec<SceneNode>) -> SceneEdit<'a> {
        SceneEdit {
            nodes,
            undo: Vec::new(),
            made: Vec::new(),
            moves: Vec::new(),
            touched: Vec::new(),
            hand: Hand::default(),
            next_held: 0,
        }
    }

    pub fn nodes(&self) -> &[SceneNode] {
        self.nodes
    }

    /// The node at `pointer`.
    pub fn node(&self, pointer: &str) -> Option<&SceneNode> {
        node_at(self.nodes, &path_of(pointer)?)
    }

    /// The module at `pointer`.
    pub fn module(&self, pointer: &str) -> Option<&AreaModule> {
        self.node(pointer)?.as_module()
    }

    /// The module at `pointer`, to change as the edit likes.
    pub fn module_mut(&mut self, pointer: &str) -> Option<&mut AreaModule> {
        let at = path_of(pointer)?;
        let was = match node_at(self.nodes, &at)? {
            SceneNode::Module(module) => module.clone(),
            SceneNode::Group(_) => return None,
        };
        self.undo.push(SceneOp::Replace {
            at: at.clone(),
            node: was,
        });
        self.made.push(Made::Changed {
            at: at.clone(),
            after: self.moves.len(),
        });
        self.touched.push((self.moves.len(), at.clone()));
        node_at_mut(self.nodes, &at)?.as_module_mut()
    }

    /// Puts `node` in place of the node at `pointer`, whatever either is.
    pub fn replace(&mut self, pointer: &str, node: SceneNode) -> Option<()> {
        let at = path_of(pointer)?;
        self.remove(&at)?;
        self.insert(&at, node)
    }

    /// Calls the node at `pointer` by `name`.
    pub fn rename(&mut self, pointer: &str, name: Option<String>) -> Option<()> {
        self.rename_at(&path_of(pointer)?, name)
    }

    pub(crate) fn rename_at(&mut self, at: &[usize], name: Option<String>) -> Option<()> {
        if node_at(self.nodes, at)?.name() == name.as_deref() {
            return Some(());
        }
        self.made(SceneOp::Rename {
            at: at.to_vec(),
            name,
        })
    }

    /// Puts `node` at `at`.
    pub(crate) fn insert(&mut self, at: &[usize], node: SceneNode) -> Option<()> {
        self.made(SceneOp::Insert {
            at: at.to_vec(),
            node,
        })?;
        self.moves.push(NodeMove::Inserted(at.to_vec()));
        self.touched.push((self.moves.len(), at.to_vec()));
        Some(())
    }

    /// Takes the node at `at` away.
    pub(crate) fn remove(&mut self, at: &[usize]) -> Option<()> {
        self.made(SceneOp::Remove { at: at.to_vec() })?;
        self.moves.push(NodeMove::Removed(at.to_vec()));
        Some(())
    }

    /// Takes the node at `at` into the hand, to be landed elsewhere.
    pub(crate) fn lift(&mut self, at: &[usize]) -> Option<Held> {
        let held = Held(self.next_held);
        self.made(SceneOp::Lift {
            at: at.to_vec(),
            held,
        })?;
        self.next_held += 1;
        self.moves.push(NodeMove::Lifted(at.to_vec(), held));
        Some(held)
    }

    /// The node the hand holds as `held`.
    pub(crate) fn held(&self, held: Held) -> Option<&SceneNode> {
        self.hand.get(held)
    }

    /// Puts the node held as `held` down at `at`.
    pub(crate) fn land(&mut self, at: &[usize], held: Held) -> Option<()> {
        self.made(SceneOp::Land {
            at: at.to_vec(),
            held,
        })?;
        self.moves.push(NodeMove::Landed(at.to_vec(), held));
        Some(())
    }

    /// How the edit moved nodes about so far.
    pub fn moves(&self) -> &[NodeMove] {
        &self.moves
    }

    /// What the edit did, its ids among the paths of `scope`. A node lifted and never landed is
    /// taken away; a module asked for to change and left as it was made no change.
    pub fn finish(self, scope: &ContentScope) -> SceneChanges {
        let SceneEdit {
            nodes,
            mut undo,
            mut made,
            mut moves,
            touched,
            hand,
            ..
        } = self;
        loop {
            let unchanged = match undo.last() {
                Some(SceneOp::Replace { at, node: was }) => matches!(
                    node_at(nodes, at),
                    Some(SceneNode::Module(now)) if same_module(was, now, scope)
                ),
                _ => false,
            };
            if !unchanged {
                break;
            }
            undo.pop();
        }
        for (dropped, node) in hand.into_left() {
            for back in undo.iter_mut() {
                if let SceneOp::Land { at, held } = back
                    && *held == dropped
                {
                    let at = std::mem::take(at);
                    *back = SceneOp::Insert { at, node };
                    break;
                }
            }
            for change in moves.iter_mut() {
                if let NodeMove::Lifted(at, held) = change
                    && *held == dropped
                {
                    *change = NodeMove::Removed(std::mem::take(at));
                    break;
                }
            }
            for change in made.iter_mut() {
                if let Made::Op(op) = change
                    && let SceneOp::Lift { at, held } = op.as_mut()
                    && *held == dropped
                {
                    let at = std::mem::take(at);
                    *change = Made::Op(Box::new(SceneOp::Remove { at }));
                    break;
                }
            }
        }
        let redo = made
            .into_iter()
            .filter_map(|made| match made {
                Made::Op(op) => Some(*op),
                Made::Changed { at, after } => {
                    let now = follow_through(&moves[after..], &at)?;
                    match node_at(nodes, &now)? {
                        SceneNode::Module(module) => Some(SceneOp::Replace {
                            at,
                            node: module.clone(),
                        }),
                        SceneNode::Group(_) => None,
                    }
                }
            })
            .collect();
        undo.reverse();
        SceneChanges {
            undo,
            redo,
            touched: standing(touched, &moves),
            moves,
        }
    }

    /// Makes `op`, keeping it and the change that takes it back.
    fn made(&mut self, op: SceneOp) -> Option<()> {
        self.made.push(Made::Op(Box::new(op.clone())));
        let back = op.apply(self.nodes, &mut self.hand).ok()?;
        self.undo.push(back);
        Some(())
    }
}

/// Where the nodes of `touched`, each where it stood once that many of `moves` were made, stand
/// after all of them, in order.
fn standing(touched: Vec<(usize, NodePath)>, moves: &[NodeMove]) -> Vec<NodePath> {
    let mut standing: Vec<NodePath> = touched
        .into_iter()
        .filter_map(|(after, at)| follow_through(&moves[after..], &at))
        .collect();
    standing.sort();
    standing.dedup();
    standing
}

/// A change an edit made, as it makes it again from the scene as it was.
enum Made {
    Op(Box<SceneOp>),
    /// The module at `at`, once `after` moves were made, changed in place: made again by putting
    /// it as the edit leaves it there.
    Changed {
        at: NodePath,
        after: usize,
    },
}

/// Whether `a` and `b` are the same module: as they write, ids among the paths of `scope`.
fn same_module(a: &AreaModule, b: &AreaModule, scope: &ContentScope) -> bool {
    let written =
        |module: &AreaModule| with_content(scope.clone(), || serde_json::to_value(module).ok()).0;
    written(a).is_some_and(|a| Some(a) == written(b))
}

/// The indices a pointer to a node of a scene steps through, group by group.
pub fn path_of(pointer: &str) -> Option<NodePath> {
    let mut path = Vec::new();
    let mut segments = pointer.strip_prefix('/')?.split('/');
    loop {
        path.push(segments.next()?.parse().ok()?);
        match segments.next() {
            None => return Some(path),
            Some("children") => {}
            Some(_) => return None,
        }
    }
}

/// The pointer to the node at `path` in a scene file.
pub fn pointer_of(path: &[usize]) -> String {
    path.iter()
        .map(|index| format!("/{index}"))
        .collect::<Vec<_>>()
        .join("/children")
}

/// The node at `path` of `nodes`.
pub fn node_at<'a>(nodes: &'a [SceneNode], path: &[usize]) -> Option<&'a SceneNode> {
    let (&last, holder) = path.split_last()?;
    let mut siblings = nodes;
    for &index in holder {
        siblings = match siblings.get(index)? {
            SceneNode::Group(group) => &group.children,
            SceneNode::Module(_) => return None,
        };
    }
    siblings.get(last)
}
