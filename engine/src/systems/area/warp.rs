use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::object::Entered;
use super::transition::Crossing;
use super::{AreaId, AreaTag, ObjectShape, Warps};
use crate::core::content::{Content, SchemaMark};
use crate::core::math::Pos;
use crate::core::script::{Arrow, Compiler, EffectDef, NEXT, ScriptFault, Vocabulary};
use crate::core::script::{EffectCall, Expr, Fill, OwnerRow, Reach, Scripts};
use crate::core::text::LineText;
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, Storey};
use crate::systems::aim::{self as effects, Aimed, Reaching};
use crate::systems::area::Place;
use crate::systems::area_instance::AreaInstanceWorld;
use crate::systems::messages;
use crate::systems::mount::CrossingRide;
use crate::systems::npc::Npc;
use crate::systems::player::roster::ServerRoster;
use crate::systems::player::{self, SpawnPoint};
use crate::systems::{WorldArea, area_instance, dialogue, held_ground, mount, movement, reach};

/// An object that surely takes whoever steps onto it to `to`.
#[derive(Clone, Debug)]
pub struct WarpObject {
    pub name: String,
    pub shape: ObjectShape,
    pub to: Place,
}

/// The doorways of `area` of `content`.
pub fn warp_objects(content: &Content, area: AreaId) -> &[WarpObject] {
    &super::load(content, area).doorways
}

/// The doorways among `modules`, the placed modules of `area`, as `scripts` say.
pub(super) fn doorways(
    scripts: &Scripts,
    area: AreaId,
    modules: &[super::Flattened],
) -> Vec<WarpObject> {
    doorways_among(scripts, area, modules)
        .map(|(_, object, to)| WarpObject {
            name: object.name.clone().unwrap_or_default(),
            shape: object.shape.clone(),
            to,
        })
        .collect()
}

/// The objects among `modules`, the placed modules of `area`, that `scripts` make doorways: each
/// with its index among them and where it takes whoever steps onto it.
pub(super) fn doorways_among<'a>(
    scripts: &'a Scripts,
    area: AreaId,
    modules: &'a [super::Flattened],
) -> impl Iterator<Item = (u32, &'a super::ObjectDef, Place)> + 'a {
    super::objects(modules).filter_map(move |(index, object)| {
        Some((
            index,
            object,
            doorway(scripts, OwnerRow::of_object(area, index))?,
        ))
    })
}

/// Where an object surely takes whoever steps onto it, if it is a doorway: an object whose
/// script may only send someone off after a test or a question (a guard turning people back) is
/// none.
pub fn doorway(scripts: &Scripts, object: OwnerRow) -> Option<Place> {
    scripts
        .may_do(object)
        .surely_on::<Entered, Warps>()
        .next()
        .map(|warps| warps.0)
}

/// Moves an actor to a place, setting its spawn point.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("area"))]
pub struct Warp {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub to: Fill<Place>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for Warp {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_anywhere(cx, &self.who)?;
        let to = cx.place(&self.to)?;
        if to.area.get(cx.content).private.is_some() {
            return Err(ScriptFault::new(
                "warps into an instance",
                "an enter_instance effect, the only way into an instanced area",
            ));
        }
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_anywhere(world, cx, &who);
            let nobody = messages::of(world.resource::<Content>())
                .map
                .nobody_to_warp()
                .to_owned();
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching {
                    done: NEXT,
                    refused: None,
                    nobody: Some(nobody.as_str()),
                },
                move |world, actor| warp(world, actor, to),
            )
        }))
    }
    fn reach(&self, cx: &Compiler) -> Vec<Reach> {
        cx.peek_place(&self.to)
            .map(|place| Reach::new(Warps(place)))
            .into_iter()
            .collect()
    }
}

/// Moves an actor to their spawn point in the area they stand in: where they last arrived in it,
/// and where they come back after a fall. It is a warp like any other.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::System.with("area"))]
pub struct ReturnToSpawn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for ReturnToSpawn {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_anywhere(cx, &self.who)?;
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_anywhere(world, cx, &who);
            let nobody = messages::of(world.resource::<Content>())
                .map
                .nobody_to_warp()
                .to_owned();
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching {
                    done: NEXT,
                    refused: None,
                    nobody: Some(nobody.as_str()),
                },
                |world, actor| {
                    let spawn = world.get::<SpawnPoint>(actor).map(|spawn| spawn.0);
                    let area = world.get::<AreaTag>(actor).map(|tag| tag.area);
                    let (Some(at), Some(area)) = (spawn, area) else {
                        let words = &messages::of(world.resource::<Content>()).map;
                        return Err(LineText::from(words.no_spawn_point()));
                    };
                    warp(world, actor, Place::ground(area, at))
                },
            )
        }))
    }
}

/// Moves an actor to where another stands, setting its spawn point.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::System.with("area"))]
pub struct WarpToActor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub to: Expr,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for WarpToActor {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_anywhere(cx, &self.who)?;
        let to = cx.actor_anywhere(Some(&self.to))?;
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_anywhere(world, cx, &who);
            let stands = match effects::aimed_anywhere(world, cx, &to) {
                Aimed::Here(other) => standing(world, other),
                Aimed::Elsewhere(client) => world
                    .get_resource::<ServerRoster>()
                    .and_then(|roster| roster.place_of(client)),
                Aimed::Nobody => None,
            };
            let nobody = messages::of(world.resource::<Content>())
                .map
                .nobody_to_warp()
                .to_owned();
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching {
                    done: NEXT,
                    refused: None,
                    nobody: Some(nobody.as_str()),
                },
                move |world, actor| {
                    let Some(stands) = stands else {
                        let words = &messages::of(world.resource::<Content>()).map;
                        return Err(LineText::from(words.nobody_to_warp_to()));
                    };
                    warp(world, actor, stands)
                },
            )
        }))
    }
}

pub fn warp(world: &mut World, actor: Entity, to: Place) -> Result<(), LineText> {
    let here = world.get::<AreaTag>(actor).map(|tag| tag.area);
    if here != Some(to.area) && world.get::<Npc>(actor).is_some() {
        let words = &messages::of(world.resource::<Content>()).map;
        return Err(LineText::from(words.npcs_stay()));
    }
    let instanced = to.area.get(world.resource::<Content>()).private.is_some();
    if here != Some(to.area) && instanced {
        let words = &messages::of(world.resource::<Content>()).map;
        return Err(LineText::from(words.no_following_into_instance()));
    }
    dialogue::close_for(world, actor);
    area_instance::entrance::close(world, actor);
    reach::forget(world, actor);
    mount::warping(world, actor, to);
    world.entity_mut(actor).insert(SpawnPoint(to.at));
    if here == Some(to.area) {
        land(world, actor, to.stands());
    } else {
        world.entity_mut(actor).insert(Crossing {
            dest_area: to.area,
            dest: to.at,
            storey: to.storey,
            instance: None,
        });
    }
    Ok(())
}

/// Sends a player's character to `to` in another world: the instance `instance` of the place's
/// area, or the world everyone in that area shares. They keep riding where their mount may be at
/// `to`, as through any warp.
pub fn cross(world: &mut World, character: Entity, to: Place, instance: Option<AreaInstanceWorld>) {
    dialogue::close_for(world, character);
    area_instance::entrance::close(world, character);
    reach::forget(world, character);
    mount::warping(world, character, to);
    world.entity_mut(character).insert((
        SpawnPoint(to.at),
        Crossing {
            dest_area: to.area,
            dest: to.at,
            storey: to.storey,
            instance,
        },
    ));
}

/// Puts an actor down at `to` in its own area, or beside it when someone else rests there, off
/// a mount that may not be there. A player's character arrives there as it does in another area:
/// held until its client has drawn what stands around it. Where the ground there isn't held yet,
/// the actor stands at `to` meanwhile and is put down once it is, the tick going on.
pub fn land(world: &mut World, actor: Entity, to: impl Into<StoreyPos>) {
    let to = to.into();
    player::hold_arrival(world, actor);
    let landing = Landing {
        at: to.pos,
        storey: to.storey,
        instead: None,
        ride: None,
    };
    if let Some(waiting) = put_down(world, actor, landing) {
        movement::relocate(world, actor, to);
        world.entity_mut(actor).insert(waiting);
    }
}

/// Puts down as `landing` says an actor just come into this world where it says: at once where
/// the ground there is held, else once it is.
pub fn arrived(world: &mut World, actor: Entity, landing: Landing) {
    if let Some(waiting) = put_down(world, actor, landing) {
        world.entity_mut(actor).insert(waiting);
    }
}

/// Where an actor waits to be put down until the ground there is held, standing there meanwhile:
/// where it goes instead, should that turn out to be no ground anyone walks, and what it rode in
/// on from another world.
#[derive(Component, Clone, Copy, Debug)]
pub struct Landing {
    pub at: Pos<Meters>,
    /// The storey `at` is on.
    pub storey: Storey,
    /// Where on the ground to land instead, where nobody stands at `at`.
    pub instead: Option<Pos<Meters>>,
    pub ride: Option<CrossingRide>,
}

impl Landing {
    fn to(&self) -> StoreyPos {
        StoreyPos::new(self.at, self.storey)
    }
}

/// Puts down every actor waiting to land whose ground is held now.
pub fn landings(world: &mut World) {
    let waiting: Vec<(Entity, Landing)> = world
        .query::<(Entity, &Landing)>()
        .iter(world)
        .map(|(actor, landing)| (actor, *landing))
        .collect();
    for (actor, landing) in waiting {
        match put_down(world, actor, landing) {
            Some(waiting) => {
                world.entity_mut(actor).insert(waiting);
            }
            None => {
                world.entity_mut(actor).remove::<Landing>();
            }
        }
    }
}

/// Puts `actor` down as `landing` says where the ground is held: the landing still waited on
/// where it isn't.
fn put_down(world: &mut World, actor: Entity, landing: Landing) -> Option<Landing> {
    if !held_ground::ground_held(world, landing.at) {
        return Some(landing);
    }
    if let Some(instead) = landing.instead {
        let content = world.resource::<Content>().clone();
        let area = super::load(&content, world.resource::<WorldArea>().0);
        if !area.walk_on(landing.storey, false).walkable(landing.at) {
            let instead = Landing {
                at: instead,
                storey: Storey::GROUND,
                instead: None,
                ..landing
            };
            let waiting = put_down(world, actor, instead);
            if waiting.is_some() {
                movement::relocate(world, actor, instead.to());
            }
            return waiting;
        }
    }
    match landing.ride {
        Some(ride) => {
            if movement::standing(world, actor) != Some(landing.to()) {
                movement::relocate(world, actor, landing.to());
            }
            mount::arrive(world, actor, ride);
        }
        None => {
            mount::put_down(world, actor, landing.to());
            movement::relocate_beside(world, actor, landing.to());
        }
    }
    None
}

fn standing(world: &World, actor: Entity) -> Option<Place> {
    Some(Place::on(
        world.get::<AreaTag>(actor)?.area,
        movement::standing(world, actor)?,
    ))
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .effect::<Warp>("warp")
        .effect::<WarpToActor>("warp_to_actor")
        .effect::<ReturnToSpawn>("return_to_spawn");
}
