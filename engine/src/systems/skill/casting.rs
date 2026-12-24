use crate::core::script::Reach;
use crate::core::script::Vocabulary;
use crate::systems::equipment::category;
use crate::systems::item;
use crate::systems::item::Used;
use crate::systems::skill::Casts;
use crate::systems::skill::SKILL_RUNNER;
use bevy_ecs::entity::MapEntities;
use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Cooldowns, Rank, SkillId, SkillMessages, Targeting};
use crate::core::content::Content;
use crate::core::content::{SchemaMark, serial};
use crate::core::par;
use crate::core::script::{
    Arrow, Compiler, EffectDef, EffectStep, Eval, NEXT, REFUSED, ScriptFault, Value, ValueType,
};
use crate::core::script::{EffectCall, EventKind, Expr, Instances, Owner, OwnerRow, Scripts};
use crate::core::text::LineText;
use crate::core::tick::{Cached, Planner};
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::{MeterPos, Meters, StoreyPos};
use crate::core::vfx::{VfxPlay, VfxSite};
use crate::systems::actor::{self, Motion, playing};
use crate::systems::aim::{self as effects};
use crate::systems::area::vfx::{self, Delivery};
use crate::systems::combat::{self, Relation};
use crate::systems::item::Inventory;
use crate::systems::mention::Mention;
use crate::systems::messages;
use crate::systems::mount;
use crate::systems::movement::displace::{self, DisplaceWay, Displaces};
use crate::systems::movement::{self, Berths};
use crate::systems::notification::Audience;
use crate::systems::npc;
use crate::systems::player::RequestNeeds;
use crate::systems::player::{self, player_requests};
use crate::systems::reach::{self, Pursuit, PursuitPlan, ReachAct, ReachIntent, ReachTarget};
use crate::systems::requirement;
use crate::systems::stat::{self, Vital};
use crate::systems::status::{Exemption, Traits, aspect, traits};
use crate::systems::{notification, visibility};

#[derive(JsonSchema, Message, Serialize, Deserialize, MapEntities, Clone, Debug, PartialEq)]
pub struct UseSkillRequest {
    pub skill: SkillId,
    #[entities]
    pub aim: CastAim,
}

/// What a cast is aimed at: an actor for the single kinds, a point for the area kinds, nothing for
/// a skill on yourself.
#[derive(JsonSchema, Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq)]
pub enum CastAim {
    Actor(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    /// A place on a storey: the ground's, or a floor over it.
    Point(StoreyPos),
    None,
}

/// On an actor readying a skill that has a cast time: which, and when the cast began and
/// completes by the server's clock.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Casting {
    pub skill: SkillId,
    pub since: UnixMillis,
    pub until: UnixMillis,
}

/// On a caster, the vfx its cast shows for as long as it lasts.
#[derive(Component, Clone, Copy)]
struct CastVfx(Entity);

/// How a cast is set out on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastWay {
    /// Once, by a caster who knows the skill.
    Once,
    /// Again and again until the target falls or the caster turns away, as a basic attack lands.
    Repeated,
    /// Once, lent by a script to a caster who need not know the skill, at its first rank.
    Lent,
}

/// A script casts a skill as a player would: aimed, checked, walked into range and performed.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("skill"))]
pub struct UseSkill {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub skill: SkillId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("examples" = [{"type": "subject"}]))]
    pub at: Option<Expr>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
    /// Taken when the skill can't be cast, without telling anyone why.
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub refused: Arrow,
    /// Lends the skill for this one cast, so a caster who doesn't know it may cast it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub lent: bool,
}

pub fn request(world: &mut World) {
    player_requests::<UseSkillRequest>(world, RequestNeeds::Command, |world, caster, request| {
        if let CastAim::Actor(target) = request.aim
            && !visibility::in_sight(world, caster, target)
        {
            return Err(messages::of(world.resource::<Content>())
                .skill
                .cant_see()
                .into());
        }
        if !mount::left_by(world, caster, request.skill) {
            let content = world.resource::<Content>().clone();
            let attempt = super::attempt(world, caster, request.skill, &content);
            mount::seat::act(world, caster, attempt)?;
        }
        use_amid_attack(world, caster, request.skill, request.aim)
    });
}

/// A player's skill used in the middle of a basic attack cuts its swing short and is used at
/// once, and the attack goes on after it.
fn use_amid_attack(
    world: &mut World,
    caster: Entity,
    skill: SkillId,
    aim: CastAim,
) -> Result<(), LineText> {
    let swinging = reach::current(world, caster).is_some_and(|intent| {
        matches!(
            intent.act,
            ReachAct::Cast {
                way: CastWay::Repeated,
                ..
            }
        )
    });
    let resumes = reach::attack_to_resume(world, caster);
    cast(world, caster, skill, aim, CastWay::Once)?;
    let set_on = reach::current(world, caster).and_then(|intent| intent.cast()) == Some(skill);
    if set_on {
        if swinging {
            playing::cut_short(world, caster);
        }
        reach::resume_after(world, caster, resumes);
    }
    Ok(())
}

/// Sets out to use a skill: refused at once when the caster does not know it and it isn't lent,
/// it is cooling down, its requirements or cost are not met, or the aim does not fit its kind.
pub fn cast(
    world: &mut World,
    caster: Entity,
    skill: SkillId,
    aim: CastAim,
    way: CastWay,
) -> Result<(), LineText> {
    let refusal = match way {
        CastWay::Lent => super::passive(world, skill),
        CastWay::Once | CastWay::Repeated => super::unusable(world, caster, skill),
    };
    if let Some(refusal) = refusal {
        return Err(refusal);
    }
    let content = world.resource::<Content>().clone();
    if let Some(mount) = mount::called_by(world, skill) {
        // The skill of the mount its caster rides is how they leave it, which is no cast:
        // nothing is spent, and no cooldown starts.
        if mount::rides_on(world, caster, mount) {
            let spot = match aim {
                CastAim::Point(spot) => Some(spot.pos),
                CastAim::Actor(_) | CastAim::None => None,
            };
            return mount::step_off(world, caster, spot);
        }
        // A mount called at a spot is refused for the spot, where the spot is weighed.
        if skill.targeting(&content) != Targeting::Spot
            && let Some(refusal) = mount::uncallable(world, caster, mount, aim)
        {
            return Err(refusal);
        }
    }
    ready(world, caster, skill, world.resource::<WallClock>().now)?;
    let targeting = skill.targeting(&content);
    let target = match (targeting, aim) {
        (Targeting::Caster, _) => ReachTarget::Actor(caster),
        (Targeting::Single { .. }, CastAim::Actor(target)) => {
            if exempt(world, caster, target) {
                return Err(messages::of(&content).control.untargetable().into());
            }
            if !fits(world, caster, target, targeting) {
                return Err(said(&content, SkillMessages::cant_target, skill));
            }
            ReachTarget::Actor(target)
        }
        (Targeting::Single { .. }, _) => {
            return Err(said(&content, SkillMessages::needs_target, skill));
        }
        (Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }, CastAim::Point(point)) => {
            ReachTarget::Point(point)
        }
        // An area is taken at a point, so an actor aimed at is taken where it stands now.
        (Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }, CastAim::Actor(toward)) => {
            match movement::standing(world, toward) {
                Some(point) => ReachTarget::Point(point),
                None => return Err(said(&content, SkillMessages::needs_point, skill)),
            }
        }
        (Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }, CastAim::None) => {
            return Err(said(&content, SkillMessages::needs_point, skill));
        }
        (Targeting::Spot, CastAim::Point(spot)) => {
            if let Some(refusal) = spot_refused(world, caster, skill, spot) {
                return Err(refusal);
            }
            ReachTarget::Spot(spot)
        }
        (Targeting::Spot, _) => {
            return Err(said(&content, SkillMessages::needs_spot, skill));
        }
    };
    reach::intend(world, caster, target, ReachAct::Cast { skill, way });
    Ok(())
}

/// Whether a skill the actor used still has steps of its script to run.
pub fn in_use(world: &World, caster: Entity) -> bool {
    !world
        .resource::<Instances>()
        .owners_about(SKILL_RUNNER, caster)
        .is_empty()
}

/// Cuts short what every actor whose traits changed is in the middle of using, where a ban it
/// now holds bars the skill. A cast not yet performed is given up and costs nothing. The script
/// of one performed stops where it is: what it has done stands, an action it waits on is cut and
/// takes its `interrupted` output, and no other step of it runs.
pub fn cut_barred(world: &mut World, stirred: &mut QueryState<Entity, Changed<Traits>>) {
    let casters: Vec<Entity> = stirred.iter(world).collect();
    let content = world.resource::<Content>().clone();
    for caster in casters {
        let barring = |world: &World, skill: SkillId| {
            let active = !skill.is_passive(&content);
            let barred = active && !mount::left_by(world, caster, skill);
            barred
                .then(|| super::attempt(world, caster, skill, &content))
                .and_then(|attempt| traits::barring(world, caster, attempt))
        };
        let meant = world.get::<ReachIntent>(caster).and_then(ReachIntent::cast);
        if meant.is_some_and(|skill| barring(world, skill).is_some()) {
            reach::forget(world, caster);
        }
        let owners = world
            .resource::<Instances>()
            .owners_about(SKILL_RUNNER, caster);
        for owner in owners {
            let Owner::Row(_, row) = owner else {
                continue;
            };
            if barring(world, SkillId::new(row)).is_none() {
                continue;
            }
            playing::cut_for(world, caster, owner);
            world
                .resource_mut::<Instances>()
                .cut(owner, caster, playing::INTERRUPTED);
        }
    }
}

/// Ends the cast `caster` is readying, if any: its move is cut and its vfx goes. Nothing was
/// spent on it.
pub fn stop(world: &mut World, caster: Entity) {
    let Ok(mut entity) = world.get_entity_mut(caster) else {
        return;
    };
    let Some(casting) = entity.take::<Casting>() else {
        return;
    };
    if let Some(CastVfx(shown)) = entity.take::<CastVfx>()
        && let Ok(shown) = world.get_entity_mut(shown)
    {
        shown.despawn();
    }
    let content = world.resource::<Content>().clone();
    if let Some(cast) = &casting.skill.get(&content).cast_time {
        playing::cut(world, caster, &Motion::Move(cast.r#move.clone()));
    }
}

/// What `spot` has against `caster` using the skill there, in the game's words: it lies out of
/// the skill's range of them, a skill that takes them there has nowhere to land them toward it,
/// or the mount the skill calls may not be called at it. For the
/// driver of that mount the skill is how they leave it, and the spot is where they would stand.
/// The server weighs a spot by it as the skill is cast, and a client as the spot is aimed at.
pub fn spot_refused(
    world: &World,
    caster: Entity,
    skill: SkillId,
    spot: StoreyPos,
) -> Option<LineText> {
    let mount = mount::called_by(world, skill);
    if mount.is_some_and(|mount| mount::rides_on(world, caster, mount)) {
        return mount::landing(world, caster, Some(spot.pos)).err();
    }
    let range = super::range_of(world, caster, skill, super::rank_of(world, caster, skill));
    let near = movement::position(world, caster)
        .zip(range)
        .is_some_and(|(from, range)| from.distance(spot.pos) <= range);
    if !near {
        return Some(
            messages::of(world.resource::<Content>())
                .skill
                .spot_too_far()
                .into(),
        );
    }
    if displaces(world.resource::<Content>(), skill)
        .is_some_and(|way| displace::landing(world, caster, spot, &way).is_none())
    {
        return Some(
            messages::of(world.resource::<Content>())
                .movement
                .no_room()
                .into(),
        );
    }
    mount.and_then(|mount| mount::uncallable(world, caster, mount, CastAim::Point(spot)))
}

/// The way the skill's script takes its user to the point it is aimed at, when it does.
pub fn displaces(content: &Content, skill: SkillId) -> Option<DisplaceWay> {
    content
        .built::<Scripts>()
        .may_do(OwnerRow::of_row(skill))
        .reaching::<Displaces>()
        .map(|displaces| displaces.0)
        .next()
}

/// Whether a skill may be used at `now`, by the server's wall clock, by someone who knows it: not
/// barred by what its caster holds, not cooling down, its requirements holding, the equipment it
/// asks for worn, its mana held and its cost in the bag.
pub fn ready(
    world: &World,
    caster: Entity,
    skill: SkillId,
    now: UnixMillis,
) -> Result<(), LineText> {
    let content = world.resource::<Content>();
    let def = skill.get(content);
    let attempt = super::attempt(world, caster, skill, content);
    if let Some(refusal) = mount::seat::barred(world, caster, attempt) {
        return Err(refusal);
    }
    if world
        .get::<Cooldowns>(caster)
        .is_some_and(|cooldowns| cooldowns.cooling(skill, now))
    {
        return Err(said(content, SkillMessages::cooling_down, skill));
    }
    if let Some(unmet) = requirement::first_unmet_stated(world, caster, &def.requires) {
        return Err(needs(content, skill, unmet));
    }
    if !category::equips_any(world, caster, &def.wielding) {
        return Err(needs(
            content,
            skill,
            category::wanted(content, &def.wielding),
        ));
    }
    for stack in &def.uses_up {
        let held = world
            .get::<Inventory>(caster)
            .map_or(0, |inventory| inventory.count(stack.item));
        if held < stack.count {
            return Err(needs(content, skill, stack.named()));
        }
    }
    let mana = def.mana_at(super::rank_of(world, caster, skill));
    if stat::current(world, caster, Vital::Mana) < mana {
        return Err(messages::of(content)
            .skill
            .needs_mana(mana, named(skill, content)));
    }
    Ok(())
}

fn named(skill: SkillId, content: &Content) -> LineText {
    Mention::Skill(skill).line(content)
}

fn said(
    content: &Content,
    message: fn(&SkillMessages, LineText) -> LineText,
    skill: SkillId,
) -> LineText {
    message(&messages::of(content).skill, named(skill, content))
}

fn needs(content: &Content, skill: SkillId, need: LineText) -> LineText {
    messages::of(content)
        .skill
        .needs_unmet(need, named(skill, content))
}

/// The one rule for whom a skill of a kind may land on: an actor the caster could reach, not held
/// in an arrival, standing to the caster as the kind wants. A skill that singles its target out
/// lands on nobody else who is exempt from that, and on nobody its caster does not see. One
/// that lands on whoever stands in an area lands on the unseen too.
pub fn fits(world: &World, caster: Entity, target: Entity, targeting: Targeting) -> bool {
    if !reach::meetable(world, caster, target) || player::arriving(world, target) {
        return false;
    }
    let relation = combat::relation(world, caster, target);
    match targeting {
        Targeting::Caster => relation == Relation::Own,
        Targeting::Spot => false,
        Targeting::Single { affects, .. } => {
            relation.regarded_as(affects.into())
                && !exempt(world, caster, target)
                && visibility::sees(world, caster, target)
        }
        Targeting::RangedArea { affects, .. } | Targeting::MeleeArea { affects, .. } => {
            relation.regarded_as(affects.into())
        }
    }
}

/// Whether `target` is someone `caster` cannot single out: another actor, exempt from targeting.
fn exempt(world: &World, caster: Entity, target: Entity) -> bool {
    caster != target && traits::exempting(world, target, Exemption::Targeting).is_some()
}

/// Walks every caster toward what it aims at and performs the skill on arrival, once ready: the
/// cost is taken, the cooldown starts and `used` is raised on the skill's script. A skill with a
/// cast time is readied for that long first, and performed if it may still be used when the time
/// is up. A caster stands
/// through what it plays, since a step would cut its swing short of the hit, and between casts it
/// settles, spreading out from others that crowd its tile. Every caster's step is worked out on every
/// core from the world as the tick found it, then written in the order the casters were found.
#[derive(Default)]
pub struct StepCasts {
    intents: Cached<(Entity, &'static ReachIntent), ()>,
    steps: Vec<(Entity, ReachIntent, CastStep)>,
}

impl Planner for StepCasts {
    fn prepare(&mut self, world: &mut World) {
        self.intents.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let casters = reach::casting(self.intents.query(world).iter());
        self.steps = casters
            .par_iter()
            .with_min_len(par::grain(world, casters.len()))
            .map(|&(caster, intent)| (caster, intent, step_of(world, caster, intent)))
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (caster, intent, step) in self.steps.drain(..) {
            apply(world, caster, intent, step);
        }
    }
}

/// What a caster's tick comes to, worked out from the world as the tick found it.
enum CastStep {
    /// The cast is given up, told to the player who meant it when it was refused.
    Forget { refused: Option<LineText> },
    /// Playing a cast.
    Wait,
    /// Making its way into reach of what it aims at, or keeping there, and what it does once
    /// there.
    Pursue { pursuit: PursuitPlan, then: InReach },
    /// What a caster who uses the skill where they stand does, never walking.
    Stand(InReach),
}

/// What a caster does once in reach of what it aims at.
enum InReach {
    /// Not there yet.
    Approaching,
    /// Waiting on the delay before the next cast.
    Waiting,
    Settle(Berths),
    /// Beginning the skill's cast time.
    Begin {
        skill: SkillId,
        rank: Rank,
    },
    Perform {
        skill: SkillId,
        rank: Rank,
    },
    Forget {
        refused: Option<LineText>,
    },
}

fn step_of(world: &World, caster: Entity, intent: ReachIntent) -> CastStep {
    let (ReachAct::Cast { skill, way }, target) = (intent.act, intent.target) else {
        return CastStep::Wait;
    };
    let rank = match way {
        CastWay::Lent => super::rank_of(world, caster, skill).max(Rank::FIRST),
        CastWay::Once | CastWay::Repeated => super::rank_of(world, caster, skill),
    };
    if stat::is_dead(world, caster) || rank == Rank::NONE {
        return CastStep::Forget { refused: None };
    }
    if let ReachTarget::Actor(target) = target
        && reach::meetable(world, caster, target)
        && !visibility::sees(world, caster, target)
    {
        let lost = messages::of(world.resource::<Content>())
            .movement
            .target_lost();
        let refused = world.get::<player::PlayedBy>(caster).map(|_| lost.into());
        return CastStep::Forget { refused };
    }
    if let Some(casting) = world.get::<Casting>(caster) {
        let then = usable(world, caster, target, skill, rank);
        let readying = matches!(then, InReach::Perform { .. })
            && world.resource::<WallClock>().now < casting.until;
        return if readying {
            CastStep::Wait
        } else {
            CastStep::Stand(then)
        };
    }
    if playing::playing(world, caster) {
        return CastStep::Wait;
    }
    let Some(range) = super::range_of(world, caster, skill, rank) else {
        return CastStep::Stand(in_reach(world, caster, target, skill, rank, None));
    };
    let pursuit = PursuitPlan::of(world, caster, range);
    let then = if pursuit.arrived() {
        in_reach(world, caster, target, skill, rank, Some(range))
    } else {
        InReach::Approaching
    };
    CastStep::Pursue { pursuit, then }
}

fn in_reach(
    world: &World,
    caster: Entity,
    target: ReachTarget,
    skill: SkillId,
    rank: Rank,
    range: Option<Meters>,
) -> InReach {
    if !playing::ready(world, caster) {
        return match range.and_then(|range| reach::settling(world, caster, range)) {
            Some(berths) => InReach::Settle(berths),
            None => InReach::Waiting,
        };
    }
    match usable(world, caster, target, skill, rank) {
        InReach::Perform { skill, rank } if timed(world, skill) => InReach::Begin { skill, rank },
        then => then,
    }
}

fn timed(world: &World, skill: SkillId) -> bool {
    skill.get(world.resource::<Content>()).cast_time.is_some()
}

/// Performs the skill where it may be used on what it is aimed at right now, and gives it up
/// where it may not.
fn usable(
    world: &World,
    caster: Entity,
    target: ReachTarget,
    skill: SkillId,
    rank: Rank,
) -> InReach {
    let targeting = skill.targeting(world.resource::<Content>());
    if let ReachTarget::Actor(target) = target
        && !fits(world, caster, target, targeting)
    {
        return InReach::Forget { refused: None };
    }
    if let Err(reason) = ready(world, caster, skill, world.resource::<WallClock>().now) {
        let refused = world.get::<player::PlayedBy>(caster).map(|_| reason);
        return InReach::Forget { refused };
    }
    InReach::Perform { skill, rank }
}

fn apply(world: &mut World, caster: Entity, intent: ReachIntent, step: CastStep) {
    let then = match step {
        CastStep::Forget { refused } => return give_up(world, caster, refused),
        CastStep::Wait => return,
        CastStep::Pursue { pursuit, then } => {
            let sought = !matches!(pursuit, PursuitPlan::Lost);
            if pursuit.apply(world, caster) == Pursuit::Lost {
                let beyond = intent.target.actor().filter(|_| sought);
                return out_of_reach(world, caster, beyond);
            }
            then
        }
        CastStep::Stand(then) => {
            if matches!(then, InReach::Perform { .. } | InReach::Begin { .. }) {
                movement::halt(world, caster);
            }
            then
        }
    };
    match then {
        InReach::Approaching | InReach::Waiting => {}
        InReach::Settle(berths) => berths.settle(world, caster),
        InReach::Forget { refused } => give_up(world, caster, refused),
        InReach::Begin { skill, rank } => begin(world, caster, skill, rank, intent.target),
        InReach::Perform { skill, rank } => {
            perform(world, caster, skill, rank, intent.target);
            if let ReachAct::Cast {
                way: CastWay::Once | CastWay::Lent,
                ..
            } = intent.act
            {
                match intent.resumes {
                    Some(attack) => reach::intend(
                        world,
                        caster,
                        ReachTarget::Actor(attack.target),
                        ReachAct::Cast {
                            skill: attack.skill,
                            way: CastWay::Repeated,
                        },
                    ),
                    None => reach::drop_intent(world, caster),
                }
            }
        }
    }
}

fn give_up(world: &mut World, caster: Entity, refused: Option<LineText>) {
    if let Some(reason) = refused {
        notification::error(world, caster, reason);
    }
    reach::forget(world, caster);
}

/// Gives up a cast nothing leads into reach of. When it is `beyond` an actor still there to be
/// struck, with no spot to strike them from that a way leads to, a player is told where
/// something built stands in the line between the two, and an npc may give up the fight.
fn out_of_reach(world: &mut World, caster: Entity, beyond: Option<Entity>) {
    let shut_off = beyond.is_some_and(|target| !reach::clear(world, caster, target))
        && world.get::<player::PlayedBy>(caster).is_some();
    let refused = shut_off.then(|| {
        messages::of(world.resource::<Content>())
            .skill
            .cant_see()
            .into()
    });
    give_up(world, caster, refused);
    if let Some(target) = beyond {
        npc::body::unanswered(world, caster, target);
    }
}

/// Begins the cast time of a skill: its caster turns to what it aims at and makes the cast's move,
/// the skill sounds and the cast's vfx shows.
fn begin(world: &mut World, caster: Entity, skill: SkillId, rank: Rank, target: ReachTarget) {
    let content = world.resource::<Content>().clone();
    let def = skill.get(&content);
    let Some(cast) = &def.cast_time else {
        return;
    };
    let now = world.resource::<WallClock>().now;
    let aimed = target.position(world);
    if let Some(toward) = aimed {
        actor::face_toward(world, caster, toward);
    }
    if let Some(sfx) = def.sound {
        notification::play_sound(world, Some(caster), Some(caster), sfx, Audience::Everyone);
    }
    let site = match (
        skill.shape_at(&content, rank),
        movement::position(world, caster),
    ) {
        (Some(shape), Some(from)) => {
            let targeting = skill.targeting(&content);
            VfxSite::Area(targeting.place(shape, from, aimed.unwrap_or(from)))
        }
        _ => VfxSite::Actor(caster),
    };
    let dealt = Delivery {
        on: Some(movement::storey(world, caster)),
        ..Delivery::default()
    };
    let shown = cast
        .effect
        .and_then(|shown| vfx::spawn_lasting(world, &VfxPlay::of(shown), site, dealt));
    let mut entity = world.entity_mut(caster);
    entity.insert(Casting {
        skill,
        since: now,
        until: now.after(cast.seconds),
    });
    if let Some(shown) = shown {
        entity.insert(CastVfx(shown));
    }
    let motion = Motion::Move(cast.r#move.clone());
    if playing::plays(world, caster, &motion) {
        playing::hold(world, caster, motion, now.after(cast.seconds));
    }
}

fn perform(world: &mut World, caster: Entity, skill: SkillId, rank: Rank, target: ReachTarget) {
    stop(world, caster);
    let content = world.resource::<Content>().clone();
    let def = skill.get(&content);
    let now = world.resource::<WallClock>().now;
    if let Some(toward) = target.position(world) {
        actor::face_toward(world, caster, toward);
    }
    let mana = def.mana_at(rank);
    if stat::current(world, caster, Vital::Mana) < mana {
        return;
    }
    if !def.uses_up.is_empty()
        && let Some(mut inventory) = world.get_mut::<Inventory>(caster)
        && inventory.exchange(&content, &def.uses_up, &[]).is_err()
    {
        return;
    }
    stat::drain(world, caster, Vital::Mana, mana);
    let cooldown = def.cooldown_at(rank);
    if cooldown.0 > 0.0 {
        let ready_at = now.after(cooldown);
        if let Some(mut cooldowns) = world.get_mut::<Cooldowns>(caster) {
            cooldowns.0.insert(skill, ready_at);
        }
    }
    world
        .entity_mut(caster)
        .insert(playing::LastAction { at: now });
    if let Some(sfx) = def.sound.filter(|_| def.cast_time.is_none()) {
        notification::play_sound(world, Some(caster), Some(caster), sfx, Audience::Everyone);
    }
    let concealed = traits::conceals(world, caster);
    visibility::reveal(world, caster);
    let rank = i64::from(rank.0);
    world.resource_mut::<Instances>().raise(
        Owner::Row(SKILL_RUNNER, skill.raw()),
        EventKind::of::<Used>(),
        Some(caster),
        item::used_payload(target.actor(), target.point(), rank, concealed),
        |_| true,
    );
    let types = def.types.clone();
    aspect::raise(world, caster, Vec::new(), move |cast: &aspect::Cast| {
        cast.skills.holds(&types)
    });
}

impl EffectDef for UseSkill {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next, REFUSED => refused);
    fn fails(&self) -> &'static [&'static str] {
        &[REFUSED]
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim(cx, &self.who)?;
        let skill = self.skill;
        let way = if self.lent {
            CastWay::Lent
        } else {
            CastWay::Once
        };
        let at: Option<Eval> = match &self.at {
            Some(at) => {
                let (eval, ty) = cx.typed(at)?;
                if !matches!(ty, ValueType::Actor | ValueType::Point) {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("at is {}, expected an actor or a point", ty.name()),
                    ));
                }
                Some(eval)
            }
            None => None,
        };
        Ok(Box::new(move |world, _, cx| {
            let Some(caster) = effects::aimed(world, cx, &who) else {
                return EffectStep::Output(REFUSED);
            };
            let aim = match &at {
                None => CastAim::None,
                Some(eval) => match eval(world, cx) {
                    Value::Actor(Some(actor)) => CastAim::Actor(actor),
                    Value::Point(Some(point)) => CastAim::Point(point),
                    _ => CastAim::None,
                },
            };
            match cast(world, caster, skill, aim, way) {
                Ok(()) => EffectStep::Output(NEXT),
                Err(_) => EffectStep::Output(REFUSED),
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Casts(self.skill))]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.effect::<UseSkill>("use_skill");
}
