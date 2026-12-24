use crate::core::script::Fill;
use crate::core::script::Reach;
use crate::core::script::ReachDef;
use crate::core::script::Vocabulary;
use crate::core::script::compile::Bound;
use crate::systems::item::ITEM_RUNNER;
use crate::systems::mount::MOUNT_RUNNER;
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::status::STATUS_EFFECT_RUNNER;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use std::sync::Arc;

use super::aspect::BLOW_FIELDS;
use super::traits::{BlowCondition, HeldBoost, HeldWard, MightTo};
use super::{
    Applied, AspectSource, Ban, ConditionId, Exemption, Share, StatusEffectDef, StatusEffectId,
    StatusFilter, Trait, traits,
};
use crate::core::content::SchemaMark;
use crate::core::content::serial;
use crate::core::content::{Content, ContentFile};
use crate::core::script::{
    Arrow, Compiler, EffectDef, EffectStep, Expr, FlowCx, NEXT, ScriptFault, ValueType,
};
use crate::core::script::{EffectCall, OwnerRow, Scripts};
use crate::core::units::{Meters, Seconds};
use crate::systems::aim::{self as effects, AimedAll, Reaching};
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::item::ItemId;
use crate::systems::messages;
use crate::systems::npc::{NPC_RUNNER, Npc};
use crate::systems::skill::{SkillId, SkillTypeId};
use crate::systems::stat::{BoostBy, StatBoost, StatKind};

/// The output `apply_status` takes when a ward kept the status off everyone it was put on.
pub const WARDED: &str = "warded";

/// Puts a status on actors, at a power and for a time; without seconds it holds until removed.
/// A ward its target holds keeps the status off: when it took on nobody for that, the flow goes
/// on along `warded` where that is wired.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct ApplyStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub effect: Fill<StatusEffectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = 1.0))]
    pub power: Option<Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("examples" = [10.0]))]
    pub seconds: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub warded: Arrow,
}

/// Takes statuses off actors: one effect, those of some types, those of a category, or every
/// status at all; with a count, no more than that many of each actor's, those soonest to end
/// first.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct RemoveStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    #[serde(flatten)]
    pub statuses: StatusFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("examples" = [1]))]
    pub count: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// A ward held on the subject for as long as the aspect whose script this is stays active on it:
/// no status the filter means can be put on it. What it already carries stays.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct Ward {
    #[serde(flatten)]
    pub statuses: StatusFilter,
    /// A test judged as a status is put on, on which alone the ward stands.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub when: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Bans held on the subject for as long as the aspect whose script this is stays active on it:
/// each act listed is one it cannot do of its own will.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct BanActs {
    pub acts: Vec<Ban>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Exemptions held on the subject for as long as the aspect whose script this is stays active on
/// it: each thing listed is one it is left out of.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct Exempt {
    pub from: Vec<Exemption>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Concealment held on the subject for as long as the aspect whose script this is stays active
/// on it: only itself, its party and those who perceive it see it, and the world it treads does
/// not answer it. It ends at once when the subject is harmed or uses a skill.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct Conceal {
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Perception held on the subject for as long as the aspect whose script this is stays active on
/// it: it sees the concealed within a distance of it, or all of them when none is given.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct Perceive {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Meters>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// A stat boost held on the subject for as long as the aspect whose script this is stays active
/// on it: a status, a worn or carried item, a passive skill.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("status"))]
pub struct Boost {
    pub stat: StatKind,
    #[schemars(extend("default" = 1.0))]
    pub by: Expr,
    /// Whether `by` is a share of the stat, 0.3 raising it by 30%, rather than points of it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub share: bool,
    /// A test judged each tick, on which alone the boost counts.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub when: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// A resistance held on the subject for as long as the aspect whose script this is stays active
/// on it: blows of one damage type, or of every type when none is named, land for less by a
/// share of them. A negative share is a weakness, and `immune` stops them whatever else is held.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("combat"))]
pub struct Resist {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage: Option<DamageTypeId>,
    pub by: ResistBy,
    /// A test judged on each blow, which reads the blow through `event`: the resistance counts
    /// only while it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub when: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ResistBy {
    Immune(Immunity),
    #[schemars(extend("default" = 0.25))]
    Share(Expr),
}

#[derive(JsonSchema, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Immunity {
    Immune,
}

/// Might held on the subject for as long as the aspect whose script this is stays active on it:
/// the blows it deals land for more by a share of them, or for less by a negative one. Those of
/// one damage type, those of skills of one type, or all of them when neither is named; against
/// the whole blow, or with `to: shields` only against what shields take of it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("combat"))]
pub struct Empower {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage: Option<DamageTypeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_type: Option<SkillTypeId>,
    /// What the might counts against: the whole blow, or only what shields take of it.
    #[schemars(extend("default" = MightTo::default()))]
    #[serde(default, skip_serializing_if = "MightTo::is_blows")]
    pub to: MightTo,
    #[schemars(extend("default" = 0.25))]
    pub by: Expr,
    /// A test judged on each blow, which reads the blow through `event`: the might counts only
    /// while it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Start.with(true))]
    pub when: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for Resist {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        let by = match &self.by {
            ResistBy::Immune(_) => None,
            ResistBy::Share(share) => {
                if constant(share).is_some_and(|share| !(-1.0..=1.0).contains(&share)) {
                    return Err(ScriptFault::new(
                        "share out of range",
                        "a share of the blow from -1 to 1, or immune",
                    ));
                }
                Some(effects::number(cx, share)?)
            }
        };
        let when = self
            .when
            .as_ref()
            .map(|when| blow_condition(cx, when))
            .transpose()?;
        cx.reaching(Reach::new(Resists {
            damage: self.damage,
            by: self.stated(),
            conditional: when.is_some(),
        }));
        let damage = self.damage;
        Ok(lasting(cx, source, move |world, _, cx| {
            let by = match &by {
                Some(share) => Share::Part((share(world, cx).as_num() as f32).clamp(-1.0, 1.0)),
                None => Share::Immune,
            };
            vec![Trait::Resistance { damage, by, when }]
        }))
    }
}

impl Resist {
    /// The share when the script states it outright.
    fn stated(&self) -> Option<Share> {
        match &self.by {
            ResistBy::Immune(_) => Some(Share::Immune),
            ResistBy::Share(share) => constant(share).map(Share::Part),
        }
    }
}

impl EffectDef for Empower {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        let by = effects::number(cx, &self.by)?;
        let when = self
            .when
            .as_ref()
            .map(|when| blow_condition(cx, when))
            .transpose()?;
        cx.reaching(Reach::new(Empowers {
            damage: self.damage,
            skill_type: self.skill_type,
            to: self.to,
            by: constant(&self.by),
            conditional: when.is_some(),
        }));
        let (damage, skill_type, to) = (self.damage, self.skill_type, self.to);
        Ok(lasting(cx, source, move |world, _, cx| {
            vec![Trait::Might {
                damage,
                skill_type,
                to,
                by: by(world, cx).as_num() as f32,
                when,
            }]
        }))
    }
}

/// Compiles the test a trait is held under, to be judged on each blow with the blow's fields in
/// reach and the trait's holder as its subject, and notes it among what the script reaches so
/// the trait finds it again.
pub fn blow_condition<'c>(
    cx: &mut Compiler<'c>,
    when: &'c Expr,
) -> Result<ConditionId, ScriptFault> {
    condition(cx, when, BLOW_FIELDS)
}

/// A test held with a trait, judged on what tells `fields`.
fn condition<'c>(
    cx: &mut Compiler<'c>,
    when: &'c Expr,
    fields: &'static [(&'static str, ValueType)],
) -> Result<ConditionId, ScriptFault> {
    let mut of_the_flow = None;
    when.visit(&mut |expr| {
        if matches!(expr, Expr::Local { .. } | Expr::State { .. }) {
            of_the_flow.get_or_insert(expr.kind().name());
        }
    });
    if let Some(read) = of_the_flow {
        return Err(ScriptFault::new(
            "test reads the flow",
            format!("a test judged long after this flow ended: it cannot read {read}"),
        ));
    }
    let test = cx.reading_event(fields, |cx| cx.expr(when, ValueType::Boolean))?;
    let mut stated = blake3::Hasher::new();
    stated.update(cx.identity().as_bytes());
    stated.update(&[0]);
    stated.update(cx.node().unwrap_or_default().as_bytes());
    let mut id = [0; 8];
    id.copy_from_slice(&stated.finalize().as_bytes()[..8]);
    let id = ConditionId(u64::from_le_bytes(id));
    cx.reaching(Reach::new(BlowCondition {
        id,
        test: Arc::new(test),
    }));
    Ok(id)
}

impl EffectDef for ApplyStatus {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next, WARDED => warded);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_all_anywhere(cx, &self.who)?;
        let power = cx.opt_expr(self.power.as_ref(), ValueType::Number)?;
        let seconds = cx.opt_expr(self.seconds.as_ref(), ValueType::Number)?;
        let effect = cx.row(&self.effect)?;
        let held = held_status(cx);
        let reacts = !self.warded.is_none();
        Ok(Box::new(move |world, flow, cx| {
            let strength = |world: &World| {
                let power = power
                    .as_ref()
                    .map_or(1.0, |power| power(world, cx).as_num() as f32);
                let lasts = seconds
                    .as_ref()
                    .map(|seconds| Seconds(seconds(world, cx).as_num() as f32));
                (power, lasts)
            };
            match effects::aimed_all_anywhere(world, cx, &who) {
                AimedAll::Here(actors) => {
                    let mut came = Vec::with_capacity(actors.len());
                    for actor in actors {
                        let (power, lasts) = strength(world);
                        let by = doer(world, cx, held, actor);
                        came.push(super::apply_by(world, actor, by, effect, power, lasts));
                    }
                    let warded = came.iter().any(|came| matches!(came, Applied::Warded(_)));
                    if reacts && warded && !came.contains(&Applied::Took) {
                        EffectStep::Output(WARDED)
                    } else {
                        EffectStep::Done
                    }
                }
                // Whoever put it there is an entity of this world: a status carried to another
                // has nobody to answer for it there, and what came of it is not told back.
                AimedAll::Elsewhere(client) => {
                    let (power, lasts) = strength(world);
                    effects::carry(
                        world,
                        flow,
                        cx,
                        client,
                        Reaching::quietly(NEXT),
                        move |world, actor| {
                            super::apply(world, actor, effect, power, lasts);
                            Ok(())
                        },
                    )
                }
            }
        }))
    }
    fn reach(&self, cx: &Compiler) -> Vec<Reach> {
        cx.peek(&self.effect, |bound| match bound {
            Bound::Row(row) if row.table == StatusEffectDef::TABLE => {
                Some(StatusEffectId::new(row.raw))
            }
            _ => None,
        })
        .map(|effect| Reach::new(Applies(effect)))
        .into_iter()
        .collect()
    }
}

impl EffectDef for RemoveStatus {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_all_anywhere(cx, &self.who)?;
        let count = cx.opt_expr(self.count.as_ref(), ValueType::Integer)?;
        let statuses = self.statuses.clone();
        Ok(Box::new(move |world, flow, cx| {
            let most = count
                .as_ref()
                .map(|count| usize::try_from(count(world, cx).as_int()).unwrap_or(0));
            match effects::aimed_all_anywhere(world, cx, &who) {
                AimedAll::Here(actors) => {
                    for actor in actors {
                        super::cleanse(world, actor, &statuses, most);
                    }
                    EffectStep::Done
                }
                AimedAll::Elsewhere(client) => {
                    let statuses = statuses.clone();
                    effects::carry(
                        world,
                        flow,
                        cx,
                        client,
                        Reaching::quietly(NEXT),
                        move |world, actor| {
                            super::cleanse(world, actor, &statuses, most);
                            Ok(())
                        },
                    )
                }
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Cleanses(self.statuses.clone()))]
    }
}

impl EffectDef for Ward {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        let when = self
            .when
            .as_ref()
            .map(|when| condition(cx, when, &[]))
            .transpose()?;
        let held = vec![Trait::Ward(HeldWard {
            statuses: self.statuses.clone(),
            when,
        })];
        Ok(lasting(cx, source, move |_, _, _| held.clone()))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Wards(self.statuses.clone()))]
    }
}

impl EffectDef for BanActs {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        if self.acts.is_empty() {
            return Err(ScriptFault::new(
                "ban of nothing",
                "at least one act to ban; acts lists none",
            ));
        }
        let held: Vec<Trait> = self.acts.iter().cloned().map(Trait::Ban).collect();
        Ok(lasting(cx, source, move |_, _, _| held.clone()))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        self.acts
            .iter()
            .map(|act| Reach::new(Bans(act.clone())))
            .collect()
    }
}

impl EffectDef for Exempt {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        if self.from.is_empty() {
            return Err(ScriptFault::new(
                "exempt from nothing",
                "at least one thing to be exempt from; from lists none",
            ));
        }
        let held: Vec<Trait> = self.from.iter().copied().map(Trait::Exemption).collect();
        Ok(lasting(cx, source, move |_, _, _| held.clone()))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        self.from
            .iter()
            .map(|from| Reach::new(Exempts(*from)))
            .collect()
    }
}

impl EffectDef for Conceal {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        Ok(lasting(cx, source, |_, _, _| vec![Trait::Concealment]))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Conceals)]
    }
}

impl EffectDef for Perceive {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        let within = self.within;
        if within.is_some_and(|within| within.0 <= 0.0) {
            return Err(ScriptFault::new(
                "sight of no reach",
                "a distance above 0, or none to see the concealed however far",
            ));
        }
        Ok(lasting(cx, source, move |_, _, _| {
            vec![Trait::Perception { within }]
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Perceives {
            within: self.within,
        })]
    }
}

impl EffectDef for Boost {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let source = source_of(cx)?;
        let by = effects::number(cx, &self.by)?;
        let when = self
            .when
            .as_ref()
            .map(|when| condition(cx, when, &[]))
            .transpose()?;
        let (stat, share) = (self.stat, self.share);
        Ok(lasting(cx, source, move |world, _, cx| {
            let amount = by(world, cx).as_num() as f32;
            let by = if share {
                BoostBy::Share(amount)
            } else {
                BoostBy::Points(amount)
            };
            vec![Trait::Boost(HeldBoost {
                boost: StatBoost { stat, by },
                when,
            })]
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(BoostsStat {
            stat: self.stat,
            amount: constant(&self.by),
            share: self.share,
        })]
    }
}

/// The statuses a row's scripts may put on someone, each once, in the order the scripts name
/// them.
pub fn applied_by(content: &Content, row: OwnerRow) -> Vec<StatusEffectId> {
    let mut applied = Vec::new();
    for Applies(status) in content.built::<Scripts>().may_do(row).reaching::<Applies>() {
        if !applied.contains(status) {
            applied.push(*status);
        }
    }
    applied
}

/// What a row's scripts may take off someone, as its card says it without running them.
pub fn cure_lines(content: &Content, row: OwnerRow) -> Vec<String> {
    let messages = messages::of(content);
    let words = &messages.status;
    let may = content.built::<Scripts>().may_do(row);
    let mut lines = Vec::new();
    for Cleanses(cured) in may.reaching::<Cleanses>() {
        let said: Vec<String> = match (cured.effect, cured.types.as_slice(), cured.category) {
            (Some(status), ..) => vec![words.cures_status(&status.get(content).name)],
            (None, [], Some(category)) => vec![words.cures(category.named(words))],
            (None, [], None) => vec![words.cures_all().to_owned()],
            (None, types, _) => types
                .iter()
                .map(|kind| words.cures(&kind.get(content).name))
                .collect(),
        };
        for line in said {
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    lines
}

/// The boosts an item's script holds while worn or carried, as its card lists them.
pub fn boosts_of(content: &Content, item: ItemId) -> Vec<BoostsStat> {
    content
        .built::<Scripts>()
        .may_do(OwnerRow::of_row(item))
        .reaching::<BoostsStat>()
        .copied()
        .collect()
}

/// Whose doing what a flow does to `target` is: the npc whose script it is, else the flow's
/// subject when that is someone else, else whoever put on `target` the status `held` whose
/// script it is.
pub fn doer(
    world: &World,
    cx: &FlowCx,
    held: Option<StatusEffectId>,
    target: Entity,
) -> Option<Entity> {
    cx.owner
        .filter(|owner| world.get::<Npc>(*owner).is_some())
        .or_else(|| cx.subject.filter(|subject| *subject != target))
        .or_else(|| super::source(world, target, held?))
}

/// The status whose script is being compiled, when it is one's.
pub fn held_status(cx: &Compiler) -> Option<StatusEffectId> {
    cx.owner_row()
        .filter(|row| row.kind == STATUS_EFFECT_RUNNER)
        .map(|row| row.id::<StatusEffectDef>())
}

/// The call of an effect that has `source`, whose script is being compiled, hold what `held` works
/// out on whoever it is active on: the npc itself for an npc's own, the subject for any other.
pub fn lasting(
    cx: &mut Compiler,
    source: AspectSource,
    held: impl Fn(&World, Entity, &FlowCx) -> Vec<Trait> + Send + Sync + 'static,
) -> EffectCall {
    let own = matches!(source, AspectSource::Npc(_));
    if !own {
        cx.reads_subject();
    }
    cx.lasting(move |world, cx| {
        let Some(holder) = (if own { cx.owner } else { cx.subject }) else {
            return;
        };
        for held in held(world, holder, cx) {
            traits::hold(world, holder, source, held);
        }
    })
}

/// The aspect a trait belongs to, from the row whose script it is in. A trait lasts as long as
/// its aspect, so a script that runs on none has nothing to hold it.
pub fn source_of(cx: &Compiler) -> Result<AspectSource, ScriptFault> {
    let expected = "a status effect's, an item's, a mount's, an npc's or a passive skill's script: \
                    elsewhere, put a status that holds it on the actor with apply_status";
    let Some(row) = cx.owner_row() else {
        return Err(ScriptFault::new("trait without an aspect", expected));
    };
    match row.kind {
        STATUS_EFFECT_RUNNER => Ok(AspectSource::Status(row.id())),
        MOUNT_RUNNER => Ok(AspectSource::Mount(row.id())),
        ITEM_RUNNER => Ok(AspectSource::Item(row.id())),
        NPC_RUNNER => Ok(AspectSource::Npc(row.id())),
        SKILL_RUNNER => {
            let skill: SkillId = row.id();
            if skill.is_passive(cx.content) {
                Ok(AspectSource::Skill(skill))
            } else {
                Err(ScriptFault::new(
                    "trait in an active skill",
                    "a passive skill: an active one's script runs on use, with nothing to hold a \
                     trait. Put a status that holds it on the actor with apply_status",
                ))
            }
        }
        _ => Err(ScriptFault::new("trait without an aspect", expected)),
    }
}

/// The number `expr` is when the script states it outright.
pub fn constant(expr: &Expr) -> Option<f32> {
    match expr {
        Expr::Num(value) => Some(*value as f32),
        Expr::Int(value) => Some(*value as f32),
        _ => None,
    }
}

/// A script that may give someone a status effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Applies(pub StatusEffectId);

impl ReachDef for Applies {}

/// A script that may take statuses off someone: those the filter means.
#[derive(Clone, Debug, PartialEq)]
pub struct Cleanses(pub StatusFilter);

impl ReachDef for Cleanses {}

/// A script that may hold a resistance on its holder: by the share when the script states it
/// outright, and only at times when it is held under a test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resists {
    pub damage: Option<DamageTypeId>,
    pub by: Option<Share>,
    pub conditional: bool,
}

impl ReachDef for Resists {}

/// A script that may hold might on its holder: by the share when the script states it outright,
/// and only at times when it is held under a test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Empowers {
    pub damage: Option<DamageTypeId>,
    pub skill_type: Option<SkillTypeId>,
    pub to: MightTo,
    pub by: Option<f32>,
    pub conditional: bool,
}

impl ReachDef for Empowers {}

/// A script that may ward its holder against the statuses the filter means.
#[derive(Clone, Debug, PartialEq)]
pub struct Wards(pub StatusFilter);

impl ReachDef for Wards {}

/// A script that may hold a ban on its holder.
#[derive(Clone, Debug, PartialEq)]
pub struct Bans(pub Ban);

impl ReachDef for Bans {}

/// A script that may hold an exemption on its holder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exempts(pub Exemption);

impl ReachDef for Exempts {}

/// A script that may hold concealment on its holder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conceals;

impl ReachDef for Conceals {}

/// A script that may hold perception on its holder: of the concealed within a distance, or of
/// all of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Perceives {
    pub within: Option<Meters>,
}

impl ReachDef for Perceives {}

/// A script that may boost a stat: by the amount when the script states it outright, in points
/// of the stat or as a share of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoostsStat {
    pub stat: StatKind,
    pub amount: Option<f32>,
    pub share: bool,
}

impl ReachDef for BoostsStat {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .effect::<ApplyStatus>("apply_status")
        .effect::<RemoveStatus>("remove_status")
        .effect::<Boost>("boost")
        .effect::<Ward>("ward")
        .effect::<BanActs>("ban")
        .effect::<Exempt>("exempt")
        .effect::<Conceal>("conceal")
        .effect::<Perceive>("perceive")
        .effect::<Resist>("resist")
        .effect::<Empower>("empower");
}
