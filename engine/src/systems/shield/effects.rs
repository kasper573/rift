use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Absorbed, end_spent, gain, strip, total};
use crate::core::content::{Content, SchemaMark, serial};
use crate::core::script::{
    Arrow, Compiler, EffectCall, EffectDef, EffectStep, Eval, Expr, NEXT, OwnerRow, QueryDef,
    Reach, ReachDef, ScriptFault, Scripts, Value, ValueType, Vocabulary,
};
use crate::systems::aim::{self, AimedAll, Reaching, actor};
use crate::systems::messages::{self, Direction};
use crate::systems::notification::pop::{self, PopShader, PopSubject};
use crate::systems::npc;
use crate::systems::stat::{self, BoostBy};
use crate::systems::status::AspectSource;
use crate::systems::status::effects::{constant, doer, held_status, source_of};
use crate::systems::status::traits::{self, Trait};

/// A shield held on the subject for as long as the status whose script this is stays on it: a
/// pool of `by` points that takes blows before its health does, larger or smaller by the shield
/// gain the subject holds as it is put on. Spent, it ends its status, unless `stays` keeps the
/// status on for the rest of its time.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("combat"))]
pub struct HoldShield {
    #[schemars(extend("default" = 10.0))]
    pub by: Expr,
    /// Whether the status stays on once its shield is spent, keeping the rest of what it holds.
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub stays: bool,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Takes a share of every shield the actors hold, or with `share` off, points of them in the
/// order blows spend them. It is not a blow: nothing lowers it and it takes no health.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("combat"))]
pub struct StripShield {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[schemars(extend("default" = 0.5))]
    pub by: Expr,
    /// Whether `by` is a share of every shield, 0.1 taking a tenth of each, rather than points.
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub share: bool,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// A shield gain held on the subject for as long as the aspect whose script this is stays active
/// on it: the shields it gains are larger by a share of them, or smaller by a negative one, down
/// to none at -1. A shield it already holds keeps its size.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("combat"))]
pub struct ShieldGain {
    #[schemars(extend("default" = 0.25))]
    pub by: Expr,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Whether an actor holds any shield.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
pub struct IsShielded {
    #[schemars(extend("default" = {"type": "subject"}))]
    pub actor: Box<Expr>,
}

impl EffectDef for HoldShield {
    fn needs_subject(&self) -> bool {
        true
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let Some(status) = held_status(cx) else {
            return Err(ScriptFault::new(
                "shield outside a status",
                "a status effect's script; elsewhere, put a status that holds it on the actor \
                 with apply_status",
            ));
        };
        if constant(&self.by).is_some_and(|by| by <= 0.0) {
            return Err(ScriptFault::new(
                "shield of nothing",
                "a shield of more than 0 points",
            ));
        }
        let by = aim::number(cx, &self.by)?;
        let source = AspectSource::Status(status);
        Ok(Box::new(move |world, _, cx| {
            if let Some(subject) = cx.subject {
                let points = by(world, cx).as_num() as f32 * (1.0 + gain(world, subject));
                let held = Trait::Shield {
                    left: points.max(0.0),
                };
                traits::hold(world, subject, source, held);
            }
            EffectStep::Done
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Shields {
            amount: constant(&self.by),
            stays: self.stays,
        })]
    }
}

impl EffectDef for StripShield {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        if self.share && constant(&self.by).is_some_and(|by| !(0.0..=1.0).contains(&by)) {
            return Err(ScriptFault::new(
                "share out of range",
                "a share of every shield from 0 to 1",
            ));
        }
        let who = aim::aim_all_anywhere(cx, &self.who)?;
        let by = aim::number(cx, &self.by)?;
        let share = self.share;
        let held = held_status(cx);
        Ok(Box::new(move |world, flow, cx| {
            let amount = by(world, cx).as_num() as f32;
            let by = if share {
                BoostBy::Share(amount)
            } else {
                BoostBy::Points(amount)
            };
            match aim::aimed_all_anywhere(world, cx, &who) {
                AimedAll::Here(actors) => {
                    for actor in actors {
                        let doer = doer(world, cx, held, actor);
                        strip_from(world, actor, doer, by);
                    }
                    EffectStep::Done
                }
                AimedAll::Elsewhere(client) => aim::carry(
                    world,
                    flow,
                    cx,
                    client,
                    Reaching::quietly(NEXT),
                    move |world, actor| {
                        strip_from(world, actor, None, by);
                        Ok(())
                    },
                ),
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Strips {
            by: constant(&self.by),
            share: self.share,
        })]
    }
}

impl EffectDef for ShieldGain {
    fn needs_subject(&self) -> bool {
        true
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        if constant(&self.by).is_some_and(|by| by < -1.0) {
            return Err(ScriptFault::new(
                "share out of range",
                "a share of -1 or more: at -1, shields gained are none",
            ));
        }
        let by = aim::number(cx, &self.by)?;
        Ok(Box::new(move |world, _, cx| {
            if let Some(subject) = cx.subject {
                let by = (by(world, cx).as_num() as f32).max(-1.0);
                traits::hold(world, subject, source, Trait::ShieldGain { by });
            }
            EffectStep::Done
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(GainsShields {
            by: constant(&self.by),
        })]
    }
}

impl QueryDef for IsShielded {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Boolean)
    }

    fn reads_subject(&self) -> bool {
        false
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let who = cx.expr(&self.actor, ValueType::Actor)?;
        Ok(Box::new(move |world, cx| {
            Value::Bool(actor(world, cx, &who).is_some_and(|who| total(world, who) > 0.0))
        }))
    }
}

/// Strips `actor`'s shields as `doer`'s doing, which is a hostile act on an npc, pops what went
/// and ends the statuses it spent.
fn strip_from(world: &mut World, actor: Entity, doer: Option<Entity>, by: BoostBy) {
    if let Some(doer) = doer.filter(|doer| *doer != actor) {
        npc::attacked(world, actor, doer);
    }
    let Absorbed { points, spent, .. } = strip(world, actor, by);
    if points <= 0.0 {
        return;
    }
    let shown = stat::whole(points).to_string();
    let subject = PopSubject::Stripped { points };
    pop::pop_about(world, actor, shown, PopShader::DamagePop, subject);
    for status in spent {
        end_spent(world, actor, status);
    }
}

/// A script that may hold a shield: of the amount when the script states it outright, and
/// whether its status stays on once the shield is spent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shields {
    pub amount: Option<f32>,
    pub stays: bool,
}

impl ReachDef for Shields {}

/// A script that may strip shields: by the amount when the script states it outright, as a share
/// of each or as points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strips {
    pub by: Option<f32>,
    pub share: bool,
}

impl ReachDef for Strips {}

/// A script that may hold a shield gain: by the share when the script states it outright.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainsShields {
    pub by: Option<f32>,
}

impl ReachDef for GainsShields {}

/// What the aspect whose scripts are `row`'s holds of shields, as its tooltip lists it: the
/// shield it holds, and how much larger or smaller it makes the shields its holder gains.
pub fn held_lines(content: &Content, row: OwnerRow) -> Vec<String> {
    let words = &messages::of(content).combat;
    let may = content.built::<Scripts>().may_do(row);
    let shields = may.reaching::<Shields>().map(|shield| match shield.amount {
        Some(amount) => words.shield_of(amount),
        None => words.shield_some().to_owned(),
    });
    let gains = may.reaching::<GainsShields>().filter_map(|gains| {
        let by = gains.by?;
        Some(words.shield_gain(Direction::of(by), by.abs()))
    });
    shields.chain(gains).collect()
}

/// What a row's scripts may strip of someone's shields, as its card says it without running them.
pub fn strip_lines(content: &Content, row: OwnerRow) -> Vec<String> {
    let words = &messages::of(content).combat;
    let may = content.built::<Scripts>().may_do(row);
    may.reaching::<Strips>()
        .filter_map(|strips| {
            let by = strips.by?;
            Some(if strips.share {
                words.strips_shields(by)
            } else {
                words.strips_shield_points(by)
            })
        })
        .collect()
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .effect::<HoldShield>("shield")
        .effect::<StripShield>("strip_shield")
        .effect::<ShieldGain>("shield_gain")
        .query::<IsShielded>("shielded");
}
