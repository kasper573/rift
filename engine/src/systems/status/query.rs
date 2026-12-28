use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::Content;
use crate::core::script::{
    Compiler, Eval, Expr, QueryDef, ScriptFault, Value, ValueType, Vocabulary,
};
use crate::core::text::LineText;
use crate::systems::aim::actor;
use crate::systems::requirement::{Describers, Describing};
use crate::systems::status::{self, StatusEffectId, StatusFilter, effects};

/// Whether an actor carries any of the statuses the filter means.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct HasStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub of: Option<Box<Expr>>,
    #[serde(flatten)]
    pub statuses: StatusFilter,
}

impl QueryDef for HasStatus {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Boolean)
    }

    fn reads_subject(&self) -> bool {
        self.of.is_none()
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let statuses = self.statuses.clone();
        let of = cx.actor(self.of.as_deref())?;
        Ok(Box::new(move |world, cx| {
            Value::Bool(actor(world, cx, &of).is_some_and(|who| count(world, who, &statuses) > 0))
        }))
    }
}

/// How many of the statuses the filter means an actor carries.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusCount {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub of: Option<Box<Expr>>,
    #[serde(flatten)]
    pub statuses: StatusFilter,
}

/// Who put a status on an actor, while both are in the same world: the status named, or the one
/// whose script asks.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub of: Option<Box<Expr>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<StatusEffectId>,
}

impl QueryDef for StatusCount {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Integer)
    }

    fn reads_subject(&self) -> bool {
        self.of.is_none()
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let statuses = self.statuses.clone();
        let of = cx.actor(self.of.as_deref())?;
        Ok(Box::new(move |world, cx| {
            Value::Int(actor(world, cx, &of).map_or(0, |who| count(world, who, &statuses) as i64))
        }))
    }
}

impl QueryDef for StatusSource {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Actor)
    }

    fn reads_subject(&self) -> bool {
        self.of.is_none()
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let effect = match self.effect {
            Some(effect) => effect,
            None => status_of(cx, "giver of no status")?,
        };
        let of = cx.actor(self.of.as_deref())?;
        Ok(Box::new(move |world, cx| {
            Value::Actor(actor(world, cx, &of).and_then(|who| status::source(world, who, effect)))
        }))
    }
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusPower {}

impl QueryDef for StatusPower {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Number)
    }

    fn reads_subject(&self) -> bool {
        true
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        Ok({
            let effect = status_of(cx, "status_power")?;
            Box::new(move |world, cx| {
                Value::Num(
                    cx.subject
                        .map_or(0.0, |who| f64::from(status::power(world, who, effect))),
                )
            })
        })
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .query::<HasStatus>("has_status")
        .query::<StatusCount>("status_count")
        .query::<StatusSource>("status_source")
        .query::<StatusPower>("status_power");
    vocabulary
        .extension::<Describers>()
        .alone::<HasStatus>(|q, d| LineText::plain(meant(&q.statuses, d)))
        .alone::<StatusCount>(|q, d| LineText::plain(meant(&q.statuses, d)))
        .alone::<StatusPower>(|_q, d| LineText::plain(d.words().status_power()));
}

fn count(world: &World, who: Entity, statuses: &StatusFilter) -> usize {
    world
        .get::<status::Statuses>(who)
        .map_or(0, |held| held.count(world.resource::<Content>(), statuses))
}

/// The statuses a filter means, in the words a condition names them by: the effect when it names
/// one, else its types, else its category, else statuses of any kind.
fn meant(statuses: &StatusFilter, d: &Describing) -> String {
    if let Some(effect) = statuses.effect {
        return d.names.status_effect(effect);
    }
    if !statuses.types.is_empty() {
        let types = statuses.types.iter().map(|kind| d.names.status_type(*kind));
        return d.messages.interface.listed_words(types.collect());
    }
    match statuses.category {
        Some(category) => category.plural(&d.messages.status).to_owned(),
        None => d.messages.status.statuses().to_owned(),
    }
}

fn status_of(cx: &Compiler, asked: &'static str) -> Result<StatusEffectId, ScriptFault> {
    effects::held_status(cx).ok_or_else(|| {
        ScriptFault::new(
            asked,
            "which status: only what a status effect itself does may leave it out",
        )
    })
}
