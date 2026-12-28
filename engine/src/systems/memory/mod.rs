pub mod query;
pub mod steps;
pub mod told;

use crate::core::script::Reach;
use crate::core::script::ReachDef;
use crate::core::script::Vocabulary;
use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::core::content::{
    Content, ContentFile, ContentId, FileShape, GameText, ListedRow, NamedContent, RowList,
    SchemaMark, called,
};
use crate::core::script::{Arrow, Compiler, EffectDef, NEXT, ScriptFault, Value, ValueType};
use crate::core::script::{EffectCall, Expr};
use crate::core::time::{GameDay, UnixMillis, WallClock};
use crate::core::units::Seconds;
use crate::systems::aim::{self as effects, Reaching};
use told::ToldMemories;

pub type MemoryId = ContentId<MemoryDef>;

/// The memories of one storyline, or of whatever else a designer keeps together. Which list a memory
/// is in means nothing to the game.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryListDef {
    /// What the list is called.
    pub name: GameText,
    /// What it keeps together.
    #[schemars(extend("default" = []))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryDef>,
}

impl ContentFile for MemoryListDef {
    const TABLE: &'static str = "memory_list";
    const PICKED_FROM_TABLE: bool = true;
}

impl NamedContent for MemoryListDef {
    const READ: bool = false;

    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl RowList for MemoryListDef {
    type Row = MemoryDef;

    fn rows(&self) -> &[MemoryDef] {
        &self.memories
    }
}

/// Something the game can remember about a character, by a name only designers read.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::Tabled.with(true))]
#[serde(deny_unknown_fields)]
pub struct MemoryDef {
    /// The word every file names it by.
    #[schemars(transform = SchemaMark::Word.with(true))]
    pub word: String,
    /// What the memory is called.
    pub name: GameText,
    /// What kind of value is remembered.
    #[schemars(extend("default" = Remembered::YesNo))]
    #[serde(default, skip_serializing_if = "Remembered::is_yes_no")]
    pub holds: Remembered,
    /// When the memory is forgotten.
    #[schemars(extend("default" = Forgets::Never))]
    #[serde(default, skip_serializing_if = "Forgets::is_never")]
    pub forgets: Forgets,
    /// What saves name it by, where that is not its word.
    #[schemars(transform = SchemaMark::Identity.with(true))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// What a memory holds.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    IntoStaticStr,
    VariantArray,
)]
#[schemars(transform = called(&[("yes/no", "yes or no"), ("integer", "a whole number"), ("number", "a number"), ("text", "a text")]))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Remembered {
    #[default]
    #[serde(rename = "yes/no")]
    #[strum(serialize = "yes/no")]
    YesNo,
    Integer,
    Number,
    Text,
}

impl Remembered {
    /// Every type of value a memory may be.
    pub const TYPES: &'static [ValueType] = &[
        ValueType::Boolean,
        ValueType::Integer,
        ValueType::Number,
        ValueType::Text,
    ];

    fn is_yes_no(&self) -> bool {
        *self == Remembered::YesNo
    }

    /// The type of value it is in a script.
    pub fn value_type(self) -> ValueType {
        match self {
            Remembered::YesNo => ValueType::Boolean,
            Remembered::Integer => ValueType::Integer,
            Remembered::Number => ValueType::Number,
            Remembered::Text => ValueType::Text,
        }
    }
}

impl ContentFile for MemoryDef {
    const TABLE: &'static str = "memories";
    const ONE: &'static str = "memory";
    const SHAPE: FileShape = FileShape::RowOf(MemoryListDef::TABLE);
    const SAVED: bool = true;
}

impl ListedRow for MemoryDef {
    fn word(&self) -> &str {
        &self.word
    }
}

impl NamedContent for MemoryDef {
    const READ: bool = false;

    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// When a memory is lost.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    IntoStaticStr,
    VariantArray,
)]
#[schemars(transform = called(&[("never", "never"), ("daily", "every day"), ("leaving_area", "on leaving the area")]))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Forgets {
    #[default]
    Never,
    /// As the server's day begins.
    Daily,
    /// As the character leaves the area it was set in.
    LeavingArea,
}

impl Forgets {
    fn is_never(&self) -> bool {
        *self == Forgets::Never
    }
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Memory(BTreeMap<MemoryId, Recollection>);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Recollection {
    value: Value,
    at: UnixMillis,
    day: GameDay,
}

impl Recollection {
    fn holds(&self, forgets: Forgets, clock: WallClock) -> bool {
        forgets != Forgets::Daily || self.day == clock.day()
    }
}

impl Memory {
    pub fn get(&self, content: &Content, key: MemoryId, clock: WallClock) -> Value {
        recalled(content, key, self.0.get(&key), clock)
    }

    pub fn is_set(&self, content: &Content, key: MemoryId, clock: WallClock) -> bool {
        self.get(content, key, clock).truthy()
    }

    pub fn set(&mut self, content: &Content, key: MemoryId, value: Value, clock: WallClock) {
        let ty = key.get(content).holds.value_type();
        self.0.insert(
            key,
            Recollection {
                value: value.widened(ty),
                at: clock.now,
                day: clock.day(),
            },
        );
    }

    pub fn set_within(
        &self,
        content: &Content,
        key: MemoryId,
        lasts: Seconds,
        clock: WallClock,
    ) -> bool {
        recalled_within(content, key, self.0.get(&key), lasts, clock)
    }

    pub fn forget(&mut self, key: MemoryId) {
        self.0.remove(&key);
    }

    pub fn keys(&self) -> impl Iterator<Item = MemoryId> + '_ {
        self.0.keys().copied()
    }

    /// Everything remembered, each with when it was.
    pub fn recollections(&self) -> impl Iterator<Item = (MemoryId, &Value, UnixMillis)> {
        self.0
            .iter()
            .map(|(&key, recollection)| (key, &recollection.value, recollection.at))
    }

    pub fn leave_area(&mut self, content: &Content) {
        self.0
            .retain(|key, _| key.get(content).forgets != Forgets::LeavingArea);
    }
}

pub fn get(world: &World, player: Entity, key: MemoryId) -> Value {
    let clock = *world.resource::<WallClock>();
    let content = world.resource::<Content>();
    recalled(content, key, recollection(world, player, key), clock)
}

pub fn set_within(world: &World, player: Entity, key: MemoryId, lasts: Seconds) -> bool {
    let clock = *world.resource::<WallClock>();
    let content = world.resource::<Content>();
    recalled_within(content, key, recollection(world, player, key), lasts, clock)
}

/// What `player` is remembered by as `key`: all of it on the server, and on their own client what
/// it is told.
fn recollection(world: &World, player: Entity, key: MemoryId) -> Option<&Recollection> {
    match world.get::<Memory>(player) {
        Some(memory) => memory.0.get(&key),
        None => world.get::<ToldMemories>(player)?.0.get(&key),
    }
}

pub fn set(world: &mut World, player: Entity, key: MemoryId, value: Value) {
    let clock = *world.resource::<WallClock>();
    let content = world.resource::<Content>().clone();
    if let Some(mut memory) = world.get_mut::<Memory>(player) {
        memory.set(&content, key, value, clock);
    }
}

pub fn forget(world: &mut World, player: Entity, key: MemoryId) {
    if let Some(mut memory) = world.get_mut::<Memory>(player) {
        memory.forget(key);
    }
}

fn recalled(
    content: &Content,
    key: MemoryId,
    recollection: Option<&Recollection>,
    clock: WallClock,
) -> Value {
    let def = key.get(content);
    recollection
        .filter(|recollection| recollection.holds(def.forgets, clock))
        .map_or_else(
            || def.holds.value_type().zero(),
            |recollection| recollection.value.clone(),
        )
}

fn recalled_within(
    content: &Content,
    key: MemoryId,
    recollection: Option<&Recollection>,
    lasts: Seconds,
    clock: WallClock,
) -> bool {
    recollection.is_some_and(|recollection| {
        recollection.holds(key.get(content).forgets, clock)
            && clock.now.since(recollection.at) < lasts
    })
}

/// Sets a memory, timed now.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remember {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub memory: MemoryId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Sets memories back to zero.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct Forget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryId>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for Remember {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let ty = self.memory.get(cx.content).holds.value_type();
        // An actor is an entity of the world the script runs in, and means nothing in another.
        let who = match ty {
            ValueType::Actor | ValueType::Actors => effects::aim(cx, &self.who)?,
            _ => effects::aim_anywhere(cx, &self.who)?,
        };
        let to = cx.opt_expr(self.to.as_ref(), ty)?;
        let memory = self.memory;
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_record_anywhere(world, cx, &who);
            let value = match &to {
                Some(to) => to(world, cx),
                None => Value::Bool(true).widened(ty),
            };
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching::quietly(NEXT),
                move |world, player| {
                    set(world, player, memory, value);
                    Ok(())
                },
            )
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Remembers(self.memory))]
    }
}

impl EffectDef for Forget {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_anywhere(cx, &self.who)?;
        let memories = self.memories.clone();
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_record_anywhere(world, cx, &who);
            let memories = memories.clone();
            effects::reach(
                world,
                flow,
                cx,
                aimed,
                Reaching::quietly(NEXT),
                move |world, player| {
                    for memory in memories {
                        forget(world, player, memory);
                    }
                    Ok(())
                },
            )
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        self.memories
            .iter()
            .map(|memory| Reach::new(Remembers(*memory)))
            .collect()
    }
}

/// A script that may set or clear a memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Remembers(pub MemoryId);

impl ReachDef for Remembers {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    query::scripting(vocabulary);
    vocabulary
        .effect::<Remember>("remember")
        .effect::<Forget>("forget");
}
