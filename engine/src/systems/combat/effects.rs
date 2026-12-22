use crate::core::script::Reach;
use crate::core::script::ReachDef;
use crate::core::script::Vocabulary;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::damage_type::DamageTypeId;
use super::{Blow, BlowSource};
use crate::core::content::Content;
use crate::core::content::SchemaMark;
use crate::core::script::{
    Arrow, Compiler, EffectDef, EffectStep, EventKind, NEXT, ScriptFault, ValueType,
};
use crate::core::script::{EffectCall, Expr, OwnerRow, Scripts};
use crate::systems::aim::{self as effects, AimedAll, Reaching};
use crate::systems::combat;
use crate::systems::equipment;
use crate::systems::messages;
use crate::systems::shield;
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::stat::{self, Vital};
use crate::systems::status;
use crate::systems::status::aspect::{Dealt, Struck};

/// Restores health, or mana, up to its maximum.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("stat"))]
pub struct Heal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[schemars(extend("default" = Vital::default()))]
    #[serde(default, skip_serializing_if = "Vital::is_health")]
    pub restores: Vital,
    pub by: HealBy,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HealBy {
    Full(Fully),
    #[schemars(extend("default" = 10.0))]
    Amount(Expr),
}

#[derive(JsonSchema, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fully {
    Full,
}

/// Takes health as a blow, or mana, which is a blow to nobody. A blow is of the damage type `of`
/// names, and is whose doing the flow says: an npc's own, the caster's whose skill ran, or
/// whoever put on the status whose script it is.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("stat"))]
pub struct Damage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[schemars(extend("default" = Vital::default()))]
    #[serde(default, skip_serializing_if = "Vital::is_health")]
    pub takes: Vital,
    /// What the blow is made of. Left out, it is of no type: nothing resists it by type and
    /// Armor does not lower it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<DamageOf>,
    #[schemars(extend("default" = 5.0))]
    pub by: Expr,
    /// Armor Penetration the blow has of its own, on top of its dealer's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub penetration: Option<Expr>,
    /// A share the blow lands harder on shields by, on top of its dealer's might against them:
    /// at 10, each point of it takes eleven points of shield. What passes a spent shield goes on
    /// at its plain strength.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_shields: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// What a blow is made of: a damage type, or one read from whoever deals it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DamageOf {
    Type(DamageTypeId),
    Read(DamageSource),
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DamageSource {
    /// The damage type of the weapon the dealer holds, or `otherwise` when it holds none that
    /// names one.
    HeldWeapon {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<DamageTypeId>,
    },
}

impl DamageOf {
    /// The damage type a blow `dealer` deals is made of.
    pub fn read(self, world: &World, dealer: Option<Entity>) -> Option<DamageTypeId> {
        match self {
            DamageOf::Type(of) => Some(of),
            DamageOf::Read(DamageSource::HeldWeapon { otherwise }) => dealer
                .and_then(|dealer| equipment::weapon_damage(world, dealer))
                .or(otherwise),
        }
    }
}

impl EffectDef for Heal {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_all_anywhere(cx, &self.who)?;
        let by = match &self.by {
            HealBy::Amount(amount) => Some(effects::number(cx, amount)?),
            HealBy::Full(_) => None,
        };
        let restores = self.restores;
        Ok(Box::new(move |world, flow, cx| {
            let amount = |world: &World| by.as_ref().map(|by| by(world, cx).as_num() as f32);
            match effects::aimed_all_anywhere(world, cx, &who) {
                AimedAll::Here(actors) => {
                    for actor in actors {
                        let amount = amount(world);
                        mend(world, actor, restores, amount);
                    }
                    EffectStep::Done
                }
                AimedAll::Elsewhere(client) => {
                    let amount = amount(world);
                    effects::carry(
                        world,
                        flow,
                        cx,
                        client,
                        Reaching::quietly(NEXT),
                        move |world, actor| {
                            mend(world, actor, restores, amount);
                            Ok(())
                        },
                    )
                }
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Heals)]
    }
}

impl EffectDef for Damage {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_all_anywhere(cx, &self.who)?;
        let by = effects::number(cx, &self.by)?;
        if self
            .penetration
            .as_ref()
            .and_then(constant)
            .is_some_and(|own| own < 0.0)
        {
            return Err(ScriptFault::new(
                "penetration below zero",
                "Armor Penetration of none or more: a blow cannot add to its target's Armor",
            ));
        }
        if self
            .to_shields
            .as_ref()
            .and_then(constant)
            .is_some_and(|share| share < 0.0)
        {
            return Err(ScriptFault::new(
                "weaker on shields",
                "a share of none or more: a blow lands on shields at least as hard as on health",
            ));
        }
        let penetration = cx.opt_expr(self.penetration.as_ref(), ValueType::Number)?;
        let to_shields = cx.opt_expr(self.to_shields.as_ref(), ValueType::Number)?;
        let (takes, of) = (self.takes, self.of);
        let held = status::effects::held_status(cx);
        let from = match cx.owner_row() {
            Some(row) if row.kind == SKILL_RUNNER => Some(BlowSource::Skill(row.id())),
            _ => held.map(BlowSource::Status),
        };
        Ok(Box::new(move |world, flow, cx| {
            let own = |world: &World| {
                penetration
                    .as_ref()
                    .map_or(0.0, |own| own(world, cx).as_num() as f32)
            };
            let on_shields = |world: &World| {
                to_shields
                    .as_ref()
                    .map_or(0.0, |share| share(world, cx).as_num() as f32)
            };
            match effects::aimed_all_anywhere(world, cx, &who) {
                AimedAll::Here(actors) => {
                    let echo = [EventKind::of::<Struck>(), EventKind::of::<Dealt>()]
                        .iter()
                        .any(|kind| cx.answers == Some(*kind));
                    for actor in actors {
                        let amount = by(world, cx).as_num() as f32;
                        if takes == Vital::Mana {
                            stat::drain(world, actor, Vital::Mana, amount);
                            continue;
                        }
                        let attacker = status::effects::doer(world, cx, held, actor);
                        let blow = Blow {
                            target: actor,
                            attacker,
                            amount,
                            of: of.and_then(|of| of.read(world, attacker.or(cx.subject))),
                            from,
                            penetration: own(world),
                            to_shields: on_shields(world),
                            echo,
                        };
                        combat::strike(world, blow);
                    }
                    EffectStep::Done
                }
                // Whoever is to blame is an entity of this world: hurt carried to another has
                // no attacker there, and is of the type the flow's subject would deal here.
                AimedAll::Elsewhere(client) => {
                    let amount = by(world, cx).as_num() as f32;
                    let of = of.and_then(|of| of.read(world, cx.subject));
                    let penetration = own(world);
                    let to_shields = on_shields(world);
                    effects::carry(
                        world,
                        flow,
                        cx,
                        client,
                        Reaching::quietly(NEXT),
                        move |world, actor| {
                            match takes {
                                Vital::Mana => stat::drain(world, actor, Vital::Mana, amount),
                                Vital::Health => {
                                    let blow = Blow {
                                        of,
                                        from,
                                        penetration,
                                        to_shields,
                                        ..Blow::plain(actor, None, amount)
                                    };
                                    combat::strike(world, blow);
                                }
                            }
                            Ok(())
                        },
                    )
                }
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        match self.takes {
            Vital::Health => vec![Reach::new(Damages {
                of: self.of,
                penetration: self
                    .penetration
                    .as_ref()
                    .and_then(constant)
                    .map(|own| own as f32),
                to_shields: self
                    .to_shields
                    .as_ref()
                    .and_then(constant)
                    .map(|share| share as f32),
            })],
            Vital::Mana => Vec::new(),
        }
    }
}

fn constant(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Num(value) => Some(*value),
        Expr::Int(value) => Some(*value as f64),
        _ => None,
    }
}

/// Gives `actor` `amount` of a vital back, or all of it when none is given. Health restored
/// this way is a heal, shown where it lands.
fn mend(world: &mut World, actor: Entity, restores: Vital, amount: Option<f32>) {
    match (restores, amount) {
        (Vital::Health, Some(amount)) => stat::heal(world, actor, amount),
        (Vital::Mana, Some(amount)) => stat::restore(world, actor, Vital::Mana, amount),
        (_, None) => stat::refill(world, actor, restores),
    }
}

/// A script that may heal someone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heals;

impl ReachDef for Heals {}

/// A script that may hurt someone: with a blow of what `of` names, or of no type, and of the
/// Armor Penetration of its own and the share it lands harder on shields by that the script
/// states outright.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Damages {
    pub of: Option<DamageOf>,
    pub penetration: Option<f32>,
    pub to_shields: Option<f32>,
}

/// What a row's scripts deal, as its card says it without running them: the damage types of the
/// blows they may deal, a blow that reads its dealer's weapon being of `weapon`, the Armor
/// Penetration those blows have of their own, how much harder they land on shields, and what
/// they strip of shields.
pub fn dealt_lines(content: &Content, row: OwnerRow, weapon: Option<DamageTypeId>) -> Vec<String> {
    let messages = messages::of(content);
    let may = content.built::<Scripts>().may_do(row);
    let blows: Vec<&Damages> = may.reaching::<Damages>().collect();
    let strips = shield::effects::strip_lines(content, row);
    if blows.is_empty() {
        return strips;
    }
    let mut types: Vec<DamageTypeId> = Vec::new();
    for blow in &blows {
        let of = match blow.of {
            Some(DamageOf::Type(of)) => Some(of),
            Some(DamageOf::Read(DamageSource::HeldWeapon { otherwise })) => weapon.or(otherwise),
            None => None,
        };
        if let Some(of) = of.filter(|of| !types.contains(of)) {
            types.push(of);
        }
    }
    let deals = if types.is_empty() {
        messages.combat.deals_untyped().to_owned()
    } else {
        let named = types.iter().map(|of| of.get(content).name.clone());
        let listed = messages.interface.listed_words(named.collect());
        messages.combat.deals(listed)
    };
    let own = blows
        .iter()
        .filter_map(|blow| blow.penetration)
        .fold(0.0, f32::max);
    let penetrates = (own > 0.0).then(|| messages.combat.penetrates(own));
    let harder = blows
        .iter()
        .filter_map(|blow| blow.to_shields)
        .fold(0.0, f32::max);
    let on_shields = (harder > 0.0).then(|| messages.combat.harder_on_shields(harder));
    std::iter::once(deals)
        .chain(penetrates)
        .chain(on_shields)
        .chain(strips)
        .collect()
}

impl ReachDef for Damages {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.effect::<Heal>("heal").effect::<Damage>("damage");
}
