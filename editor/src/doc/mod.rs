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

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use engine::core::content::{FolderReader, with_content};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, AreaModuleKind, GroupId};

use crate::views::area::nodes::SceneBundle;
use rayon::prelude::*;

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
    modules: Vec<NodeId>,
    groups: Vec<NodeId>,
    kinds: HashMap<AreaModuleKind, Vec<NodeId>>,
    /// How many copies of each saved group the scene holds.
    copies: HashMap<GroupId, usize>,
    /// What tells what each module states from anything else it could, once sought.
    told: OnceLock<Vec<blake3::Hash>>,
}

/// What a scene holds otherwise than another, whatever else the two hold in another order.
pub struct ModulesChanged<'a> {
    pub come: Vec<DocModule<'a>>,
    /// Where the other holds the modules this one doesn't.
    pub gone: HashSet<&'a str>,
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
            modules: Vec::new(),
            groups: Vec::new(),
            kinds: HashMap::new(),
            copies: HashMap::new(),
            told: OnceLock::new(),
        };
        index.top = index.ingest(bundle.nodes(), None);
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
        let path = path_of(pointer)?;
        let (first, inner) = path.split_first()?;
        let mut id = *self.index.top.get(*first)?;
        for &place in inner {
            id = *self.children(Some(id)).get(place)?;
        }
        Some(id)
    }

    pub fn node(&self, id: NodeId) -> Option<&SceneNode> {
        let entry = self.entry(id)?;
        let siblings = match entry.parent {
            None => self.nodes(),
            Some(parent) => match self.node(parent)? {
                SceneNode::Group(group) => &group.children,
                SceneNode::Module(_) => return None,
            },
        };
        siblings.get(entry.place as usize)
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
        let entry = self.entry(id)?;
        Some(entry.pointer.get_or_init(|| {
            let within = entry.parent.and_then(|parent| self.pointer(parent));
            match within {
                None => format!("/{}", entry.place),
                Some(group) => format!("{group}/children/{}", entry.place),
            }
        }))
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

    /// Every module of the scene in tree order by its id alone, for those who need to know where
    /// only few of them are.
    pub fn modules_by_id(&self) -> impl Iterator<Item = (NodeId, &AreaModule)> + '_ {
        let ids = self.index.modules.iter();
        ids.filter_map(|&id| Some((id, self.module(id)?)))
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

    /// What this scene, read by `reader`, holds otherwise than `was`, read by `was_reader`: a module
    /// that states anything else is one gone and one come.
    pub fn changed_from<'a>(
        &'a self,
        reader: &FolderReader,
        was: &'a SceneDoc,
        was_reader: &FolderReader,
    ) -> ModulesChanged<'a> {
        if self.reads_as(was) {
            return ModulesChanged {
                come: Vec::new(),
                gone: HashSet::new(),
            };
        }
        let mut left: HashMap<blake3::Hash, Vec<NodeId>> = HashMap::new();
        for (id, told) in was.index.modules.iter().zip(was.told(was_reader)) {
            left.entry(*told).or_default().push(*id);
        }
        let come = (self.index.modules.iter().zip(self.told(reader)))
            .filter(|(_, told)| left.get_mut(told).and_then(Vec::pop).is_none())
            .filter_map(|(&id, _)| self.doc_module(id))
            .collect();
        ModulesChanged {
            come,
            gone: (left.into_values().flatten())
                .filter_map(|id| was.pointer(id))
                .collect(),
        }
    }

    fn told(&self, reader: &FolderReader) -> &[blake3::Hash] {
        self.index.told.get_or_init(|| {
            let ids = &self.index.modules;
            ids.par_chunks(64)
                .flat_map_iter(|ids| {
                    let tell = |&id: &NodeId| {
                        let mut hasher = blake3::Hasher::new();
                        let told = serde_json::to_writer(&mut hasher, &self.module(id));
                        told.expect("a module of a scene read writes");
                        hasher.finalize()
                    };
                    let told: Vec<_> =
                        with_content(reader.scope().clone(), || ids.iter().map(tell).collect()).0;
                    told
                })
                .collect()
        })
    }

    /// Which reading of a scene its nodes are of: the same while the scene reads alike.
    pub fn read(&self) -> u32 {
        self.index.generation
    }

    pub fn copies_of(&self, group: GroupId) -> usize {
        self.index.copies.get(&group).copied().unwrap_or(0)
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
    /// Takes in `nodes`, held by `parent`; the ids it gave them. A scene of thousands of nodes is
    /// taken in on the frame of every edit of it, so a node costs no more than its place.
    fn ingest(&mut self, nodes: &[SceneNode], parent: Option<NodeId>) -> Vec<NodeId> {
        let mut ids = Vec::with_capacity(nodes.len());
        for (place, node) in nodes.iter().enumerate() {
            let id = NodeId {
                index: self.entries.len() as u32,
                generation: self.generation,
            };
            self.entries.push(Entry {
                place: place as u32,
                pointer: OnceLock::new(),
                parent,
                children: Vec::new(),
                descendants: 0,
                modules_inside: 0,
            });
            match node {
                SceneNode::Module(module) => {
                    self.modules.push(id);
                    self.kinds.entry(module.kind()).or_default().push(id);
                    if let AreaModule::Group(copy) = module.as_ref() {
                        *self.copies.entry(copy.based_on).or_default() += 1;
                    }
                }
                SceneNode::Group(group) => {
                    self.groups.push(id);
                    let modules_before = self.modules.len();
                    let children = self.ingest(&group.children, Some(id));
                    let descendants = self.entries.len() as u32 - id.index - 1;
                    let entry = &mut self.entries[id.index as usize];
                    entry.children = children;
                    entry.descendants = descendants;
                    entry.modules_inside = self.modules.len() - modules_before;
                }
            }
            ids.push(id);
        }
        ids
    }
}

struct Entry {
    /// Its index among its siblings.
    place: u32,
    /// Where the scene file holds it, worked out once it is first asked for.
    pointer: OnceLock<String>,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    /// How many nodes lie under it, however deep: they follow it.
    descendants: u32,
    modules_inside: usize,
}
