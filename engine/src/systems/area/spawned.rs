use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::object::{self, AreaObject, ObjectShape};
use super::{AreaTag, PropId};
use crate::core::content::{Content, SchemaMark};
use crate::core::math::Pos;
use crate::core::script::{
    Arrow, Compiler, EffectCall, EffectDef, EffectStep, Expr, NEXT, REFUSED, Reach, ReachDef,
    ScriptFault, ValueType, Vocabulary,
};
use crate::core::text::LineText;
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::{Degrees, Meters};
use crate::systems::aim as effects;
use crate::systems::movement;
use crate::systems::{WorldArea, messages};

/// Stands a prop in the world for everyone there, a campfire, a trap, a banner: where someone
/// stands, or at a point, such as the one a skill was aimed at, on the nearest ground one can walk.
/// It stands as a thing of the area does, running its scripts, until a script despawns it, its
/// time is up or nobody is anywhere near it any more. It keeps no ground, so whoever walks there
/// walks through it, and it is not saved: a server that restarts starts without it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("area"))]
pub struct SpawnObject {
    /// The prop that stands there.
    pub prop: PropId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub at: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub refused: Arrow,
}

/// An object a script spawned: what it is, and when its time is up.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct SpawnedObject {
    pub prop: PropId,
    pub until: Option<UnixMillis>,
}

/// Stands `prop` in the area this world serves, on the ground one can walk nearest `at`;
/// nothing where there is none.
pub fn spawn(world: &mut World, prop: PropId, at: Pos<Meters>) -> Option<Entity> {
    let content = world.resource::<Content>().clone();
    let def = prop.get(&content);
    let area = super::load(&content, world.resource::<WorldArea>().0);
    let at = area.walk().nearest(at)?;
    let now = world.resource::<WallClock>().now;
    let standing = AreaObject {
        index: None,
        name: None,
        title: def.title().map(str::to_owned),
        nameplate: def.used.as_ref().is_some_and(|used| used.plate),
        shape: ObjectShape::Point(at),
        look: Some(prop.path(&content).to_owned()),
        yaw: Degrees(0.0),
        scale: 1.0,
        rise: Meters(0.0),
        warp: None,
    };
    let owner = def.owner_row(prop);
    let stood = object::stand(world, standing, owner, def.used.as_ref());
    world.entity_mut(stood).insert(SpawnedObject {
        prop,
        until: def.lasts.map(|lasts| now.after(lasts)),
    });
    Some(stood)
}

/// Despawns every spawned object whose time is up.
pub fn expire(world: &mut World, spawned: &mut QueryState<(Entity, &SpawnedObject)>) {
    let now = world.resource::<WallClock>().now;
    let due: Vec<Entity> = spawned
        .iter(world)
        .filter(|(_, spawned)| spawned.until.is_some_and(|until| until <= now))
        .map(|(entity, _)| entity)
        .collect();
    for entity in due {
        object::remove(world, entity);
    }
}

impl EffectDef for SpawnObject {
    fn needs_subject(&self) -> bool {
        self.at.is_none()
    }
    crate::outputs!(NEXT => next, REFUSED => refused);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let at = match &self.at {
            Some(expr) => {
                let (eval, ty) = cx.typed(expr)?;
                if !matches!(ty, ValueType::Actor | ValueType::Point) {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("at is {}, not an actor or a point", ty.name()),
                    ));
                }
                eval
            }
            None => cx.actor(None)?,
        };
        let (prop, refused) = (self.prop, self.refused.clone());
        Ok(Box::new(move |world, _, cx| {
            let aimed = at(world, cx);
            let here = world.resource::<WorldArea>().0;
            let point = aimed.as_point().or_else(|| {
                let stood = aimed.as_actor()?;
                let there = world.get::<AreaTag>(stood)?.area == here;
                there.then(|| movement::position(world, stood)).flatten()
            });
            match point.and_then(|point| spawn(world, prop, point)) {
                Some(_) => EffectStep::Done,
                None => {
                    let said = LineText::from(
                        messages::of(world.resource::<Content>())
                            .map
                            .nothing_can_stand(),
                    );
                    effects::refuse(world, cx, &refused, said)
                }
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(SpawnsObject(self.prop))]
    }
}

/// A script that may spawn an object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnsObject(pub PropId);

impl ReachDef for SpawnsObject {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.effect::<SpawnObject>("spawn_object");
}
