//! The scene of an open area or saved group as the editor reads it: its nodes as the typed bundle
//! holds them, read once, each known by a [`NodeId`] and found at once by its pointer, with the
//! group holding it, what it holds and how many modules lie under it, and its modules listed in
//! tree order and by kind. The views read the scene through it, so a frame asks of the nodes it
//! shows rather than walking the scene, and nothing copies the scene to look at it.

mod edit;
mod held;
pub mod history;
mod ids;
mod index;
mod matched;
mod near;
pub mod ops;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use engine::core::content::{FolderReader, with_content};
use engine::core::math::{Pos, Rect, Size};
use engine::core::par;
use engine::core::units::Meters;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, AreaModuleKind, GroupId};

use crate::views::area::nodes::SceneBundle;
use rayon::prelude::*;

pub use edit::{NodesChanged, SceneChanges, SceneEdit, node_at, path_of, pointer_of};
pub use held::{HeldNode, HeldPlace, HeldValue, Unplaced};
pub use ids::NodeId;
pub use index::NodeGrid;
pub use matched::{NodeTold, NodesMatched};

pub struct SceneDoc {
    bundle: SceneBundle,
    index: Arc<DocIndex>,
    held: Arc<DocHeld>,
}

/// How far round a place the nearest of a kind is looked for first.
const FIRST_LOOK: Meters = Meters(32.0);

/// How a scene's nodes are known: shared by the documents of scenes whose nodes lie alike, whatever
/// each of them is.
struct DocIndex {
    generation: u32,
    /// Every node, groups before what they hold, so what a group holds follows it.
    entries: Vec<Entry>,
    top: Vec<NodeId>,
    modules: Vec<NodeId>,
    groups: Vec<NodeId>,
}

/// What a scene's nodes are: shared by the documents of bundles whose scenes read alike.
struct DocHeld {
    read: u32,
    /// The reading an edit left this scene from, and the nodes it changed.
    since: Option<(u32, Arc<NodesChanged>)>,
    kinds: HashMap<AreaModuleKind, Vec<NodeId>>,
    /// How many copies of each saved group the scene holds.
    copies: HashMap<GroupId, usize>,
    /// Where its modules lie, for those who ask what lies near a place.
    near: near::NearBy,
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
        };
        let mut held = DocHeld::since(None);
        index.top = index.ingest(bundle.nodes(), None, &mut held);
        SceneDoc {
            bundle,
            index: Arc::new(index),
            held: Arc::new(held),
        }
    }

    /// The document of `bundle`, whose scene is this one's with `nodes` changed: where none of them
    /// moved, every node is known as it is here.
    pub fn changed(&self, bundle: SceneBundle, nodes: Arc<NodesChanged>) -> SceneDoc {
        let mut held = DocHeld::since(Some((self.read(), nodes.clone())));
        if !nodes.moves.is_empty() {
            let doc = SceneDoc::of(bundle);
            let of = Arc::into_inner(doc.held).expect("a document just made is held once");
            (held.kinds, held.copies) = (of.kinds, of.copies);
            return SceneDoc {
                held: Arc::new(held),
                ..doc
            };
        }
        (held.kinds, held.copies) = (self.held.kinds.clone(), self.held.copies.clone());
        let ids: Vec<NodeId> = (nodes.changed.iter())
            .filter_map(|path| self.id_at(path))
            .collect();
        held.near = self.held.near.but_for(&ids);
        for path in &nodes.changed {
            let Some(id) = self.id_at(path) else {
                continue;
            };
            if let Some(was) = self.module(id) {
                held.unlist(id, was);
            }
            if let Some(SceneNode::Module(now)) = node_at(bundle.nodes(), path) {
                held.list(id, now);
            }
        }
        SceneDoc {
            bundle,
            index: self.index.clone(),
            held: Arc::new(held),
        }
    }

    /// The document of `bundle`, whose scene reads as this one's does: its nodes known as they
    /// are here, by the same ids, without reading the scene again.
    pub fn reading(&self, bundle: SceneBundle) -> SceneDoc {
        SceneDoc {
            bundle,
            index: self.index.clone(),
            held: self.held.clone(),
        }
    }

    /// Whether `other` is a document read from the same scene.
    pub fn reads_as(&self, other: &SceneDoc) -> bool {
        Arc::ptr_eq(&self.held, &other.held)
    }

    /// Whether every node of `other` lies where it does here, and is known by the same id.
    pub fn lies_as(&self, other: &SceneDoc) -> bool {
        Arc::ptr_eq(&self.index, &other.index)
    }

    /// The nodes changed since the scene read as `was` does, where an edit of that left this one.
    pub fn since(&self, was: &SceneDoc) -> Option<&NodesChanged> {
        let (from, nodes) = self.held.since.as_ref()?;
        (*from == was.read()).then_some(nodes)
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
        self.id_at(&path_of(pointer)?)
    }

    fn id_at(&self, path: &[usize]) -> Option<NodeId> {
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
        self.held
            .kinds
            .get(&kind)
            .into_iter()
            .flatten()
            .filter_map(|&id| self.doc_module(id))
    }

    /// Every module of `kind` whose ground meets `reach`, in tree order: what lies there costs what
    /// lies there, however much the scene holds.
    pub fn within(
        &self,
        kind: AreaModuleKind,
        reach: Rect<Meters>,
    ) -> impl Iterator<Item = DocModule<'_>> + '_ {
        let ids = self.held.near.within(self, kind, reach);
        ids.into_iter().filter_map(|id| self.doc_module(id))
    }

    /// The module of `kind` nearest `at`, by how far off `far` says each lies, with how far that is.
    pub fn nearest(
        &self,
        kind: AreaModuleKind,
        at: Pos<Meters>,
        far: impl Fn(&AreaModule) -> Option<f64>,
    ) -> Option<(DocModule<'_>, f64)> {
        let whole = self.held.near.extent(self, kind)?;
        let mut reach = FIRST_LOOK.0;
        loop {
            let around = Rect::new(at, Size::zero()).inflate(reach, reach);
            let nearest = (self.within(kind, around))
                .filter_map(|module| Some((module, far(module.module)?)))
                .min_by(|(_, one), (_, other)| one.total_cmp(other));
            if nearest.is_some_and(|(_, far)| far <= reach) || near::holds(around, whole) {
                return nearest;
            }
            reach *= 2.0;
        }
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
        par::made_once(&self.held.told, || {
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
        self.held.read
    }

    pub fn copies_of(&self, group: GroupId) -> usize {
        self.held.copies.get(&group).copied().unwrap_or(0)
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
    fn ingest(
        &mut self,
        nodes: &[SceneNode],
        parent: Option<NodeId>,
        held: &mut DocHeld,
    ) -> Vec<NodeId> {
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
                    held.list(id, module);
                }
                SceneNode::Group(group) => {
                    self.groups.push(id);
                    let modules_before = self.modules.len();
                    let children = self.ingest(&group.children, Some(id), held);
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

impl DocHeld {
    fn since(since: Option<(u32, Arc<NodesChanged>)>) -> DocHeld {
        DocHeld {
            read: ids::next_generation(),
            since,
            kinds: HashMap::new(),
            copies: HashMap::new(),
            near: near::NearBy::default(),
            told: OnceLock::new(),
        }
    }

    fn list(&mut self, id: NodeId, module: &AreaModule) {
        let alike = self.kinds.entry(module.kind()).or_default();
        alike.insert(alike.partition_point(|other| *other < id), id);
        if let AreaModule::Group(copy) = module {
            *self.copies.entry(copy.based_on).or_default() += 1;
        }
    }

    fn unlist(&mut self, id: NodeId, module: &AreaModule) {
        if let Some(alike) = self.kinds.get_mut(&module.kind())
            && let Ok(at) = alike.binary_search(&id)
        {
            alike.remove(at);
        }
        if let AreaModule::Group(copy) = module
            && let Some(count) = self.copies.get_mut(&copy.based_on)
        {
            *count -= 1;
        }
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
