//! Where the modules of a scene lie and what they go by, each kind filed once something asks for it by
//! a place or by a [`ModuleKey`], and what is filed kept by the edit: only what one changed is filed
//! anew.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use engine::core::math::Rect;
use engine::core::parts::Places;
use engine::core::units::{Meters, Storey};
use engine::systems::area::{AreaModule, AreaModuleKind, LifeKind};
use engine::systems::build::FloorId;
use engine::systems::npc::NpcId;
use imbl::OrdMap;

use super::{ModulesLed, NodeId, SceneDoc};
use crate::views::area::shapes;

#[derive(Default)]
pub(super) struct NearBy(Mutex<HashMap<AreaModuleKind, Filed>>);

#[derive(Clone, Default)]
struct Filed {
    places: Places<NodeId>,
    grounds: OrdMap<NodeId, Rect<Meters>>,
    keys: OrdMap<NodeId, Vec<ModuleKey>>,
    /// How many modules go by each key.
    keyed: imbl::HashMap<ModuleKey, usize>,
}

/// What a module of a scene is found by, wherever it lies.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModuleKey {
    /// A life on ground of its own that `LifeKind` has a share of.
    GroundOf(LifeKind),
    /// The npc standing at a spot.
    Standing(NpcId),
    Floor(FloorId, Storey),
    /// A place by its name.
    Place(String),
}

impl ModuleKey {
    fn kind(&self) -> AreaModuleKind {
        match self {
            ModuleKey::GroundOf(_) | ModuleKey::Standing(_) => AreaModuleKind::Life,
            ModuleKey::Floor(..) => AreaModuleKind::Floor,
            ModuleKey::Place(_) => AreaModuleKind::Place,
        }
    }

    /// Those `module` is found by, one more than once where it says it so.
    pub fn of(module: &AreaModule) -> Vec<ModuleKey> {
        match module {
            AreaModule::Life(life) => {
                let on_ground = life.shares().filter(|_| !life.outline.is_empty());
                let ground = on_ground.filter_map(|(_, share)| share.what);
                let stands = shapes::standing(life).map(|(npc, _)| ModuleKey::Standing(npc));
                ground.map(ModuleKey::GroundOf).chain(stands).collect()
            }
            AreaModule::Floor(floor) => vec![ModuleKey::Floor(floor.floor, floor.storey)],
            AreaModule::Place(place) => {
                (place.name.iter().cloned()).map(ModuleKey::Place).collect()
            }
            _ => Vec::new(),
        }
    }
}

impl NearBy {
    /// Where the modules lie of `doc`, which `led` came to from the scene these are of.
    pub fn led(&self, led: &ModulesLed, doc: &SceneDoc) -> NearBy {
        let mut filed = (self.0.lock().unwrap_or_else(PoisonError::into_inner)).clone();
        for (kind, filed) in &mut filed {
            for &id in led.gone.iter().chain(&led.stand) {
                filed.take(id);
            }
            for &id in &led.stand {
                if let Some(module) = doc.module(id).filter(|module| module.kind() == *kind) {
                    filed.put(id, module);
                }
            }
        }
        NearBy(Mutex::new(filed))
    }

    /// The modules of `kind` of `doc`, whose places these are, that meet `reach`, in tree order.
    pub fn within(&self, doc: &SceneDoc, kind: AreaModuleKind, reach: Rect<Meters>) -> Vec<NodeId> {
        self.of_kind(doc, kind, |filed| {
            let near = filed.places.within(reach).into_iter();
            let near = near.filter(|id| filed.grounds.get(id).is_some_and(|at| meets(*at, reach)));
            doc.in_order(near)
        })
    }

    /// Whether a module of `doc` goes by `key`.
    pub fn has(&self, doc: &SceneDoc, key: &ModuleKey) -> bool {
        self.of_kind(doc, key.kind(), |filed| filed.keyed.contains_key(key))
    }

    /// How many modules of `kind` of `doc` lie anywhere.
    pub fn count(&self, doc: &SceneDoc, kind: AreaModuleKind) -> usize {
        self.of_kind(doc, kind, |filed| filed.grounds.len())
    }

    fn of_kind<R>(&self, doc: &SceneDoc, kind: AreaModuleKind, ask: impl FnOnce(&Filed) -> R) -> R {
        let mut filed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        ask(filed.entry(kind).or_insert_with(|| {
            let mut filed = Filed::default();
            for module in doc.of_kind(kind) {
                filed.put(module.id, module.module);
            }
            filed
        }))
    }
}

impl Filed {
    fn put(&mut self, id: NodeId, module: &AreaModule) {
        if let Some(ground) = ground_of(module) {
            self.places.put(id, ground);
            self.grounds.insert(id, ground);
        }
        let keys = ModuleKey::of(module);
        for key in &keys {
            *self.keyed.entry(key.clone()).or_default() += 1;
        }
        if !keys.is_empty() {
            self.keys.insert(id, keys);
        }
    }

    fn take(&mut self, id: NodeId) {
        if let Some(ground) = self.grounds.remove(&id) {
            self.places.take(id, ground);
        }
        for key in self.keys.remove(&id).into_iter().flatten() {
            if let Some(count) = self.keyed.get_mut(&key) {
                *count -= 1;
                if *count == 0 {
                    self.keyed.remove(&key);
                }
            }
        }
    }
}

/// The ground `module` takes by what it says itself: a way that says no width of its own takes its
/// line alone.
fn ground_of(module: &AreaModule) -> Option<Rect<Meters>> {
    let bounds = shapes::bounds(module, None)?;
    let half = match module {
        AreaModule::Way(way) => way.width.map_or(0.0, |width| width.0 / 2.0),
        _ => 0.0,
    };
    Some(bounds.inflate(half, half))
}

/// Whether `a` and `b` share a point, edges included.
fn meets(a: Rect<Meters>, b: Rect<Meters>) -> bool {
    a.min().x <= b.max().x
        && b.min().x <= a.max().x
        && a.min().y <= b.max().y
        && b.min().y <= a.max().y
}
