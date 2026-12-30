use std::collections::HashSet;

use engine::core::content::ContentScope;
use engine::systems::area::scene::SceneNode;

use super::ops::{NodePath, SceneOp};
use crate::project::journal::JournalOp;
use crate::project::{FileBytes, FileStamp, LaterHash};

/// What a step of the history did to one scene: the changes that take it back while the step
/// stands, or that make it again once it is undone.
#[derive(Clone)]
pub struct SceneStep {
    pub bundle: String,
    pub ops: SceneOps,
    /// What the scene file held the same as before the step and after it, where the step was made
    /// or taken back in this session.
    pub before: Option<FileStamp>,
    pub after: Option<FileStamp>,
    pub before_hash: LaterHash,
    pub after_hash: LaterHash,
    /// The scene file before the step, where writing its scene may not make the same bytes again.
    pub original: Option<FileBytes>,
}

/// The changes a step keeps of a scene.
#[derive(Clone)]
pub enum SceneOps {
    /// As the editor makes them, their ids among the files of `scope`.
    Held {
        ops: Vec<SceneOp>,
        scope: ContentScope,
    },
    /// As the history file keeps them, read once they are to be made.
    Kept(Vec<JournalOp>),
}

impl SceneStep {
    /// Whether `later` can join this step: its changes' ids among the same files.
    pub fn joins(&self, later: &SceneStep) -> bool {
        if self.bundle != later.bundle {
            return true;
        }
        match (&self.ops, &later.ops) {
            (SceneOps::Held { scope, .. }, SceneOps::Held { scope: later, .. }) => {
                scope.same_ids(later)
            }
            _ => false,
        }
    }

    /// Takes a later step of the same scene that joins this one into it, as one step: undoing it
    /// takes the later changes back first.
    pub fn fold(&mut self, later: SceneStep) {
        if let (SceneOps::Held { ops, .. }, SceneOps::Held { ops: mut first, .. }) =
            (&mut self.ops, later.ops)
        {
            // Where nothing moved, a node stands as it did before the first change to it once that is
            // taken back, whatever changed it since.
            let replaced = |op: &SceneOp| match op {
                SceneOp::Replace { at, .. } => Some(at.clone()),
                _ => None,
            };
            let known: Option<HashSet<NodePath>> = ops.iter().map(replaced).collect();
            if let Some(known) = known.filter(|_| first.iter().all(|op| replaced(op).is_some())) {
                first.retain(|op| replaced(op).is_none_or(|at| !known.contains(&at)));
            }
            first.append(ops);
            *ops = first;
        }
        self.after = later.after;
        self.after_hash = later.after_hash;
    }

    /// About how many bytes the step holds.
    pub fn weight(&self) -> usize {
        let ops = match &self.ops {
            SceneOps::Held { ops, .. } => ops.iter().map(op_weight).sum(),
            SceneOps::Kept(ops) => ops.len() * (OP_BYTES + NODE_BYTES),
        };
        let original = self.original.as_ref().map_or(0, |bytes| bytes.len());
        ops + original
    }
}

/// About how many bytes a node takes held, by how many a scene file takes for one.
const NODE_BYTES: usize = 512;
const OP_BYTES: usize = 64;

fn op_weight(op: &SceneOp) -> usize {
    OP_BYTES
        + match op {
            SceneOp::Insert { node, .. } => nodes_in(node) * NODE_BYTES,
            SceneOp::Replace { .. } => NODE_BYTES,
            SceneOp::Remove { .. }
            | SceneOp::Lift { .. }
            | SceneOp::Land { .. }
            | SceneOp::Rename { .. } => 0,
        }
}

fn nodes_in(node: &SceneNode) -> usize {
    match node {
        SceneNode::Group(group) => 1 + group.children.iter().map(nodes_in).sum::<usize>(),
        SceneNode::Module(_) => 1,
    }
}
