use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use std::fmt;
use std::sync::Arc;

use super::effects::{Bans, BoostsStat, Conceals, Empowers, Exempts, Perceives, Resists, Wards};
use super::{AspectSource, StatusEffectId, StatusFilter, Statuses};
use crate::core::content::Content;
use crate::core::content::SchemaMark;
use crate::core::script::{Eval, FlowCx, OwnerRow, ReachDef, Scripts, Value};
use crate::core::text::LineText;
use crate::core::time::UnixMillis;
use crate::core::units::Meters;
use crate::systems::combat::damage_type::DamageTypeId;
use crate::systems::messages::{self, Direction, Messages, messages};
use crate::systems::mount::RiderAct;
use crate::systems::shield;
use crate::systems::skill::{SkillDef, SkillSet, SkillTypeId};
use crate::systems::stat::StatBoost;

/// Everything an actor's active aspects hold on it, let go with the aspect that holds it.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Traits(pub Vec<HeldTrait>);

#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HeldTrait {
    pub source: AspectSource,
    pub held: Trait,
}

/// One thing an aspect holds on its actor for as long as it is active.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Trait {
    Boost(HeldBoost),
    /// Blows of one damage type, or of every type, land on the actor for less by a share of
    /// them, for more by a negative one, or not at all.
    Resistance {
        /// The damage type of the blows.
        #[schemars(transform = SchemaMark::Blank.with("every damage type"))]
        damage: Option<DamageTypeId>,
        /// How much less harm the blows do.
        by: Share,
        #[schemars(transform = SchemaMark::Blank.with("always"))]
        when: Option<ConditionId>,
    },
    /// Statuses that pass the filter cannot be put on the actor.
    Ward(HeldWard),
    Ban(Ban),
    Exemption(Exemption),
    /// Seen only by itself, its party and those who perceive it, and spectral: with no footsteps,
    /// treading no cover and stirring no liquid.
    Concealment,
    /// The actor sees the concealed: those within a distance of it, or all of them with none.
    Perception {
        /// How near the concealed must be to be seen.
        #[schemars(transform = SchemaMark::Blank.with("any distance"))]
        within: Option<Meters>,
    },
    /// Blows the actor deals land for more by a share of them, or for less by a negative one:
    /// those of one damage type, those of skills of one type, or all.
    Might {
        /// The damage type of the blows.
        #[schemars(transform = SchemaMark::Blank.with("every damage type"))]
        damage: Option<DamageTypeId>,
        /// The type of the skills that deal the blows.
        #[schemars(transform = SchemaMark::Blank.with("any skill"))]
        skill_type: Option<SkillTypeId>,
        /// What the might counts against: the whole blow, or only what shields take of it.
        to: MightTo,
        /// The share added to the blow, or taken off it when negative.
        by: f32,
        #[schemars(transform = SchemaMark::Blank.with("always"))]
        when: Option<ConditionId>,
    },
    /// A pool that takes blows before the actor's health does: what is left of it.
    Shield {
        /// How much harm the shield can still take.
        left: f32,
    },
    /// Shields the actor gains are larger by a share of them, or smaller by a negative one.
    ShieldGain {
        /// The share added to shields gained, or taken off them when negative.
        by: f32,
    },
}

/// A boost of a stat, for as long as its test holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldBoost {
    pub boost: StatBoost,
    pub when: Option<ConditionId>,
}

/// The statuses kept off, for as long as its test holds.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldWard {
    pub statuses: StatusFilter,
    pub when: Option<ConditionId>,
}

/// Declares how a held trait is written: a file leaves out the test of one that always holds, and
/// a binary format, which can't tell a field left out from a missing one, always carries it.
macro_rules! held_under_a_test {
    ($held:ident, $row:ident, $what:ident: $of:ty) => {
        #[derive(Serialize, Deserialize)]
        struct $row {
            #[serde(flatten)]
            $what: $of,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            when: Option<ConditionId>,
        }

        impl Serialize for $held {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                if serializer.is_human_readable() {
                    return $row {
                        $what: self.$what.clone(),
                        when: self.when,
                    }
                    .serialize(serializer);
                }
                (&self.$what, self.when).serialize(serializer)
            }
        }

        impl<'de> Deserialize<'de> for $held {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<$held, D::Error> {
                let ($what, when) = if deserializer.is_human_readable() {
                    let row = $row::deserialize(deserializer)?;
                    (row.$what, row.when)
                } else {
                    Deserialize::deserialize(deserializer)?
                };
                Ok($held { $what, when })
            }
        }

        impl JsonSchema for $held {
            fn inline_schema() -> bool {
                <$of>::inline_schema()
            }

            fn schema_name() -> std::borrow::Cow<'static, str> {
                <$of>::schema_name()
            }

            fn schema_id() -> std::borrow::Cow<'static, str> {
                <$of>::schema_id()
            }

            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                <$of>::json_schema(generator)
            }
        }
    };
}

held_under_a_test!(HeldBoost, HeldBoostRow, boost: StatBoost);
held_under_a_test!(HeldWard, HeldWardRow, statuses: StatusFilter);

/// What might counts against: a blow as a whole, or only what shields take of it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MightTo {
    #[default]
    Blows,
    Shields,
}

impl MightTo {
    pub fn is_blows(&self) -> bool {
        *self == MightTo::Blows
    }
}

/// How much of a blow a resistance takes off: a part of it, or all of it whatever else is held.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Share {
    /// A share of the blow is taken off; a negative share adds to it.
    Part(f32),
    Immune,
}

/// One thing an actor may not do of its own will.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Ban {
    Move,
    Skills(SkillSet),
    Items,
    Gather,
    Interact,
    PickUp,
}

/// What a seat does not let its rider do is a ban its mount holds: `Skills` as every skill, and
/// each other act as itself.
impl From<RiderAct> for Ban {
    fn from(act: RiderAct) -> Ban {
        match act {
            RiderAct::Skills => Ban::Skills(SkillSet::All),
            RiderAct::Items => Ban::Items,
            RiderAct::Gather => Ban::Gather,
            RiderAct::Interact => Ban::Interact,
            RiderAct::PickUp => Ban::PickUp,
        }
    }
}

/// One thing an actor is left out of.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Exemption {
    /// Being singled out as the target of a skill by anyone else.
    Targeting,
    /// Being moved by anyone else.
    Displacement,
}

/// What an actor is about to do, asked of its bans.
#[derive(Clone, Copy)]
pub enum Attempt<'a> {
    Move,
    Skill(&'a SkillDef),
    Item,
    Gather,
    Interact,
    PickUp,
}

impl Ban {
    pub fn stops(&self, attempt: Attempt) -> bool {
        match (self, attempt) {
            (Ban::Move, Attempt::Move)
            | (Ban::Items, Attempt::Item)
            | (Ban::Gather, Attempt::Gather)
            | (Ban::Interact, Attempt::Interact)
            | (Ban::PickUp, Attempt::PickUp) => true,
            (Ban::Skills(skills), Attempt::Skill(skill)) => skills.holds(&skill.types),
            _ => false,
        }
    }
}

/// The test a trait is held under, judged on each blow: one its aspect's scripts state, found
/// among what they reach.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConditionId(pub u64);

/// A test an aspect's script holds a trait under, compiled to be judged on a blow.
#[derive(Clone)]
pub struct BlowCondition {
    pub id: ConditionId,
    pub test: Arc<Eval>,
}

impl fmt::Debug for BlowCondition {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "BlowCondition({})", self.id.0)
    }
}

impl ReachDef for BlowCondition {}

/// What a blow meets in what its target holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resisted {
    Immune,
    /// The shares of every resistance and weakness that count, added up.
    Share(f32),
}

impl Trait {
    /// Whether an aspect holding this again holds it in place of `held`, rather than beside it.
    fn replaces(&self, held: &Trait) -> bool {
        match (self, held) {
            (Trait::Boost(new), Trait::Boost(old)) => {
                new.when == old.when
                    && new.boost.stat == old.boost.stat
                    && new.boost.by.is_share() == old.boost.by.is_share()
            }
            (Trait::Ward(new), Trait::Ward(old)) => new == old,
            (
                Trait::Resistance { damage, when, .. },
                Trait::Resistance {
                    damage: held_damage,
                    when: held_when,
                    ..
                },
            ) => damage == held_damage && when == held_when,
            (
                Trait::Might {
                    damage,
                    skill_type,
                    to,
                    when,
                    ..
                },
                Trait::Might {
                    damage: held_damage,
                    skill_type: held_skill_type,
                    to: held_to,
                    when: held_when,
                    ..
                },
            ) => {
                (damage, skill_type, to, when) == (held_damage, held_skill_type, held_to, held_when)
            }
            (Trait::Perception { .. }, Trait::Perception { .. })
            | (Trait::Shield { .. }, Trait::Shield { .. })
            | (Trait::ShieldGain { .. }, Trait::ShieldGain { .. }) => true,
            _ => false,
        }
    }
}

impl Traits {
    /// What `source` holds.
    pub fn of(&self, source: AspectSource) -> impl Iterator<Item = &Trait> {
        self.0
            .iter()
            .filter(move |held| held.source == source)
            .map(|held| &held.held)
    }
}

/// Has `source` hold on `actor` everything its scripts hold for as long as it is active, each
/// worked out as things stand now.
pub fn hold_rows(world: &mut World, actor: Entity, source: AspectSource) {
    let scripts = world.resource::<Scripts>().clone();
    let cx = match source {
        AspectSource::Npc(_) => FlowCx {
            owner: Some(actor),
            ..FlowCx::nobody()
        },
        _ => FlowCx::standalone(actor),
    };
    for procedure in source.scripts(&scripts) {
        procedure.hold_rows(world, &cx);
    }
}

pub fn hold(world: &mut World, actor: Entity, source: AspectSource, held: Trait) {
    let Ok(mut actor) = world.get_entity_mut(actor) else {
        return;
    };
    let Some(mut traits) = actor.get_mut::<Traits>() else {
        return;
    };
    let fresh = HeldTrait { source, held };
    if traits.0.contains(&fresh) {
        return;
    }
    match traits
        .0
        .iter_mut()
        .find(|old| old.source == source && fresh.held.replaces(&old.held))
    {
        Some(old) => *old = fresh,
        None => traits.0.push(fresh),
    }
}

/// Has `source` hold `held` on `actor` no longer, and keep whatever else it holds there.
pub fn release(world: &mut World, actor: Entity, source: AspectSource, held: &Trait) {
    let lets_go = |kept: &HeldTrait| kept.source == source && kept.held == *held;
    if let Some(mut traits) = world.get_mut::<Traits>(actor)
        && traits.0.iter().any(lets_go)
    {
        traits.0.retain(|kept| !lets_go(kept));
    }
}

/// The aspects that hold concealment on `actor`.
pub fn concealing(world: &World, actor: Entity) -> Vec<AspectSource> {
    world
        .get::<Traits>(actor)
        .into_iter()
        .flat_map(|traits| &traits.0)
        .filter(|held| held.held == Trait::Concealment)
        .map(|held| held.source)
        .collect()
}

pub fn drop(world: &mut World, actor: Entity, source: AspectSource) {
    if let Some(mut traits) = world.get_mut::<Traits>(actor)
        && traits.0.iter().any(|held| held.source == source)
    {
        traits.0.retain(|held| held.source != source);
    }
}

/// An actor's stat boosts, as its effective stats take them in.
pub fn boosts(world: &World, entity: Entity, into: &mut dyn FnMut(StatBoost)) {
    if let Some(traits) = world.get::<Traits>(entity) {
        for held in &traits.0 {
            if let Trait::Boost(held_boost) = held.held
                && holds(world, entity, held.source, held_boost.when, &[])
            {
                into(held_boost.boost);
            }
        }
    }
}

/// What a blow of the damage type `of` meets in what `target` holds: the resistances and
/// weaknesses for that type and those for every type, each counted while its test holds for
/// `blow`. A blow of no type meets only what covers every type.
pub fn resisted(
    world: &World,
    target: Entity,
    of: Option<DamageTypeId>,
    blow: &[Value],
) -> Resisted {
    let Some(traits) = world.get::<Traits>(target) else {
        return Resisted::Share(0.0);
    };
    let mut sum = 0.0;
    for held in &traits.0 {
        let Trait::Resistance { damage, by, when } = held.held else {
            continue;
        };
        if damage.is_some_and(|damage| Some(damage) != of)
            || !holds(world, target, held.source, when, blow)
        {
            continue;
        }
        match by {
            Share::Immune => return Resisted::Immune,
            Share::Part(part) => sum += part,
        }
    }
    Resisted::Share(sum)
}

/// The share `attacker`'s blows of the damage type `of`, dealt by a skill of the types
/// `skill_types`, are raised by against what they count against, `against`: every might that
/// matches, each counted while its test holds for `blow`, added up.
pub fn might(
    world: &World,
    attacker: Entity,
    against: MightTo,
    of: Option<DamageTypeId>,
    skill_types: &[SkillTypeId],
    blow: &[Value],
) -> f32 {
    let Some(traits) = world.get::<Traits>(attacker) else {
        return 0.0;
    };
    traits
        .0
        .iter()
        .filter_map(|held| match held.held {
            Trait::Might {
                damage,
                skill_type,
                to,
                by,
                when,
            } => {
                let matches = to == against
                    && damage.is_none_or(|damage| Some(damage) == of)
                    && skill_type.is_none_or(|kind| skill_types.contains(&kind))
                    && holds(world, attacker, held.source, when, blow);
                matches.then_some(by)
            }
            _ => None,
        })
        .sum()
}

/// Whether the test a trait of `holder`'s is held under holds for `blow`.
fn holds(
    world: &World,
    holder: Entity,
    source: AspectSource,
    when: Option<ConditionId>,
    blow: &[Value],
) -> bool {
    let Some(when) = when else {
        return true;
    };
    let scripts = world.resource::<Scripts>();
    let stated = source
        .row()
        .into_iter()
        .flat_map(|row| scripts.of(row))
        .flat_map(|procedure| procedure.may_do.reaching::<BlowCondition>())
        .find(|stated| stated.id == when);
    stated.is_some_and(|stated| {
        (stated.test)(world, &FlowCx::happening(holder, blow.to_vec())).truthy()
    })
}

/// The aspect whose ban stops it, if any does: a status, or the mount whose seat does not let it.
/// Of several the one whose ban lifts last, and a mount's only when nothing else bars it.
pub fn barring(world: &World, actor: Entity, attempt: Attempt) -> Option<AspectSource> {
    Some(stopping(world, actor, attempt).first()?.source)
}

/// How many aspects of `actor`'s stop it.
pub fn barring_count(world: &World, actor: Entity, attempt: Attempt) -> usize {
    stopping(world, actor, attempt).len()
}

/// Why `actor` may not do it, in the game's words, when a ban stops it: a mount's seat in the
/// mount's own words, and anything else by its name and what it stops.
pub fn refused(world: &World, actor: Entity, attempt: Attempt) -> Option<LineText> {
    let stopped = stopping(world, actor, attempt);
    let by = stopped.first()?;
    let content = world.resource::<Content>();
    let messages = messages::of(content);
    let (name, _) = by.source.named(content);
    let name = &*name;
    if let AspectSource::Mount(_) = by.source {
        return Some(messages.mount.not_from_mount(name).into());
    }
    let words = &messages.control;
    let said = match (attempt, &by.held) {
        (Attempt::Skill(skill), Trait::Ban(Ban::Skills(SkillSet::Of(kinds)))) => {
            match kinds.iter().find(|kind| skill.types.contains(kind)) {
                Some(kind) => words.barred_type(&kind.get(content).name, name),
                None => words.barred(name),
            }
        }
        (Attempt::Skill(_), _) => words.barred(name),
        (Attempt::Move, _) => words.cannot_move(name),
        (Attempt::Item, _) => words.cannot_use_items(name),
        (Attempt::Gather, _) => words.cannot_gather(name),
        (Attempt::Interact, _) => words.cannot_interact(name),
        (Attempt::PickUp, _) => words.cannot_pick_up(name),
    };
    Some(said.into())
}

/// Whether `actor` holds concealment.
pub fn conceals(world: &World, actor: Entity) -> bool {
    world
        .get::<Traits>(actor)
        .is_some_and(|traits| traits.0.iter().any(|held| held.held == Trait::Concealment))
}

/// Whether `actor` perceives the concealed who stand `away` from it.
pub fn perceives(world: &World, actor: Entity, away: Meters) -> bool {
    world.get::<Traits>(actor).is_some_and(|traits| {
        traits.0.iter().any(|held| match held.held {
            Trait::Perception { within } => within.is_none_or(|within| away <= within),
            _ => false,
        })
    })
}

/// The aspect that leaves `actor` out of it, if any does.
pub fn exempting(world: &World, actor: Entity, from: Exemption) -> Option<AspectSource> {
    world
        .get::<Traits>(actor)?
        .0
        .iter()
        .find_map(|held| (held.held == Trait::Exemption(from)).then_some(held.source))
}

/// When what `source` holds on `actor` lifts by itself: a status with an end at its end, and
/// anything else never.
pub fn lifts(world: &World, actor: Entity, source: AspectSource) -> Option<UnixMillis> {
    let AspectSource::Status(effect) = source else {
        return None;
    };
    let statuses = world.get::<Statuses>(actor)?;
    let held = statuses.0.iter().find(|status| status.effect == effect)?;
    held.until
}

/// The bans that stop it, one an aspect, in the order [`barring`] blames them.
fn stopping<'w>(world: &'w World, actor: Entity, attempt: Attempt) -> Vec<&'w HeldTrait> {
    let Some(traits) = world.get::<Traits>(actor) else {
        return Vec::new();
    };
    let mut stopped: Vec<&HeldTrait> = Vec::new();
    for held in &traits.0 {
        let Trait::Ban(ban) = &held.held else {
            continue;
        };
        if ban.stops(attempt) && stopped.iter().all(|other| other.source != held.source) {
            stopped.push(held);
        }
    }
    stopped.sort_by_key(|held| {
        let mount = matches!(held.source, AspectSource::Mount(_));
        let lifts = lifts(world, actor, held.source);
        (
            mount,
            std::cmp::Reverse(lifts.is_none()),
            std::cmp::Reverse(lifts),
        )
    });
    stopped
}

/// The aspect whose ward keeps the status `effect` off `actor`, if any does.
pub fn warding(world: &World, actor: Entity, effect: StatusEffectId) -> Option<AspectSource> {
    let content = world.resource::<Content>();
    world.get::<Traits>(actor)?.0.iter().find_map(|held| {
        let Trait::Ward(ward) = &held.held else {
            return None;
        };
        let warded = ward.statuses.passes(content, effect)
            && holds(world, actor, held.source, ward.when, &[]);
        warded.then_some(held.source)
    })
}

/// What the aspect whose scripts are `row`'s holds on its actor, a line a trait, as its tooltip
/// lists them: bans, exemptions, concealment and perception, its shield and shield gain, stat
/// boosts, resistances and weaknesses, wards, then might.
pub fn lines(content: &Content, row: OwnerRow) -> Vec<LineText> {
    let messages = messages::of(content);
    let may = content.built::<Scripts>().may_do(row);
    let bans: Vec<&Ban> = may.reaching::<Bans>().map(|bans| &bans.0).collect();
    let bans = ban_lines(content, messages, &bans);
    let exemptions = may.reaching::<Exempts>().map(|exempts| {
        LineText::from(match exempts.0 {
            Exemption::Targeting => messages.control.untargetable(),
            Exemption::Displacement => messages.control.unmovable(),
        })
    });
    let boosts = may
        .reaching::<BoostsStat>()
        .map(|boost| boost_line(messages, *boost));
    let resistances = may
        .reaching::<Resists>()
        .filter_map(|resist| resist_line(content, messages, resist));
    let wards = may
        .reaching::<Wards>()
        .flat_map(|ward| ward_lines(content, messages, &ward.0));
    let might = may
        .reaching::<Empowers>()
        .filter_map(|empower| might_line(content, messages, empower));
    let hides = may
        .reaching::<Conceals>()
        .map(|_| LineText::from(messages.control.concealed()));
    let sight = may.reaching::<Perceives>().map(|sight| match sight.within {
        Some(within) => LineText::from(messages.control.perceives_within(within.0)),
        None => messages.control.perceives().into(),
    });
    let exemptions = exemptions.chain(hides).chain(sight);
    let held = shield::effects::held_lines(content, row)
        .into_iter()
        .chain(boosts)
        .chain(resistances)
        .chain(wards)
        .chain(might)
        .map(LineText::plain);
    bans.into_iter().chain(exemptions).chain(held).collect()
}

/// Bans in words: one line naming every act they stop, or that they stop them all, and one for
/// the kinds of skill a ban on the others spares.
pub fn ban_lines(content: &Content, messages: &Messages, bans: &[&Ban]) -> Vec<LineText> {
    if bans.is_empty() {
        return Vec::new();
    }
    let words = &messages.control;
    let kinds = |kinds: &[SkillTypeId]| {
        let named = kinds.iter().map(|kind| kind.get(content).name.as_str());
        messages
            .interface
            .either(named.map(LineText::plain).collect())
    };
    let mut acts: Vec<LineText> = Vec::new();
    let mut spared: Vec<LineText> = Vec::new();
    for ban in bans {
        match ban {
            Ban::Move => acts.push(words.act_move().into()),
            Ban::Skills(SkillSet::Of(of)) => acts.push(words.act_kinds(kinds(of))),
            Ban::Skills(SkillSet::All) => acts.push(words.act_skills().into()),
            Ban::Skills(SkillSet::But(but)) => {
                acts.push(words.act_skills().into());
                spared.push(words.spares(kinds(but)));
            }
            Ban::Items => acts.push(words.act_items().into()),
            Ban::Gather => acts.push(words.act_gather().into()),
            Ban::Interact => acts.push(words.act_interact().into()),
            Ban::PickUp => acts.push(words.act_pick_up().into()),
        }
    }
    let stops = if helpless(bans) {
        words.cannot_act().into()
    } else {
        words.stops(messages.interface.either(acts))
    };
    [stops].into_iter().chain(spared).collect()
}

/// Whether the bans together stop every act an actor has: moving, items, gathering, interacting,
/// picking up, and skills, all of them or all but some kinds.
pub fn helpless(bans: &[&Ban]) -> bool {
    let has = |wanted: fn(&Ban) -> bool| bans.iter().any(|ban| wanted(ban));
    has(|ban| *ban == Ban::Move)
        && has(|ban| matches!(ban, Ban::Skills(SkillSet::All | SkillSet::But(_))))
        && has(|ban| *ban == Ban::Items)
        && has(|ban| *ban == Ban::Gather)
        && has(|ban| *ban == Ban::Interact)
        && has(|ban| *ban == Ban::PickUp)
}

/// A resistance in words: a weakness when its share is negative. One whose share its script
/// does not state outright says nothing.
pub fn resist_line(content: &Content, messages: &Messages, resist: &Resists) -> Option<String> {
    let words = &messages.combat;
    let damage = resist
        .damage
        .map(|damage| damage.get(content).name.as_str());
    Some(match (resist.by?, damage) {
        (Share::Immune, Some(damage)) => words.immune_to(damage),
        (Share::Immune, None) => words.immune_to_all().to_owned(),
        (Share::Part(part), Some(damage)) if part < 0.0 => words.weakness(damage, -part),
        (Share::Part(part), None) if part < 0.0 => words.weakness_all(-part),
        (Share::Part(part), Some(damage)) => words.resistance(damage, part),
        (Share::Part(part), None) => words.resistance_all(part),
    })
}

fn might_line(content: &Content, messages: &Messages, empower: &Empowers) -> Option<String> {
    let words = &messages.combat;
    let by = empower.by?;
    let (direction, share) = (Direction::of(by), by.abs());
    if empower.to == MightTo::Shields {
        return Some(words.might_to_shields(direction, share));
    }
    let damage = empower
        .damage
        .map(|damage| damage.get(content).name.as_str());
    let kind = empower
        .skill_type
        .map(|kind| kind.get(content).name.as_str());
    Some(match (damage, kind) {
        (Some(damage), Some(kind)) => words.might_of_with(damage, direction, kind, share),
        (Some(damage), None) => words.might_of(damage, direction, share),
        (None, Some(kind)) => words.might_with(direction, kind, share),
        (None, None) => words.might(direction, share),
    })
}

/// A stat boost in words: by how much when its script states that outright.
pub fn boost_line(messages: &Messages, boost: BoostsStat) -> String {
    let stat = boost.stat.named(&messages.stat);
    match (boost.amount, boost.share) {
        (Some(share), true) => messages
            .stat
            .boost_share(Direction::of(share), share.abs(), stat),
        (Some(by), false) => messages.item.boost_by(by.abs(), Direction::of(by), stat),
        (None, _) => messages.item.boosts(stat),
    }
}

/// A ward in words: the status it names, else a line for each type it names, else its category,
/// else every status.
pub fn ward_lines(content: &Content, messages: &Messages, ward: &StatusFilter) -> Vec<String> {
    let words = &messages.control;
    if let Some(effect) = ward.effect {
        return vec![words.warded(&effect.get(content).name)];
    }
    if !ward.types.is_empty() {
        let types = ward.types.iter();
        return types
            .map(|kind| words.wards(&kind.get(content).name))
            .collect();
    }
    vec![match ward.category {
        Some(category) => words.wards(category.named(&messages.status)),
        None => words.wards_all().to_owned(),
    }]
}

messages! {
    /// What the game says of what a status keeps its carrier from, and what it keeps from them.
    pub struct ControlMessages {
        /// What is said of whoever holds a ward against one status, `{status}`.
        warded(status: Text),
        /// What is said of whoever holds a ward against the statuses of one kind, `{kind}`: a
        /// status type, or those that help or those that hinder.
        wards(kind: Text),
        /// What is said of whoever holds a ward against every status.
        wards_all,
        /// What refuses a skill a ban stops, by the aspect that holds the ban, `{status}`.
        barred(status: Text),
        /// What refuses a skill a ban on skills of its kind, `{kind}`, stops, by the aspect that
        /// holds the ban, `{status}`.
        barred_type(kind: Text, status: Text),
        /// What refuses a walk, by the aspect that holds the ban on moving, `{status}`.
        cannot_move(status: Text),
        /// What refuses the use of an item, by the aspect that holds the ban, `{status}`.
        cannot_use_items(status: Text),
        /// What refuses working a resource, by the aspect that holds the ban, `{status}`.
        cannot_gather(status: Text),
        /// What refuses talking, trading or using a thing, by the aspect that holds the ban,
        /// `{status}`.
        cannot_interact(status: Text),
        /// What refuses picking something up, by the aspect that holds the ban, `{status}`.
        cannot_pick_up(status: Text),
        /// What is said of whoever holds bans: the acts they stop, `{acts}`, as a choice between
        /// them.
        stops[acts: Line],
        /// What is said of whoever holds bans that together stop every act.
        cannot_act,
        /// What is said beside a ban on every skill but some: the kinds it spares, `{kinds}`.
        spares[kinds: Line],
        /// Moving, as one of the acts bans stop.
        act_move,
        /// Using skills, as one of the acts bans stop.
        act_skills,
        /// Using skills of some kinds, `{kinds}`, as one of the acts bans stop.
        act_kinds[kinds: Line],
        /// Using items, as one of the acts bans stop.
        act_items,
        /// Working a resource, as one of the acts bans stop.
        act_gather,
        /// Talking, trading and using things, as one of the acts bans stop.
        act_interact,
        /// Picking things up, as one of the acts bans stop.
        act_pick_up,
        /// What is said of whoever no one else can single out as a target, and what refuses
        /// singling them out.
        untargetable,
        /// What is said of whoever no one else can move.
        unmovable,
        /// What is said of whoever only their party and those with sight of the concealed see.
        concealed,
        /// What is said of whoever sees the concealed, however far.
        perceives,
        /// What is said of whoever sees the concealed within a distance of them, in metres,
        /// `{meters}`.
        perceives_within(meters: Number),
        /// What a screen reader names the mark over someone who sees the player's concealed
        /// character.
        seen,
        /// How long a ban still holds, in whole seconds, `{seconds}`.
        seconds_left(seconds: Number),
    }
}
