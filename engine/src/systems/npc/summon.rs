use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Home;
use crate::core::content::SchemaMark;
use crate::core::content::{Content, ContentFile};
use crate::core::math::{Offset, Pos};
use crate::core::script::compile::Bound;
use crate::core::script::{
    Arrow, Compiler, DONE, EffectDef, EffectStep, Eval, NEXT, REFUSED, ScriptFault, ValueType,
};
use crate::core::script::{EffectCall, EffectLook, Expr, Reach, ReachDef, RunnerKind, Vocabulary};
use crate::core::script::{Fill, VariableType};
use crate::core::text::LineText;
use crate::core::units::Meters;
use crate::core::units::StoreyPos;
use crate::systems::WorldArea;
use crate::systems::aim as effects;
use crate::systems::area::object::NamesPlace;
use crate::systems::area::spawned::SpawnedObject;
use crate::systems::area::{self, AreaTag, object};
use crate::systems::area::{AreaId, Place};
use crate::systems::combat::Attitude;
use crate::systems::messages;
use crate::systems::movement::{self, standing};
use crate::systems::npc::NPC_RUNNER;
use crate::systems::npc::{NpcDef, NpcId};
use crate::systems::player::{ClientId, PlayedBy};
use crate::systems::stat;
use crate::systems::visibility::Presence;

/// Hostile or friendly, until set again.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc"))]
pub struct SetAttitude {
    pub attitude: Attitude,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Spawns a pack of npcs, in a ring around whom or where they appear.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc"))]
pub struct SpawnNpcs {
    pub npc: Fill<NpcId>,
    #[schemars(transform = SchemaMark::Count.with(true))]
    pub count: Expr,
    /// How far from whom or where they appear the npcs stand, in a ring around it.
    #[schemars(extend("default" = 1.5))]
    pub spread: Meters,
    pub near: SpawnNear,
    pub shown: ShownFor,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Whom or where spawned npcs appear around. A place in another area than the script runs in
/// spawns nobody.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnNear {
    Owner,
    Subject,
    Place(Fill<Place>),
    /// The place called so in the area the world runs.
    Named(String),
    /// Whoever a formula gives.
    Actor(Expr),
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownFor {
    Subject,
    Everyone,
}

/// Removes an npc that spawn_npcs made, or an object that spawn_object made.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc"))]
pub struct Despawn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub done: Arrow,
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub refused: Arrow,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summoned {
    pub with: Option<Entity>,
}

impl EffectDef for SetAttitude {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile(&self, cx: &mut Compiler) -> Result<EffectCall, ScriptFault> {
        let attitude = self.attitude;
        // Said as the creature appears it is held from its first tick, with no flow begun for
        // it: a creature that only starts out hostile draws no dice.
        Ok(cx.lasting(move |world, cx| {
            if let Some(npc) = cx.owner
                && world.get_entity(npc).is_ok()
            {
                world.entity_mut(npc).insert(attitude);
            }
        }))
    }
    fn look(&self, _cx: &mut Compiler) -> Result<Option<EffectLook>, ScriptFault> {
        let attitude = self.attitude;
        Ok(Some(Box::new(move |world, _, cx| {
            let npc = cx.owner?;
            (world.get::<Attitude>(npc) == Some(&attitude)).then_some(EffectStep::Done)
        })))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![match self.attitude {
            Attitude::Hostile => Reach::new(TurnsHostile),
            Attitude::Friendly => Reach::new(TurnsFriendly),
        }]
    }
}

impl EffectDef for SpawnNpcs {
    fn needs_subject(&self) -> bool {
        matches!(self.near, SpawnNear::Subject) || self.shown == ShownFor::Subject
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let npc = cx.fill(&self.npc, VariableType::Row, npc_bound)?;
        if matches!(self.count, Expr::Int(count) if count < 1) {
            return Err(ScriptFault::new("out of range", "a count of at least 1"));
        }
        let count = effects::number(cx, &self.count)?;
        let near = match &self.near {
            SpawnNear::Owner => Around::Owner,
            SpawnNear::Subject => Around::Subject,
            SpawnNear::Place(place) => Around::Place(cx.place(place)?),
            SpawnNear::Named(place) => Around::Named(place.clone()),
            SpawnNear::Actor(actor) => Around::Actor(cx.expr(actor, ValueType::Actor)?),
        };
        let (spread, shown) = (self.spread, self.shown);
        Ok(Box::new(move |world, _, cx| {
            let only_for = match shown {
                ShownFor::Subject => cx
                    .subject
                    .and_then(|subject| world.get::<PlayedBy>(subject))
                    .map(|owner| owner.client),
                ShownFor::Everyone => None,
            };
            let with = cx.subject.filter(|_| shown == ShownFor::Subject);
            let beside = |who: Option<Entity>| {
                let who = who?;
                standing(world, who).zip(world.get::<AreaTag>(who).map(|tag| tag.area))
            };
            let around = match &near {
                Around::Owner => beside(cx.owner.or(cx.subject)),
                Around::Subject => beside(cx.subject),
                Around::Place(place) => Some((place.stands(), place.area)),
                Around::Named(place) => {
                    object::stands(world, place, cx.owner).map(|(area, at)| (at, area))
                }
                Around::Actor(actor) => beside(effects::aimed(world, cx, actor)),
            };
            let Some((at, area)) = around else {
                return EffectStep::Done;
            };
            let count = effects::counted(world, cx, &count);
            summon_around(world, npc, count, spread, at, area, only_for, with);
            EffectStep::Done
        }))
    }
    fn reach(&self, cx: &Compiler) -> Vec<Reach> {
        let spawns = cx
            .peek(&self.npc, npc_bound)
            .map(|npc| Reach::new(Spawns(npc)));
        let names = match &self.near {
            SpawnNear::Named(place) => Some(Reach::new(NamesPlace(place.clone()))),
            _ => None,
        };
        spawns.into_iter().chain(names).collect()
    }
}

impl EffectDef for Despawn {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(DONE => done, REFUSED => refused);
    fn fails(&self) -> &'static [&'static str] {
        &[REFUSED]
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim(cx, &self.who)?;
        let refused = self.refused.clone();
        Ok(Box::new(move |world, _, cx| {
            let Some(spawned) = effects::aimed(world, cx, &who) else {
                let reason = LineText::from(
                    messages::of(world.resource::<Content>())
                        .dialogue
                        .nobody_to_send_away(),
                );
                return effects::refuse(world, cx, &refused, reason);
            };
            if world.get::<Summoned>(spawned).is_some() {
                super::despawn(world, spawned);
            } else if world.get::<SpawnedObject>(spawned).is_some() {
                object::remove(world, spawned);
            } else {
                let reason = LineText::from(
                    messages::of(world.resource::<Content>())
                        .dialogue
                        .only_spawned(),
                );
                return effects::refuse(world, cx, &refused, reason);
            }
            EffectStep::Done
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Despawns)]
    }
}

pub fn summon(
    world: &mut World,
    npc: NpcId,
    count: u32,
    spread: Meters,
    beside: Entity,
    only_for: Option<ClientId>,
    with: Option<Entity>,
) -> Vec<Entity> {
    let (Some(at), Some(tag)) = (
        standing(world, beside),
        world.get::<AreaTag>(beside).cloned(),
    ) else {
        return Vec::new();
    };
    summon_around(world, npc, count, spread, at, tag.area, only_for, with)
}

/// Spawns `count` npcs of `npc` as one pack in a ring around `at`, in the area `area` when the
/// world runs it, and none in any other.
#[allow(clippy::too_many_arguments)]
fn summon_around(
    world: &mut World,
    npc: NpcId,
    count: u32,
    spread: Meters,
    at: StoreyPos,
    area: AreaId,
    only_for: Option<ClientId>,
    with: Option<Entity>,
) -> Vec<Entity> {
    if world.resource::<WorldArea>().0 != area {
        return Vec::new();
    }
    let content = world.resource::<Content>().clone();
    let region = area::load(&content, area);
    let pack = super::next_pack(world);
    let mut spawned = Vec::with_capacity(count as usize);
    let field = region.walk_on(at.storey, false);
    for index in 0..count {
        let near = StoreyPos::new(ring(&field, at.pos, spread, index, count), at.storey);
        let spot = StoreyPos::new(movement::place_beside(world, area, &field, near), at.storey);
        let summon = super::spawn(world, npc, spot, area, Some(pack));
        world
            .entity_mut(summon)
            .insert((Summoned { with }, Home(spot)));
        if let Some(client) = only_for {
            world.entity_mut(summon).insert(Presence::For(client));
        }
        spawned.push(summon);
    }
    spawned
}

pub fn dismiss(world: &mut World, summons: &mut QueryState<(Entity, &'static Summoned)>) {
    let dismissed: Vec<Entity> = summons
        .iter(world)
        .filter_map(|(summon, summoned)| Some((summon, summoned.with?)))
        .filter(|&(summon, with)| {
            world.get_entity(with).is_err()
                || stat::is_dead(world, with)
                || !area::same_area(world, with, summon)
        })
        .map(|(summon, _)| summon)
        .collect();
    for summon in dismissed {
        super::despawn(world, summon);
    }
}

fn ring(
    field: &area::AreaWalk,
    at: Pos<Meters>,
    spread: Meters,
    index: u32,
    count: u32,
) -> Pos<Meters> {
    let angle = std::f64::consts::TAU * f64::from(index) / f64::from(count);
    let spot = at + Offset::new(angle.cos() * spread.0, angle.sin() * spread.0);
    field.nearest(spot).unwrap_or(at)
}

/// Where spawned npcs appear around, as the script names it.
enum Around {
    Owner,
    Subject,
    Place(Place),
    Named(String),
    Actor(Eval),
}

fn npc_bound(bound: &Bound) -> Option<NpcId> {
    match bound {
        Bound::Row(row) if row.table == NpcDef::TABLE => Some(NpcId::new(row.raw)),
        _ => None,
    }
}

/// A script that may turn an npc hostile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurnsHostile;

impl ReachDef for TurnsHostile {}

/// A script that may turn an npc friendly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurnsFriendly;

impl ReachDef for TurnsFriendly {}

/// A script that may spawn an npc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spawns(pub NpcId);

impl ReachDef for Spawns {}

/// A script that may take an npc out of the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Despawns;

impl ReachDef for Despawns {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .effect::<SetAttitude>("set_attitude")
        .effect::<SpawnNpcs>("spawn_npcs")
        .effect::<Despawn>("despawn");
}
