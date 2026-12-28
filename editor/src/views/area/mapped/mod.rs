//! What the map of a scene holds of each of its modules, whatever the ground under it: made again for
//! what an edit changed, and for nothing else.

pub(super) mod cast;
pub(super) mod on_ground;

use std::sync::Arc;

use engine::core::content::Content;
use engine::core::math::{Pos, Rect};
use engine::core::parts::{
    Asking, Laying, PartKey, PartScene, PartTally, ScenePart, SceneRank, SceneSetting,
};
use engine::core::units::Meters;
use engine::part_kinds;
use engine::systems::actor::Hitbox;
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::{AreaModule, SceneNode, Thing, group};
use engine::systems::movement::Bodies;
use engine::systems::npc::NpcDef;

use super::shapes::{self, MarkShape};
use super::{draw, hour, overlays, placement};
use crate::doc::NodeId;
use crate::project::IdPaths;

/// The scene's document orders its nodes, so nothing is made again for being moved in it.
pub(super) const IN_NO_ORDER: SceneRank = SceneRank(0, 0);

/// The modules of a scene as the map holds them.
pub(super) struct MappedScene;

impl PartScene for MappedScene {
    type Key = NodeId;
    type Node = AreaModule;
    type Given = MappedOn;
}

pub(super) struct MappedOn {
    pub ground: Rect<Meters>,
    pub bodies: Bodies,
}

part_kinds! {
    pub(super) static MAPPED_KINDS: MappedScene {
        setting MappedSpan,
        setting WalkedBy,
        part Mapped,
        part OutlinedUnasked,
        part MayFollowSky,
    }
}

/// The ground the scene lies on in all.
#[derive(PartialEq)]
struct MappedSpan(Rect<Meters>);

impl SceneSetting<MappedScene> for MappedSpan {
    fn of(laying: &Laying<MappedScene, Self>) -> MappedSpan {
        MappedSpan(laying.given().ground)
    }
}

#[derive(PartialEq)]
struct WalkedBy(Bodies);

impl SceneSetting<MappedScene> for WalkedBy {
    fn of(laying: &Laying<MappedScene, Self>) -> WalkedBy {
        WalkedBy(laying.given().bodies)
    }
}

/// What a module that takes room is marked with, whatever ground it lies on.
#[derive(PartialEq)]
pub(super) struct Mapped {
    pub shape: Arc<FootingShape>,
    pub selectable: bool,
    pub stands: Meters,
    pub drawn_unasked: bool,
}

impl ScenePart<MappedScene> for Mapped {
    fn of(module: &Arc<AreaModule>, asking: &Asking<MappedScene, Self>) -> Vec<Mapped> {
        let content = asking.content();
        let copy = match &**module {
            AreaModule::Group(_) => {
                let MappedSpan(span) = *asking.setting();
                covered_by_copy(content, module.clone(), span)
            }
            _ => None,
        };
        let mapped = shapes::bounds(module, copy).map(|bounds| {
            let WalkedBy(bodies) = asking.setting();
            Mapped {
                shape: Arc::new(FootingShape::of(content, content, module, bounds, bodies)),
                selectable: super::is_selectable(module),
                stands: standing_height(content, module),
                drawn_unasked: overlays::shown_unasked(module)
                    && !overlays::outlined_on_ground(content, content, module),
            }
        });
        mapped.into_iter().collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.shape.bounds)
    }

    fn tally(&self, _: PartKey<NodeId>, tally: &mut PartTally) {
        tally.add(StandsTall(self.stands));
    }
}

/// What a copy of a saved group covers on the ground, which spans `span`, by what it brings.
fn covered_by_copy(
    content: &Content,
    copy: Arc<AreaModule>,
    span: Rect<Meters>,
) -> Option<Rect<Meters>> {
    let copy = SceneNode::Module(copy);
    let brought = group::flatten(content, std::slice::from_ref(&copy), span, &mut Vec::new());
    placement::covered(&brought.modules)
}

/// How high a body stands, ordered from the lowest.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct StandsTall(pub Meters);

impl Eq for StandsTall {}

impl PartialOrd for StandsTall {
    fn partial_cmp(&self, other: &StandsTall) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for StandsTall {
    fn cmp(&self, other: &StandsTall) -> std::cmp::Ordering {
        self.0.0.total_cmp(&other.0.0)
    }
}

/// The room of a module the viewport outlines on the ground though nothing asks for it.
#[derive(PartialEq)]
pub(super) struct OutlinedUnasked(pub Rect<Meters>);

impl ScenePart<MappedScene> for OutlinedUnasked {
    fn of(module: &Arc<AreaModule>, asking: &Asking<MappedScene, Self>) -> Vec<OutlinedUnasked> {
        let content = asking.content();
        let is_outlined = overlays::shown_unasked(module)
            && overlays::outlined_on_ground(content, content, module);
        let mapped = asking.own::<Mapped>().iter().filter(|_| is_outlined);
        mapped
            .map(|mapped| OutlinedUnasked(mapped.shape.bounds))
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.0)
    }
}

/// The room of a module the sky may make something of.
#[derive(PartialEq)]
pub(super) struct MayFollowSky(pub Rect<Meters>);

impl ScenePart<MappedScene> for MayFollowSky {
    fn of(module: &Arc<AreaModule>, asking: &Asking<MappedScene, Self>) -> Vec<MayFollowSky> {
        let may = hour::may_follow_sky(asking.content(), module);
        let mapped = asking.own::<Mapped>().iter().filter(|_| may);
        mapped
            .map(|mapped| MayFollowSky(mapped.shape.bounds))
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.0)
    }
}

/// Where a module lies on the ground, whatever the ground's height there.
#[derive(PartialEq)]
pub(super) struct FootingShape {
    pub bounds: Rect<Meters>,
    /// The rectangle a glance at it measures: a prop's footprint.
    pub glanced: Rect<Meters>,
    /// The ways round it on the ground: those it was drawn with, else that round its rectangle.
    pub outlines: Vec<Vec<Pos<Meters>>>,
    pub marked: MarkShape,
}

impl FootingShape {
    /// The shape of `module`, whose ids are among `ids`' files.
    pub fn of(
        content: &Content,
        ids: &impl IdPaths,
        module: &AreaModule,
        bounds: Rect<Meters>,
        walked_by: &Bodies,
    ) -> FootingShape {
        let prop = prop_of(content, ids, module);
        let glanced = match (module, prop) {
            (AreaModule::Thing(thing), Some(prop)) => {
                (prop.footprint).bounds(thing.at, thing.turn, thing.scale)
            }
            _ => None,
        };
        let drawn: &[Vec<Pos<Meters>>] = match module {
            AreaModule::Life(life) => std::slice::from_ref(&life.outline),
            AreaModule::Place(place) => &place.outlines,
            _ => &[],
        };
        let mut outlines: Vec<_> = (drawn.iter())
            .filter(|outline| !outline.is_empty())
            .cloned()
            .collect();
        if outlines.is_empty() {
            outlines.push(engine::core::geometry::corners(bounds).to_vec());
        }
        FootingShape {
            bounds,
            glanced: glanced.unwrap_or(bounds),
            outlines,
            marked: MarkShape::of(module, bounds, prop, walked_by.radius),
        }
    }
}

fn prop_of<'c>(
    content: &'c Content,
    ids: &impl IdPaths,
    module: &AreaModule,
) -> Option<&'c PropDef> {
    let AreaModule::Thing(Thing {
        prop: Some(prop), ..
    }) = module
    else {
        return None;
    };
    draw::loaded(content, ids, *prop)
}

/// How high the model of `prop` stands: none of a prop without one.
pub(super) fn model_height(content: &Content, prop: PropId) -> Option<Meters> {
    let model = prop.get(content).model.as_ref()?;
    let bounds = content.model(&model.path())?.bounds;
    Some(Meters(f64::from(bounds.max.y - bounds.min.y)))
}

/// How tall a module stands over the ground, for picking it by its body: one who stands somewhere by
/// the hitbox of its npc, a thing that is used by its prop; nothing for the flat ones, nor for props, which the
/// picture itself picks.
fn standing_height(content: &Content, module: &AreaModule) -> Meters {
    let stands = match module {
        AreaModule::Thing(Thing {
            used: Some(_),
            prop: Some(prop),
            ..
        }) => (content.table().get(*prop)).and_then(|_: &PropDef| model_height(content, *prop)),
        AreaModule::Life(life) => shapes::standing(life)
            .and_then(|(npc, _)| content.table::<NpcDef>().get(npc))
            .map(|npc| {
                let Hitbox(body) = npc.appearance(content).hitbox(content);
                body.height
            }),
        _ => None,
    };
    stands.unwrap_or(Meters(0.0))
}
