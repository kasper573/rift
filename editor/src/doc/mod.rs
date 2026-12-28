//! The scene of an open area or saved group as the editor reads it: its nodes as the typed bundle
//! holds them, read once, each known by a [`NodeId`] and found at once by its pointer, with the
//! group holding it, what it holds and how many modules lie under it, and its modules listed in
//! tree order and by kind. The views read the scene through it, so a frame asks of the nodes it
//! shows rather than walking the scene, and nothing copies the scene to look at it.

mod edit;
mod held;
pub mod history;
mod ids;
mod matched;
mod near;
pub mod ops;
mod tree;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use engine::core::content::{FolderReader, with_content};
use engine::core::math::{Pos, Rect, Size};
use engine::core::par;
use engine::core::units::Meters;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, AreaModuleKind, GroupId};
use imbl::{OrdMap, OrdSet};

use self::near::NearBy;
use self::tree::{DocTree, ModuleIs};
use crate::views::area::nodes::SceneBundle;
use rayon::prelude::*;

pub use edit::{NodesChanged, SceneChanges, SceneEdit, node_at, path_of, pointer_of};
pub use held::{HeldNode, HeldPlace, HeldValue, Unplaced};
pub use ids::NodeId;
pub use matched::{NodeTold, NodesMatched};
pub use near::ModuleKey;

pub struct SceneDoc {
    bundle: SceneBundle,
    tree: Arc<DocTree>,
    held: Arc<DocHeld>,
    /// Where its modules lie, for those who ask what lies near a place.
    near: Arc<NearBy>,
}

/// How far round a place the nearest of a kind is looked for first.
const FIRST_LOOK: Meters = Meters(32.0);

/// What a scene's nodes are: shared by the documents of bundles whose scenes read alike.
#[derive(Default)]
struct DocHeld {
    read: u32,
    /// The reading an edit left this scene from, and the nodes it changed.
    since: Option<(u32, Arc<NodesChanged>)>,
    kinds: HashMap<AreaModuleKind, OrdSet<NodeId>>,
    /// How many copies of each saved group the scene holds.
    copies: OrdMap<GroupId, usize>,
    /// The modules that edit took away, and the nodes that came with it.
    gone: Vec<NodeId>,
    come: Vec<NodeId>,
    /// What tells what each module states from anything else it could, once sought.
    told: OnceLock<Vec<blake3::Hash>>,
}

/// What a scene holds otherwise than another, whatever else the two hold in another order.
pub struct ModulesChanged<'a> {
    pub come: Vec<DocModule<'a>>,
    /// Where the other holds the modules this one doesn't.
    pub gone: HashSet<&'a str>,
}

/// What an edit did to the modules of a scene.
pub struct ModulesLed {
    pub gone: Vec<NodeId>,
    /// Those that came or are otherwise.
    pub stand: Vec<NodeId>,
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
        let mut held = DocHeld::since(None);
        SceneDoc {
            tree: Arc::new(DocTree::of(bundle.nodes(), &mut held)),
            held: Arc::new(held),
            near: Arc::default(),
            bundle,
        }
    }

    /// The document of `bundle`, whose scene is this one's with `nodes` changed: every node that
    /// stands in both is known as it is here, wherever it was moved to.
    pub fn changed(&self, bundle: SceneBundle, nodes: Arc<NodesChanged>) -> SceneDoc {
        let mut held = DocHeld::since(Some((self.read(), nodes.clone())));
        (held.kinds, held.copies) = (self.held.kinds.clone(), self.held.copies.clone());
        let tree = match self.tree.led(&nodes, bundle.nodes(), &mut held) {
            Some(Some(tree)) => Arc::new(tree),
            Some(None) => self.tree.clone(),
            None => {
                held = DocHeld::since(held.since);
                Arc::new(DocTree::of(bundle.nodes(), &mut held))
            }
        };
        let mut doc = SceneDoc {
            bundle,
            tree,
            held: Arc::new(held),
            near: Arc::default(),
        };
        if let Some(led) = doc.modules_since(self) {
            doc.near = Arc::new(self.near.led(&led, &doc));
        }
        doc
    }

    /// The document of `bundle`, whose scene reads as this one's does: its nodes known as they
    /// are here, by the same ids, without reading the scene again.
    pub fn reading(&self, bundle: SceneBundle) -> SceneDoc {
        SceneDoc {
            bundle,
            tree: self.tree.clone(),
            held: self.held.clone(),
            near: self.near.clone(),
        }
    }

    /// Whether `other` is a document read from the same scene.
    pub fn reads_as(&self, other: &SceneDoc) -> bool {
        Arc::ptr_eq(&self.held, &other.held)
    }

    /// Whether every node of `other` lies where it does here, and is known by the same id.
    pub fn lies_as(&self, other: &SceneDoc) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree)
    }

    /// The node here that is `id` in `other`: where neither was led from the other, that which lies
    /// where it does there.
    pub fn counterpart(&self, other: &SceneDoc, id: NodeId) -> Option<NodeId> {
        if self.tree.knows_as(&other.tree) {
            return self.tree.holds(id).then_some(id);
        }
        self.id(other.pointer(id)?)
    }

    /// The nodes changed since the scene read as `was` does, where an edit of that left this one.
    pub fn since(&self, was: &SceneDoc) -> Option<&NodesChanged> {
        let (from, nodes) = self.held.since.as_ref()?;
        (*from == was.read()).then_some(nodes)
    }

    /// What became of the modules of `was` in this scene: none where no single edit led here from it.
    pub fn modules_since(&self, was: &SceneDoc) -> Option<ModulesLed> {
        if self.reads_as(was) {
            return Some(ModulesLed {
                gone: Vec::new(),
                stand: Vec::new(),
            });
        }
        let changed = self.since(was).filter(|_| self.tree.knows_as(&was.tree))?;
        let changed = changed.changed.iter().filter_map(|path| self.tree.at(path));
        let stand: BTreeSet<NodeId> = (changed.chain(self.held.come.iter().copied()))
            .flat_map(|id| self.modules_under(id).map(|module| module.id))
            .collect();
        Some(ModulesLed {
            gone: self.held.gone.clone(),
            stand: stand.into_iter().collect(),
        })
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
        self.tree.at(&path_of(pointer)?)
    }

    pub fn node(&self, id: NodeId) -> Option<&SceneNode> {
        let (holder, place) = self.tree.stands(id)?;
        let beside = match holder {
            Some(group) => self.node(group)?.children(),
            None => self.nodes(),
        };
        beside.get(place)
    }

    pub fn holds(&self, id: NodeId) -> bool {
        self.tree.holds(id)
    }

    /// Whether `id` is among `those`, or lies in one of them.
    pub fn lies_in(&self, id: NodeId, those: &HashSet<NodeId>) -> bool {
        !those.is_empty() && self.tree.line(id).any(|id| those.contains(&id))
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
        self.tree.pointer(id)
    }

    /// How many modules lie under `id`, however deep: none under a module.
    pub fn inside(&self, id: NodeId) -> usize {
        self.tree.modules_inside(id)
    }

    /// `ids` in tree order.
    pub fn in_order(&self, ids: impl IntoIterator<Item = NodeId>) -> Vec<NodeId> {
        self.tree.in_order(ids)
    }

    /// Every module of the scene in tree order.
    pub fn modules(&self) -> impl Iterator<Item = DocModule<'_>> + '_ {
        let nodes = self.tree.under(None);
        nodes.filter_map(|id| self.doc_module(id))
    }

    /// Every module of the scene in tree order by its id alone, for those who need to know where
    /// only few of them are.
    pub fn modules_by_id(&self) -> impl Iterator<Item = (NodeId, &AreaModule)> + '_ {
        let nodes = self.tree.under(None).zip(every_node(self.nodes()));
        nodes.filter_map(|(id, node)| Some((id, node.as_module()?)))
    }

    /// Every group of the scene in tree order, with where the scene file holds it.
    pub fn groups(&self) -> impl Iterator<Item = (&str, &SceneNode)> + '_ {
        let nodes = self.tree.under(None).zip(every_node(self.nodes()));
        let groups = nodes.filter(|(_, node)| node.as_module().is_none());
        groups.filter_map(|(id, node)| Some((self.pointer(id)?, node)))
    }

    /// Every module of the scene of `kind`, in tree order.
    pub fn of_kind(&self, kind: AreaModuleKind) -> impl Iterator<Item = DocModule<'_>> + '_ {
        let ids = self.held.kinds.get(&kind).into_iter().flatten().copied();
        let ids = self.in_order(ids).into_iter();
        ids.filter_map(|id| self.doc_module(id))
    }

    /// Every module of `kind` whose ground meets `reach`, in tree order: what lies there costs what
    /// lies there, however much the scene holds.
    pub fn within(
        &self,
        kind: AreaModuleKind,
        reach: Rect<Meters>,
    ) -> impl Iterator<Item = DocModule<'_>> + '_ {
        let ids = self.near.within(self, kind, reach);
        ids.into_iter().filter_map(|id| self.doc_module(id))
    }

    /// Whether it has a module that goes by `key`, wherever it lies.
    pub fn has(&self, key: &ModuleKey) -> bool {
        self.near.has(self, key)
    }

    /// The module of `kind` nearest `at`, by how far off `far` says each lies, with how far that is.
    pub fn nearest(
        &self,
        kind: AreaModuleKind,
        at: Pos<Meters>,
        far: impl Fn(&AreaModule) -> Option<f64>,
    ) -> Option<(DocModule<'_>, f64)> {
        let all = self.near.count(self, kind);
        let mut reach = FIRST_LOOK.0;
        loop {
            let around = Rect::new(at, Size::zero()).inflate(reach, reach);
            let around: Vec<_> = self.within(kind, around).collect();
            let nearest = (around.iter())
                .filter_map(|module| Some((*module, far(module.module)?)))
                .min_by(|(_, one), (_, other)| one.total_cmp(other));
            if nearest.is_some_and(|(_, far)| far <= reach) || around.len() == all {
                return nearest;
            }
            reach *= 2.0;
        }
    }

    /// Every module under `id`, however deep, in tree order: `id` itself when it is a module.
    pub fn modules_under(&self, id: NodeId) -> impl Iterator<Item = DocModule<'_>> + '_ {
        let nodes = std::iter::once(id).chain(self.tree.under(Some(id)));
        nodes.filter_map(|id| self.doc_module(id))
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
        for ((id, _), told) in was.modules_by_id().zip(was.told(was_reader)) {
            left.entry(*told).or_default().push(id);
        }
        let come = (self.modules_by_id().zip(self.told(reader)))
            .filter(|(_, told)| left.get_mut(told).and_then(Vec::pop).is_none())
            .filter_map(|((id, _), _)| self.doc_module(id))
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
            let modules: Vec<_> = self.modules_by_id().map(|(_, module)| module).collect();
            modules
                .par_chunks(64)
                .flat_map_iter(|modules| {
                    let tell = |module: &&AreaModule| {
                        let mut hasher = blake3::Hasher::new();
                        let told = serde_json::to_writer(&mut hasher, module);
                        told.expect("a module of a scene read writes");
                        hasher.finalize()
                    };
                    let told: Vec<_> = with_content(reader.scope().clone(), || {
                        modules.iter().map(tell).collect()
                    })
                    .0;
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
        self.tree.module_count()
    }
}

/// Every node of `nodes` and under them, each before what it holds.
fn every_node(nodes: &[SceneNode]) -> impl Iterator<Item = &SceneNode> {
    let mut within = vec![nodes.iter()];
    std::iter::from_fn(move || {
        loop {
            let Some(node) = within.last_mut()?.next() else {
                within.pop();
                continue;
            };
            within.push(node.children().iter());
            return Some(node);
        }
    })
}

impl DocHeld {
    fn since(since: Option<(u32, Arc<NodesChanged>)>) -> DocHeld {
        DocHeld {
            read: ids::next_scene(),
            since,
            ..DocHeld::default()
        }
    }

    fn list(&mut self, id: NodeId, is: ModuleIs) {
        self.kinds.entry(is.kind).or_default().insert(id);
        if let Some(group) = is.copies {
            *self.copies.entry(group).or_default() += 1;
        }
    }

    fn unlist(&mut self, id: NodeId, is: ModuleIs) {
        if let Some(alike) = self.kinds.get_mut(&is.kind) {
            alike.remove(&id);
        }
        if let Some(copies) = is.copies.and_then(|group| self.copies.get_mut(&group)) {
            *copies -= 1;
        }
    }
}
