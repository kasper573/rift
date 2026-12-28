//! The floors, buildings and ways of a picture, those copies bring among them, found by the ground
//! they take.

use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::content::Content;
use engine::core::math::Rect;
use engine::core::parts::{Asking, KindWork, PartScene, PartSet, PartsChange, ScenePart};
use engine::core::units::Meters;
use engine::core::work::OffFrame;
use engine::part_kinds;
use engine::systems::area::{Area, Flattened, LaidModule, ModuleKey};

use crate::views::area::shapes;

pub struct OnGround(PartSet<GroundModules>);

impl OnGround {
    /// Those of `area`, going on from the ones `before` and the area those were of.
    pub fn of(
        content: &Content,
        area: &Area,
        before: Option<(&OnGround, &Area)>,
        off: &OffFrame,
    ) -> OnGround {
        let modules = PartsChange::between(before.map(|(_, area)| &area.parts), &area.parts);
        let was = before.map(|(was, _)| &was.0);
        let given = (content, Arc::new(()));
        OnGround(PartSet::standing(
            &GROUND_KINDS,
            was,
            modules.nodes(),
            given,
            off,
        ))
    }

    /// The places among the modules of `area` of those near `reach`, in order: all that meet it, and
    /// maybe some beside it.
    pub fn near(&self, area: &Area, reach: Rect<Meters>) -> Vec<u32> {
        let near = self.0.near::<LiesOnGround>(reach).into_iter();
        let mut near: Vec<u32> = near
            .filter_map(|(key, _)| area.place_of(key.node))
            .collect();
        near.sort_unstable();
        near
    }

    pub fn work(&self) -> &BTreeMap<&'static str, KindWork> {
        self.0.work()
    }
}

struct GroundModules;

impl PartScene for GroundModules {
    type Key = ModuleKey;
    type Node = Flattened;
    type Given = ();
}

part_kinds! {
    static GROUND_KINDS: GroundModules {
        part LiesOnGround,
    }
}

#[derive(PartialEq)]
struct LiesOnGround(Rect<Meters>);

impl ScenePart<GroundModules> for LiesOnGround {
    fn of(placed: &Arc<Flattened>, asking: &Asking<GroundModules, Self>) -> Vec<LiesOnGround> {
        let half = match &placed.module {
            LaidModule::Floor(_) | LaidModule::Building(_) => 0.0,
            LaidModule::Way(way) => way.width(asking.content()).0 / 2.0,
            _ => return Vec::new(),
        };
        let bounds = shapes::laid_bounds(&placed.module).into_iter();
        bounds
            .map(|bounds| LiesOnGround(bounds.inflate(half, half)))
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.0)
    }
}
