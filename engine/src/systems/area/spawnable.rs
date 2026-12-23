use crate::core::content::fields_file;
use crate::core::script::Reach;
use crate::core::script::ReachDef;
use crate::core::script::RunnerSpec;
use crate::core::script::ScriptSite;
use crate::core::script::Vocabulary;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::object::{self, AreaObject, ObjectShape};
use super::{AreaTag, PropId};
use crate::core::content::{
    Content, ContentFile, ContentId, ModuleRule, ModuleSet, NamedContent, RowCheck, SchemaMark,
};
use crate::core::math::Pos;
use crate::core::script::{
    Arrow, Compiler, EffectDef, EffectStep, NEXT, REFUSED, ScriptFault, ValueType,
};
use crate::core::script::{
    EffectCall, Expr, OwnerRow, RunnerKind, ScriptModule, ScriptedRow, module_scripts,
};
use crate::core::text::LineText;
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::{Degrees, Meters, Seconds};
use crate::systems::aim as effects;
use crate::systems::movement;
use crate::systems::{WorldArea, messages};

pub type SpawnableId = ContentId<SpawnableDef>;

/// A thing a script spawns into the world while the game plays: a campfire, a trap, a banner.
/// Where it is spawned it stands as an object of the area does, under its title, looking like its
/// prop and running its scripts, for everyone there, until a script despawns it, its time is up
/// or nobody is anywhere near it any more. It keeps no ground, so whoever walks there walks
/// through it, and it is not saved: a server that restarts starts without it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
pub struct SpawnableDef {
    /// The name players see on it.
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub title: String,
    /// The prop it is seen as in the world.
    pub look: PropId,
    /// How long it stands once spawned; for good without.
    #[schemars(transform = SchemaMark::Blank.with("until despawned"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lasts: Option<Seconds>,
    /// Scripts that run on it while it stands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<SpawnableModule>,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SpawnableModule {
    Script(ScriptModule),
}

/// Spawns a spawnable into the world for everyone there: where someone stands, or at a point,
/// such as the one a skill was aimed at, on the nearest ground one can walk.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("area"))]
pub struct SpawnObject {
    pub spawnable: SpawnableId,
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
    pub spawnable: SpawnableId,
    pub until: Option<UnixMillis>,
}

/// Stands `spawnable` in the area this world serves, on the ground one can walk nearest `at`;
/// nothing where there is none.
pub fn spawn(world: &mut World, spawnable: SpawnableId, at: Pos<Meters>) -> Option<Entity> {
    let content = world.resource::<Content>().clone();
    let def = spawnable.get(&content);
    let area = super::load(&content, world.resource::<WorldArea>().0);
    let at = area.walk().nearest(at)?;
    let now = world.resource::<WallClock>().now;
    let standing = AreaObject {
        index: None,
        name: None,
        title: Some(def.title.clone()),
        nameplate: false,
        shape: ObjectShape::Point(at),
        look: Some(def.look.path(&content).to_owned()),
        yaw: Degrees(0.0),
        warp: None,
    };
    let stood = object::stand(world, standing, OwnerRow::of_row(spawnable));
    world.entity_mut(stood).insert(SpawnedObject {
        spawnable,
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
        let (spawnable, refused) = (self.spawnable, self.refused.clone());
        Ok(Box::new(move |world, _, cx| {
            let aimed = at(world, cx);
            let here = world.resource::<WorldArea>().0;
            let point = aimed.as_point().or_else(|| {
                let stood = aimed.as_actor()?;
                let there = world.get::<AreaTag>(stood)?.area == here;
                there.then(|| movement::position(world, stood)).flatten()
            });
            match point.and_then(|point| spawn(world, spawnable, point)) {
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
        vec![Reach::new(SpawnsObject(self.spawnable))]
    }
}

impl ContentFile for SpawnableDef {
    const TABLE: &'static str = "spawnable";

    fn check(&self, check: &mut RowCheck) {
        check.text("/title", &self.title, 1, 40);
        if let Some(lasts) = self.lasts {
            check.at_least("/lasts", lasts.0, 1.0, "seconds");
        }
    }
}

impl NamedContent for SpawnableDef {
    const NAME: &'static str = "title";

    fn shown_name(&self) -> &str {
        &self.title
    }
}

impl ModuleSet for SpawnableDef {
    type Module = SpawnableModule;

    fn modules(&self) -> &[SpawnableModule] {
        &self.modules
    }

    fn modules_mut(&mut self) -> &mut Vec<SpawnableModule> {
        &mut self.modules
    }

    fn rule(_: &SpawnableModule) -> ModuleRule {
        ModuleRule::AnyNumber
    }
}

impl ScriptedRow for SpawnableDef {
    const OWNER: RunnerKind = SPAWNABLE_RUNNER;

    fn scripts(&self) -> Vec<(String, &ScriptModule)> {
        module_scripts(&self.modules, |module| match module {
            SpawnableModule::Script(script) => Some(script),
        })
    }
}

pub const SPAWNABLE_RUNNER: RunnerKind = RunnerKind::new("spawnable");

/// A script that may spawn an object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnsObject(pub SpawnableId);

impl ReachDef for SpawnsObject {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .runner(
            SPAWNABLE_RUNNER,
            RunnerSpec::at(
                |content, row| ScriptSite {
                    file: fields_file(row.id::<SpawnableDef>().path(content)),
                    pointer: "/modules".to_owned(),
                },
                |content, row| Some(row.id::<SpawnableDef>().get(content).title.clone()),
            ),
        )
        .binder(|loading, content, bind| bind.bind_table::<SpawnableDef>(loading, content))
        .effect::<SpawnObject>("spawn_object");
}
