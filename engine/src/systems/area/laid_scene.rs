//! An area's scene as the content lays it: each node brought down to the modules it lays, and kept
//! for as long as neither the node nor anything it is laid by is otherwise.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};

use super::group::{self, FlattenError, Flattened, FlattenedOnto, Flattening, GroupId};
use super::keyed::{KeyedNodes, SceneNodeKey};
use super::{AreaDef, AreaModule, TerrainId};
use crate::core::content::Content;
use crate::core::math::Rect;
use crate::core::parts::{
    Asking, GivenToParts, KindWork, Laying, NodeEdits, PartKinds, PartScene, PartSet, PartsChange,
    ScenePart, SceneRank, SceneSetting,
};
use crate::core::units::{Degrees, Meters, Seconds};
use crate::core::work::OffFrame;

/// A module of an area, for as long as the node laying it stands: one of what the node lays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleKey {
    pub node: SceneNodeKey,
    pub nth: u32,
}

/// The modules of an area, which all that stands in it is made of.
pub struct AreaModules;

impl PartScene for AreaModules {
    type Key = ModuleKey;
    type Node = Flattened;
}

pub(super) struct LaidScene {
    nodes: KeyedNodes,
    laid: PartSet<SceneNodes>,
    /// Every module, in the scene's order, and what each goes by.
    pub modules: Vec<Flattened>,
    pub keys: Vec<ModuleKey>,
}

impl LaidScene {
    /// The scene of `def` as `content` lays it, where it may have been laid `before`.
    pub fn of(
        content: &Content,
        def: &AreaDef,
        before: Option<&LaidScene>,
        off: &OffFrame,
    ) -> LaidScene {
        let none = KeyedNodes::default();
        let stood = before.map_or(&none, |before| &before.nodes);
        let nodes = stood.after(content, &def.scene);
        let onto = LaidOnto {
            bounds: def.size.bounds(),
            terrains: def.terrains.in_order(),
            noon: def.light.sun.map(|sun| sun.azimuth),
            respawn: group::respawn_of(content),
        };
        let laid = PartSet::standing(
            &NODE_KINDS,
            before.map(|before| &before.laid),
            nodes.edits_since(stood),
            (content, GivenToParts::default().with(Arc::new(onto))),
            off,
        );
        let (mut modules, mut keys) = (Vec::new(), Vec::new());
        for (node, pointer) in nodes.pointed() {
            let laid = laid_by(&laid, node).map_or(&[][..], |laid| &laid.modules);
            modules.extend(laid.iter().map(|module| module.in_scene(pointer)));
            keys.extend((0..).zip(laid).map(|(nth, _)| ModuleKey { node, nth }));
        }
        LaidScene {
            nodes,
            laid,
            modules,
            keys,
        }
    }

    /// What is wrong with the scene by itself, each at its place in it: what keeps it from being
    /// laid, and then what breaks a rule its node keeps alone.
    pub fn faults(&self) -> (Vec<FlattenError>, Vec<FlattenError>) {
        let (mut errors, mut refused) = (Vec::new(), Vec::new());
        for (key, pointer) in self.nodes.pointed() {
            let in_scene = |error: &FlattenError| FlattenError {
                at: error.at.in_scene(pointer),
                problem: error.problem.clone(),
            };
            if let Some(laid) = laid_by(&self.laid, key) {
                errors.extend(laid.errors.iter().map(in_scene));
                refused.extend(laid.refused.iter().map(in_scene));
            }
        }
        (errors, refused)
    }

    /// What laying it again cost each kind of what a node lays.
    pub fn work(&self) -> &BTreeMap<&'static str, KindWork> {
        self.laid.work()
    }

    /// Every group laid, at any depth.
    pub fn groups(&self) -> impl Iterator<Item = GroupId> {
        let laid = self.laid.every::<LaidNode>().into_iter();
        laid.flat_map(|(_, laid)| laid.0.groups.iter().copied())
    }

    /// What leads from the modules of the scene as it was laid before to these: from none where
    /// it wasn't.
    pub fn edits_since(&self, was: Option<&LaidScene>) -> NodeEdits<AreaModules> {
        let change = PartsChange::between(was.map(|was| &was.laid), &self.laid);
        let went: HashMap<SceneNodeKey, usize> = (change.went::<LaidNode>().into_iter())
            .map(|(key, laid)| (key.node, laid.0.modules.len()))
            .collect();
        let mut edits = NodeEdits::default();
        for (key, laid) in change.came::<LaidNode>() {
            let rank = self.laid.rank(key.node).expect("a node that came stands");
            for (nth, module) in (0..).zip(&laid.0.modules) {
                let key = ModuleKey {
                    node: key.node,
                    nth,
                };
                edits
                    .stand
                    .push((key, SceneRank(rank.0, nth), module.clone()));
            }
        }
        for (node, had) in went {
            let has = laid_by(&self.laid, node).map_or(0, |laid| laid.modules.len());
            let gone = has as u32..had as u32;
            edits.gone.extend(gone.map(|nth| ModuleKey { node, nth }));
        }
        edits
    }
}

/// `modules` as those of a scene that stands once, to be looked at.
pub(super) fn all_laid(modules: &[Flattened]) -> NodeEdits<AreaModules> {
    let keyed = (0..).zip(modules).map(|(nth, module)| {
        let node = SceneNodeKey(nth);
        let rank = SceneRank(u64::from(nth), 0);
        (ModuleKey { node, nth: 0 }, rank, Arc::new(module.clone()))
    });
    NodeEdits {
        gone: Vec::new(),
        stand: keyed.collect(),
    }
}

/// The module nodes of an area's scene.
struct SceneNodes;

impl PartScene for SceneNodes {
    type Key = SceneNodeKey;
    type Node = AreaModule;
}

static NODE_KINDS: LazyLock<PartKinds<SceneNodes>> = LazyLock::new(|| {
    PartKinds::default()
        .setting::<LaidOnto>()
        .part::<LaidNode>()
});

fn laid_by(laid: &PartSet<SceneNodes>, node: SceneNodeKey) -> Option<&NodeLaid> {
    laid.brought::<LaidNode>(node).first().map(|laid| &*laid.0)
}

/// What of its area and its game any node may be laid by.
#[derive(Clone, PartialEq)]
struct LaidOnto {
    bounds: Rect<Meters>,
    terrains: Vec<TerrainId>,
    /// The way the sun stands at noon, under a sky that has one.
    noon: Option<Degrees>,
    respawn: Option<Seconds>,
}

impl SceneSetting<SceneNodes> for LaidOnto {
    fn of(laying: &Laying<SceneNodes>) -> LaidOnto {
        laying.given::<LaidOnto>().clone()
    }
}

struct LaidNode(Arc<NodeLaid>);

/// What a node lays, every pointer told from the node on.
struct NodeLaid {
    modules: Vec<Arc<Flattened>>,
    groups: Vec<GroupId>,
    refused: Vec<FlattenError>,
    errors: Vec<FlattenError>,
}

/// One laid again is another, however alike it came out.
impl PartialEq for LaidNode {
    fn eq(&self, other: &LaidNode) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl ScenePart<SceneNodes> for LaidNode {
    fn of(node: &Arc<AreaModule>, asking: &Asking<SceneNodes>) -> Vec<LaidNode> {
        let (content, onto) = (asking.content(), asking.setting::<LaidOnto>());
        let ground = FlattenedOnto {
            bounds: onto.bounds,
            terrains: Some(&onto.terrains),
        };
        let mut errors = Vec::new();
        let mut laid = group::flatten_node(content, node, (ground, onto.respawn), &mut errors);
        laid.dress(content, onto.noon);
        let Flattening {
            modules,
            groups,
            refused,
        } = laid;
        vec![LaidNode(Arc::new(NodeLaid {
            modules: modules.into_iter().map(Arc::new).collect(),
            groups,
            refused,
            errors,
        }))]
    }
}
