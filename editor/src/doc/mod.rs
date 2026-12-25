//! The scene of an open area or saved group as the editor reads it: its nodes as the typed bundle
//! holds them, read once, each known by a [`NodeId`] and found at once by its pointer, with the
//! group holding it, what it holds and how many modules lie under it, and its modules listed in
//! tree order and by kind. The views read the scene through it, so a frame asks of the nodes it
//! shows rather than walking the scene, and nothing copies the scene to look at it.

mod derived;
mod edit;
pub mod history;
mod ids;
mod index;
pub mod ops;

use std::collections::HashMap;
use std::sync::Arc;

use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, AreaModuleKind};

use crate::views::area::nodes::SceneBundle;

pub use derived::Derived;
pub use edit::{SceneChanges, SceneEdit, node_at, path_of, pointer_of};
pub use ids::NodeId;
pub use index::NodeGrid;

pub struct SceneDoc {
    bundle: SceneBundle,
    index: Arc<DocIndex>,
}

/// How a scene's nodes are known: shared by the documents of bundles whose scenes read alike.
struct DocIndex {
    generation: u32,
    /// Every node, groups before what they hold, so what a group holds follows it.
    entries: Vec<Entry>,
    top: Vec<NodeId>,
    by_pointer: HashMap<Arc<str>, NodeId>,
    modules: Vec<NodeId>,
    groups: Vec<NodeId>,
    kinds: HashMap<AreaModuleKind, Vec<NodeId>>,
}

/// A module of a document, where the scene file holds it.
#[derive(Clone, Copy)]
pub struct DocModule<'a> {
    pub id: NodeId,
    pub pointer: &'a str,
    pub module: &'a AreaModule,
}

impl SceneDoc {
    /// The document of `bundle`'s scene.
    pub fn of(bundle: SceneBundle) -> SceneDoc {
        let mut index = DocIndex {
            generation: ids::next_generation(),
            entries: Vec::new(),
            top: Vec::new(),
            by_pointer: HashMap::new(),
            modules: Vec::new(),
            groups: Vec::new(),
            kinds: HashMap::new(),
        };
        index.top = index.ingest(bundle.nodes(), None, "", &mut Vec::new());
        SceneDoc {
            bundle,
            index: Arc::new(index),
        }
    }

    /// The document of `bundle`, whose scene reads as this one's does: its nodes known as they
    /// are here, by the same ids, without reading the scene again.
    pub fn reading(&self, bundle: SceneBundle) -> SceneDoc {
        SceneDoc {
            bundle,
            index: self.index.clone(),
        }
    }

    /// Whether `other` knows its nodes as this one does: a document read from the same scene.
    pub fn reads_as(&self, other: &SceneDoc) -> bool {
        Arc::ptr_eq(&self.index, &other.index)
    }

    /// The bundle the document reads, as its files read when it was read.
    pub fn bundle(&self) -> &SceneBundle {
        &self.bundle
    }

    /// The scene's nodes as the bundle holds them.
    pub fn nodes(&self) -> &[SceneNode] {
        self.bundle.nodes()
    }

    /// The node at `pointer` in the scene file.
    pub fn id(&self, pointer: &str) -> Option<NodeId> {
        self.index.by_pointer.get(pointer).copied()
    }

    pub fn node(&self, id: NodeId) -> Option<&SceneNode> {
        let entry = self.entry(id)?;
        let (last, groups) = entry.path.split_last()?;
        let mut siblings = self.nodes();
        for &index in groups {
            siblings = match siblings.get(index as usize)? {
                SceneNode::Group(group) => &group.children,
                SceneNode::Module(_) => return None,
            };
        }
        siblings.get(*last as usize)
    }

    /// The node at `pointer` in the scene file.
    pub fn at(&self, pointer: &str) -> Option<&SceneNode> {
        self.node(self.id(pointer)?)
    }

    pub fn module(&self, id: NodeId) -> Option<&AreaModule> {
        self.node(id)?.as_module()
    }

    /// Where the scene file holds `id`.
    pub fn pointer(&self, id: NodeId) -> Option<&str> {
        self.entry(id).map(|entry| &*entry.pointer)
    }

    /// The group holding `id`, none at the top.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.entry(id)?.parent
    }

    /// The nodes `group` holds, the top of the scene for none.
    pub fn children(&self, group: Option<NodeId>) -> &[NodeId] {
        match group {
            None => &self.index.top,
            Some(id) => self.entry(id).map_or(&[], |entry| &entry.children),
        }
    }

    /// How many modules lie under `id`, however deep: none under a module.
    pub fn inside(&self, id: NodeId) -> usize {
        self.entry(id).map_or(0, |entry| entry.modules_inside)
    }

    /// Every module of the scene in tree order.
    pub fn modules(&self) -> impl Iterator<Item = DocModule<'_>> + '_ {
        self.index
            .modules
            .iter()
            .filter_map(|&id| self.doc_module(id))
    }

    /// Every group of the scene in tree order, with where the scene file holds it.
    pub fn groups(&self) -> impl Iterator<Item = (&str, &SceneNode)> + '_ {
        let groups = self.index.groups.iter();
        groups.filter_map(|&id| Some((self.pointer(id)?, self.node(id)?)))
    }

    /// Every module of the scene of `kind`, in tree order.
    pub fn of_kind(&self, kind: AreaModuleKind) -> impl Iterator<Item = DocModule<'_>> + '_ {
        self.index
            .kinds
            .get(&kind)
            .into_iter()
            .flatten()
            .filter_map(|&id| self.doc_module(id))
    }

    /// Every module under `id`, however deep, in tree order: `id` itself when it is a module.
    pub fn modules_under(&self, id: NodeId) -> impl Iterator<Item = DocModule<'_>> + '_ {
        let range = self
            .entry(id)
            .map_or(0..0, |entry| id.index..id.index + 1 + entry.descendants);
        let first = self
            .index
            .modules
            .partition_point(|module| module.index < range.start);
        self.index.modules[first..]
            .iter()
            .take_while(move |module| module.index < range.end)
            .filter_map(|&id| self.doc_module(id))
    }

    /// The module at `pointer`, with where it is.
    pub fn module_at(&self, pointer: &str) -> Option<DocModule<'_>> {
        self.doc_module(self.id(pointer)?)
    }

    pub fn doc_module(&self, id: NodeId) -> Option<DocModule<'_>> {
        Some(DocModule {
            id,
            pointer: self.pointer(id)?,
            module: self.module(id)?,
        })
    }

    /// How many modules the scene holds.
    pub fn module_count(&self) -> usize {
        self.index.modules.len()
    }

    fn entry(&self, id: NodeId) -> Option<&Entry> {
        (id.generation == self.index.generation)
            .then(|| self.index.entries.get(id.index as usize))
            .flatten()
    }
}

impl DocIndex {
    /// Takes in `nodes`, held by `parent` at `prefix` along `path`; the ids it gave them. A
    /// scene of thousands of nodes is taken in at every edit of it, so a node costs its pointer
    /// and its path, each kept once.
    fn ingest(
        &mut self,
        nodes: &[SceneNode],
        parent: Option<NodeId>,
        prefix: &str,
        path: &mut Vec<u32>,
    ) -> Vec<NodeId> {
        let mut ids = Vec::with_capacity(nodes.len());
        for (index, node) in nodes.iter().enumerate() {
            let id = NodeId {
                index: self.entries.len() as u32,
                generation: self.generation,
            };
            let pointer: Arc<str> = format!("{prefix}/{index}").into();
            path.push(index as u32);
            self.entries.push(Entry {
                pointer: pointer.clone(),
                path: path.as_slice().into(),
                parent,
                children: Vec::new(),
                descendants: 0,
                modules_inside: 0,
            });
            self.by_pointer.insert(pointer.clone(), id);
            match node {
                SceneNode::Module(module) => {
                    self.modules.push(id);
                    self.kinds.entry(module.kind()).or_default().push(id);
                }
                SceneNode::Group(group) => {
                    self.groups.push(id);
                    let modules_before = self.modules.len();
                    let children = self.ingest(
                        &group.children,
                        Some(id),
                        &format!("{pointer}/children"),
                        path,
                    );
                    let descendants = self.entries.len() as u32 - id.index - 1;
                    let entry = &mut self.entries[id.index as usize];
                    entry.children = children;
                    entry.descendants = descendants;
                    entry.modules_inside = self.modules.len() - modules_before;
                }
            }
            path.pop();
            ids.push(id);
        }
        ids
    }
}

struct Entry {
    pointer: Arc<str>,
    /// Its index among its siblings, and those of each group above it, from the top.
    path: Box<[u32]>,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    /// How many nodes lie under it, however deep: they follow it.
    descendants: u32,
    modules_inside: usize,
}
