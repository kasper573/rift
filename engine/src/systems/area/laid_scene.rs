//! An area's scene as the content lays it: each node brought down to the modules it lays, and kept
//! for as long as neither the node nor anything it is laid by is otherwise.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::grounds::AreaGiven;
use super::group::{self, FlattenError, Flattened, Flattening, GroupId, LaidBy, PlacedModule};
use super::keyed::{KeyedNodes, SceneNodeKey};
use super::{AreaDef, AreaModule};
use crate::core::content::Content;
use crate::core::ground::BuildingKey;
use crate::core::math::Rect;
use crate::core::parts::{
    Asking, KindWork, Laying, NodeEdits, PartKey, PartScene, PartSet, PartsChange, ScenePart,
    SceneRank, SceneSetting,
};
use crate::core::units::{Degrees, Meters, Seconds};
use crate::core::work::OffFrame;
use crate::part_kinds;

/// A module of an area, for as long as the node laying it stands: one of what the node lays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleKey {
    pub node: SceneNodeKey,
    pub nth: u32,
}

impl ModuleKey {
    /// Before every other in their order, or the first of them itself.
    pub const FIRST: ModuleKey = ModuleKey {
        node: SceneNodeKey(u32::MIN),
        nth: u32::MIN,
    };
    /// After every other in their order, or the last of them itself.
    pub const LAST: ModuleKey = ModuleKey {
        node: SceneNodeKey(u32::MAX),
        nth: u32::MAX,
    };
}

impl From<ModuleKey> for BuildingKey {
    fn from(ModuleKey { node, nth }: ModuleKey) -> BuildingKey {
        BuildingKey(u64::from(node.0) << 32 | u64::from(nth))
    }
}

impl From<BuildingKey> for ModuleKey {
    fn from(BuildingKey(key): BuildingKey) -> ModuleKey {
        ModuleKey {
            node: SceneNodeKey((key >> 32) as u32),
            nth: key as u32,
        }
    }
}

/// The modules of an area, which all that stands in it is made of.
pub struct AreaModules;

impl PartScene for AreaModules {
    type Key = ModuleKey;
    type Node = Flattened;
    type Given = AreaGiven;
}

pub(super) struct LaidScene {
    nodes: KeyedNodes,
    laid: PartSet<SceneNodes>,
    /// Every module, in the scene's order.
    pub modules: Arc<[PlacedModule]>,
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
            noon: def.light.sun.map(|sun| sun.azimuth),
        };
        let laid = PartSet::standing(
            &NODE_KINDS,
            before.map(|before| &before.laid),
            nodes.edits_since(stood),
            (content, Arc::new(onto)),
            off,
        );
        let modules = nodes.in_order().flat_map(|(key, node)| {
            let laid = laid_by(&laid, key).map_or(&[][..], |laid| &laid.modules);
            group::placed_by(key, node.pointer.clone(), laid.iter().cloned())
        });
        LaidScene {
            modules: modules.collect(),
            nodes,
            laid,
        }
    }

    /// What is wrong with the scene by itself, each at its place in it: what keeps it from being
    /// laid, and then what breaks a rule its node keeps alone.
    pub fn faults(&self) -> (Vec<FlattenError>, Vec<FlattenError>) {
        let (mut errors, mut refused) = (Vec::new(), Vec::new());
        for (key, node) in self.nodes.in_order() {
            let in_scene = |error: &FlattenError| error.in_scene(&node.pointer);
            if let Some(laid) = laid_by(&self.laid, key) {
                errors.extend(laid.errors.iter().map(in_scene));
                refused.extend(laid.refused.iter().map(in_scene));
            }
        }
        (errors, refused)
    }

    /// The place among its modules of the one that goes by `key`, while its node lays it.
    pub fn index_of(&self, key: ModuleKey) -> Option<usize> {
        let place = |key: ModuleKey| (self.laid.rank(key.node), key.nth);
        // The modules are in the order of their nodes' ranks.
        let found = (self.modules).binary_search_by_key(&place(key), |other| place(other.key));
        found.ok().filter(|index| self.modules[*index].key == key)
    }

    /// What laying it again cost each kind of what a node lays.
    pub fn work(&self) -> &BTreeMap<&'static str, KindWork> {
        self.laid.work()
    }

    /// The kinds of what a node lays that would be otherwise had it all been laid just now.
    pub fn stale(&self, off: &OffFrame) -> Vec<&'static str> {
        self.laid.stale(off)
    }

    /// How many nodes were looked into to tell them from those laid before.
    pub fn looked_into(&self) -> usize {
        self.nodes.looked_into()
    }

    /// Every group laid, at any depth.
    pub fn groups(&self) -> impl Iterator<Item = GroupId> {
        let laid = self.laid.every::<LaidNode>().into_iter();
        laid.flat_map(|(_, laid)| laid.0.groups.iter().copied())
    }

    /// What leads from the modules of the scene as it was laid before to these: from none where
    /// it wasn't.
    pub fn edits_since<S>(&self, was: Option<&LaidScene>) -> NodeEdits<S>
    where
        S: PartScene<Key = ModuleKey, Node = Flattened>,
    {
        let change = PartsChange::between(was.map(|was| &was.laid), &self.laid);
        let went: HashMap<SceneNodeKey, &NodeLaid> = (change.went::<LaidNode>().into_iter())
            .map(|(key, laid)| (key.node, &*laid.0))
            .collect();
        let ranked = |node| was.and_then(|was| was.laid.rank(node));
        let mut edits = NodeEdits::default();
        for (PartKey { node, .. }, laid) in change.came::<LaidNode>() {
            let rank = self.laid.rank(node).expect("a node that came stands");
            let had = went.get(&node).filter(|_| ranked(node) == Some(rank));
            let had = had.map_or(&[][..], |had| &had.modules);
            let modules = (0..).zip(&laid.0.modules);
            let other = modules.filter(|&(nth, module)| had.get(nth as usize) != Some(module));
            edits.stand.extend(other.map(|(nth, module)| {
                let key = ModuleKey { node, nth };
                (key, SceneRank(rank.0, nth), module.clone())
            }));
        }
        for (node, had) in went {
            let has = laid_by(&self.laid, node).map_or(0, |laid| laid.modules.len());
            let gone = has as u32..had.modules.len() as u32;
            edits.gone.extend(gone.map(|nth| ModuleKey { node, nth }));
        }
        edits
    }
}

/// `modules` as those of a scene that stands once, to be looked at.
pub(super) fn all_laid(modules: &[PlacedModule]) -> NodeEdits<AreaModules> {
    let stand = modules.iter().map(|placed| {
        let ModuleKey { node, nth } = placed.key;
        (
            placed.key,
            SceneRank(u64::from(node.0), nth),
            placed.laid.clone(),
        )
    });
    NodeEdits {
        gone: Vec::new(),
        stand: stand.collect(),
    }
}

/// The module nodes of an area's scene.
struct SceneNodes;

impl PartScene for SceneNodes {
    type Key = SceneNodeKey;
    type Node = AreaModule;
    type Given = LaidOnto;
}

part_kinds! {
    static NODE_KINDS: SceneNodes {
        setting OntoBounds,
        setting Noon,
        setting Respawn,
        part LaidNode,
    }
}

fn laid_by(laid: &PartSet<SceneNodes>, node: SceneNodeKey) -> Option<&NodeLaid> {
    laid.brought::<LaidNode>(node).first().map(|laid| &*laid.0)
}

/// What of its area a node may be laid by.
#[derive(Clone)]
struct LaidOnto {
    bounds: Rect<Meters>,
    noon: Option<Degrees>,
}

#[derive(PartialEq)]
struct OntoBounds(Rect<Meters>);

impl SceneSetting<SceneNodes> for OntoBounds {
    fn of(laying: &Laying<SceneNodes, Self>) -> OntoBounds {
        OntoBounds(laying.given().bounds)
    }
}

/// The way the sun stands at noon, under a sky that has one.
#[derive(PartialEq)]
struct Noon(Option<Degrees>);

impl SceneSetting<SceneNodes> for Noon {
    fn of(laying: &Laying<SceneNodes, Self>) -> Noon {
        Noon(laying.given().noon)
    }
}

#[derive(PartialEq)]
struct Respawn(Option<Seconds>);

impl SceneSetting<SceneNodes> for Respawn {
    fn of(laying: &Laying<SceneNodes, Self>) -> Respawn {
        Respawn(group::respawn_of(laying.content()))
    }
}

impl LaidBy for Asking<'_, SceneNodes, LaidNode> {
    fn bounds(&self) -> Rect<Meters> {
        self.setting::<OntoBounds>().0
    }

    fn respawn(&self) -> Option<Seconds> {
        self.setting::<Respawn>().0
    }
}

#[derive(PartialEq)]
struct LaidNode(Arc<NodeLaid>);

/// What a node lays, every pointer told from the node on.
#[derive(PartialEq)]
struct NodeLaid {
    modules: Vec<Arc<Flattened>>,
    groups: Vec<GroupId>,
    refused: Vec<FlattenError>,
    errors: Vec<FlattenError>,
}

impl ScenePart<SceneNodes> for LaidNode {
    fn of(node: &Arc<AreaModule>, asking: &Asking<SceneNodes, Self>) -> Vec<LaidNode> {
        let content = asking.content();
        let mut errors = Vec::new();
        let Flattening {
            modules,
            groups,
            refused,
        } = group::flatten_node(content, node, asking, &mut errors);
        vec![LaidNode(Arc::new(NodeLaid {
            modules: group::dressed(content, modules, &|| asking.setting::<Noon>().0),
            groups,
            refused,
            errors,
        }))]
    }
}
