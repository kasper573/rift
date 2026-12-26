use crate::core::script::Reach;
use crate::core::script::Vocabulary;
use crate::systems::equipment::category;
use crate::systems::item;
use crate::systems::item::Used;
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::skill::UsesSkill;
use bevy_ecs::entity::MapEntities;
use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Cooldowns, Rank, SkillId, SkillMessages, Targeting};
use crate::core::content::Content;
use crate::core::content::serial;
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
    pub aim: SkillAim,
}

/// What a skill is aimed at: an actor for the single kinds, a point for the area kinds, nothing for
/// a skill on yourself.
#[derive(JsonSchema, Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq)]
pub enum SkillAim {
    Actor(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    /// A place on a storey: the ground's, or a floor over it.
    Point(StoreyPos),
    None,
}

/// On an actor readying a skill that has a use time: which, and when readying it began and
/// completes by the server's clock.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ReadyingSkill {
    pub skill: SkillId,
    pub since: UnixMillis,
    pub until: UnixMillis,
}

/// On a user, the vfx shown for as long as it is readying a skill.
#[derive(Component, Clone, Copy)]
struct ReadyingVfx(Entity);

/// How a skill's use is set out on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillUseWay {
    /// Once, by a user who knows the skill.
    Once,
    /// Again and again until the target falls or the user turns away, as a basic attack lands.
    Repeated,
    /// Once, lent by a script to a user who need not know the skill, at its first rank.
    Lent,
}

/// A script uses a skill as a player would: aimed, checked, walked into range and performed.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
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
    /// Taken when the skill can't be used, without telling anyone why.
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub refused: Arrow,
    /// Lends the skill for this one use, so a user who doesn't know it may use it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub lent: bool,
}

pub fn request(world: &mut World) {
    player_requests::<UseSkillRequest>(world, RequestNeeds::Command, |world, user, request| {
        if let SkillAim::Actor(target) = request.aim
            && !visibility::in_sight(world, user, target)
        {
            return Err(messages::of(world.resource::<Content>())
                .skill
                .cant_see()
                .into());
        }
        if !mount::left_by(world, user, request.skill) {
            let content = world.resource::<Content>().clone();
            let attempt = super::attempt(world, user, request.skill, &content);
            mount::seat::act(world, user, attempt)?;
        }
        use_amid_attack(world, user, request.skill, request.aim)
    });
}

/// A player's skill used in the middle of a basic attack cuts its swing short and is used at
/// once, and the attack goes on after it.
fn use_amid_attack(
    world: &mut World,
    user: Entity,
    skill: SkillId,
    aim: SkillAim,
) -> Result<(), LineText> {
    let swinging = reach::current(world, user).is_some_and(|intent| {
        matches!(
            intent.act,
            ReachAct::UseSkill {
                way: SkillUseWay::Repeated,
                ..
            }
        )
    });
    let resumes = reach::attack_to_resume(world, user);
    use_skill(world, user, skill, aim, SkillUseWay::Once)?;
    let set_on = reach::current(world, user).and_then(|intent| intent.skill()) == Some(skill);
    if set_on {
        if swinging {
            playing::cut_short(world, user);
        }
        reach::resume_after(world, user, resumes);
    }
    Ok(())
}

/// Sets out to use a skill: refused at once when the user does not know it and it isn't lent,
/// it is cooling down, its requirements or cost are not met, or the aim does not fit its kind.
pub fn use_skill(
    world: &mut World,
    user: Entity,
    skill: SkillId,
    aim: SkillAim,
    way: SkillUseWay,
) -> Result<(), LineText> {
    let refusal = match way {
        SkillUseWay::Lent => super::passive(world, skill),
        SkillUseWay::Once | SkillUseWay::Repeated => super::unusable(world, user, skill),
    };
    if let Some(refusal) = refusal {
        return Err(refusal);
    }
    let content = world.resource::<Content>().clone();
    if let Some(mount) = mount::called_by(world, skill) {
        // The skill of the mount its user rides is how they leave it, which is no use of it:
        // nothing is spent, and no cooldown starts.
        if mount::rides_on(world, user, mount) {
            let spot = match aim {
                SkillAim::Point(spot) => Some(spot.pos),
                SkillAim::Actor(_) | SkillAim::None => None,
            };
            return mount::step_off(world, user, spot);
        }
        // A mount called at a spot is refused for the spot, where the spot is weighed.
        if skill.targeting(&content) != Targeting::Spot
            && let Some(refusal) = mount::uncallable(world, user, mount, aim)
        {
            return Err(refusal);
        }
    }
    ready(world, user, skill, world.resource::<WallClock>().now)?;
    let targeting = skill.targeting(&content);
    let target = match (targeting, aim) {
        (Targeting::User, _) => ReachTarget::Actor(user),
        (Targeting::Single { .. }, SkillAim::Actor(target)) => {
            if exempt(world, user, target) {
                return Err(messages::of(&content).control.untargetable().into());
            }
            if !fits(world, user, target, targeting) {
                return Err(said(&content, SkillMessages::cant_target, skill));
            }
            ReachTarget::Actor(target)
        }
        (Targeting::Single { .. }, _) => {
            return Err(said(&content, SkillMessages::needs_target, skill));
        }
        (Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }, SkillAim::Point(point)) => {
            ReachTarget::Point(point)
        }
        // An area is taken at a point, so an actor aimed at is taken where it stands now.
        (Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }, SkillAim::Actor(toward)) => {
            match movement::standing(world, toward) {
                Some(point) => ReachTarget::Point(point),
                None => return Err(said(&content, SkillMessages::needs_point, skill)),
            }
        }
        (Targeting::RangedArea { .. } | Targeting::MeleeArea { .. }, SkillAim::None) => {
            return Err(said(&content, SkillMessages::needs_point, skill));
        }
        (Targeting::Spot, SkillAim::Point(spot)) => {
            if let Some(refusal) = spot_refused(world, user, skill, spot) {
                return Err(refusal);
            }
            ReachTarget::Spot(spot)
        }
        (Targeting::Spot, _) => {
            return Err(said(&content, SkillMessages::needs_spot, skill));
        }
    };
    reach::intend(world, user, target, ReachAct::UseSkill { skill, way });
    Ok(())
}

/// Whether a skill the actor used still has steps of its script to run.
pub fn in_use(world: &World, user: Entity) -> bool {
    !world
        .resource::<Instances>()
        .owners_about(SKILL_RUNNER, user)
        .is_empty()
}

/// Cuts short what every actor whose traits changed is in the middle of using, where a ban it
/// now holds bars the skill. A skill not yet performed is given up and costs nothing. The script
/// of one performed stops where it is: what it has done stands, an action it waits on is cut and
/// takes its `interrupted` output, and no other step of it runs.
pub fn cut_barred(world: &mut World, stirred: &mut QueryState<Entity, Changed<Traits>>) {
    let users: Vec<Entity> = stirred.iter(world).collect();
    let content = world.resource::<Content>().clone();
    for user in users {
        let barring = |world: &World, skill: SkillId| {
            let active = !skill.is_passive(&content);
            let barred = active && !mount::left_by(world, user, skill);
            barred
                .then(|| super::attempt(world, user, skill, &content))
                .and_then(|attempt| traits::barring(world, user, attempt))
        };
        let meant = world.get::<ReachIntent>(user).and_then(ReachIntent::skill);
        if meant.is_some_and(|skill| barring(world, skill).is_some()) {
            reach::forget(world, user);
        }
        let owners = world
            .resource::<Instances>()
            .owners_about(SKILL_RUNNER, user);
        for owner in owners {
            let Owner::Row(_, row) = owner else {
                continue;
            };
            if barring(world, SkillId::new(row)).is_none() {
                continue;
            }
            playing::cut_for(world, user, owner);
            world
                .resource_mut::<Instances>()
                .cut(owner, user, playing::INTERRUPTED);
        }
    }
}

/// Ends the readying of the skill `user` is set on, if any: its move is cut and its vfx goes. Nothing was
/// spent on it.
pub fn stop(world: &mut World, user: Entity) {
    let Ok(mut entity) = world.get_entity_mut(user) else {
        return;
    };
    let Some(readying) = entity.take::<ReadyingSkill>() else {
        return;
    };
    if let Some(ReadyingVfx(shown)) = entity.take::<ReadyingVfx>()
        && let Ok(shown) = world.get_entity_mut(shown)
    {
        shown.despawn();
    }
    let content = world.resource::<Content>().clone();
    if let Some(time) = &readying.skill.get(&content).use_time {
        playing::cut(world, user, &Motion::Move(time.r#move.clone()));
    }
}

/// What `spot` has against `user` using the skill there, in the game's words: it lies out of
/// the skill's range of them, a skill that takes them there has nowhere to land them toward it,
/// or the mount the skill calls may not be called at it. For the
/// driver of that mount the skill is how they leave it, and the spot is where they would stand.
/// The server weighs a spot by it as the skill is used, and a client as the spot is aimed at.
pub fn spot_refused(
    world: &World,
    user: Entity,
    skill: SkillId,
    spot: StoreyPos,
) -> Option<LineText> {
    let mount = mount::called_by(world, skill);
    if mount.is_some_and(|mount| mount::rides_on(world, user, mount)) {
        return mount::landing(world, user, Some(spot.pos)).err();
    }
    let range = super::range_of(world, user, skill, super::rank_of(world, user, skill));
    let near = movement::position(world, user)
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
        .is_some_and(|way| displace::landing(world, user, spot, &way).is_none())
    {
        return Some(
            messages::of(world.resource::<Content>())
                .movement
                .no_room()
                .into(),
        );
    }
    mount.and_then(|mount| mount::uncallable(world, user, mount, SkillAim::Point(spot)))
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
/// barred by what its user holds, not cooling down, its requirements holding, the equipment it
/// asks for worn, its mana held and its cost in the bag.
pub fn ready(world: &World, user: Entity, skill: SkillId, now: UnixMillis) -> Result<(), LineText> {
    let content = world.resource::<Content>();
    let def = skill.get(content);
    let attempt = super::attempt(world, user, skill, content);
    if let Some(refusal) = mount::seat::barred(world, user, attempt) {
        return Err(refusal);
    }
    if world
        .get::<Cooldowns>(user)
        .is_some_and(|cooldowns| cooldowns.cooling(skill, now))
    {
        return Err(said(content, SkillMessages::cooling_down, skill));
    }
    if let Some(unmet) = requirement::first_unmet_stated(world, user, &def.requires) {
        return Err(needs(content, skill, unmet));
    }
    if !category::equips_any(world, user, &def.wielding) {
        return Err(needs(
            content,
            skill,
            category::wanted(content, &def.wielding),
        ));
    }
    for stack in &def.uses_up {
        let held = world
            .get::<Inventory>(user)
            .map_or(0, |inventory| inventory.count(stack.item));
        if held < stack.count {
            return Err(needs(content, skill, stack.named()));
        }
    }
    let mana = def.mana_at(super::rank_of(world, user, skill));
    if stat::current(world, user, Vital::Mana) < mana {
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

/// The one rule for whom a skill of a kind may land on: an actor the user could reach, not held
/// in an arrival, standing to the user as the kind wants. A skill that singles its target out
/// lands on nobody else who is exempt from that, and on nobody its user does not see. One
/// that lands on whoever stands in an area lands on the unseen too.
pub fn fits(world: &World, user: Entity, target: Entity, targeting: Targeting) -> bool {
    if !reach::meetable(world, user, target) || player::arriving(world, target) {
        return false;
    }
    let relation = combat::relation(world, user, target);
    match targeting {
        Targeting::User => relation == Relation::Own,
        Targeting::Spot => false,
        Targeting::Single { affects, .. } => {
            relation.regarded_as(affects.into())
                && !exempt(world, user, target)
                && visibility::sees(world, user, target)
        }
        Targeting::RangedArea { affects, .. } | Targeting::MeleeArea { affects, .. } => {
            relation.regarded_as(affects.into())
        }
    }
}

/// Whether `target` is someone `user` cannot single out: another actor, exempt from targeting.
fn exempt(world: &World, user: Entity, target: Entity) -> bool {
    user != target && traits::exempting(world, target, Exemption::Targeting).is_some()
}

/// Walks every user toward what it aims at and performs the skill on arrival, once ready: the
/// cost is taken, the cooldown starts and `used` is raised on the skill's script. A skill with a
/// use time is readied for that long first, and performed if it may still be used when the time
/// is up. A user stands
/// through what it plays, since a step would cut its swing short of the hit, and between uses it
/// settles, spreading out from others that crowd its tile. Every user's step is worked out on every
/// core from the world as the tick found it, then written in the order the users were found.
#[derive(Default)]
pub struct StepSkillUses {
    intents: Cached<(Entity, &'static ReachIntent), ()>,
    steps: Vec<(Entity, ReachIntent, UseStep)>,
}

impl Planner for StepSkillUses {
    fn prepare(&mut self, world: &mut World) {
        self.intents.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let users = reach::using_skills(self.intents.query(world).iter());
        self.steps = users
            .par_iter()
            .with_min_len(par::grain(world, users.len()))
            .map(|&(user, intent)| (user, intent, step_of(world, user, intent)))
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (user, intent, step) in self.steps.drain(..) {
            apply(world, user, intent, step);
        }
    }
}

/// What a user's tick comes to, worked out from the world as the tick found it.
enum UseStep {
    /// The use is given up, told to the player who meant it when it was refused.
    Forget { refused: Option<LineText> },
    /// Playing a skill.
    Wait,
    /// Making its way into reach of what it aims at, or keeping there, and what it does once
    /// there.
    Pursue { pursuit: PursuitPlan, then: InReach },
    /// What a user who uses the skill where they stand does, never walking.
    Stand(InReach),
}

/// What a user does once in reach of what it aims at.
enum InReach {
    /// Not there yet.
    Approaching,
    /// Waiting on the delay before the next use.
    Waiting,
    Settle(Berths),
    /// Beginning the skill's use time.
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

fn step_of(world: &World, user: Entity, intent: ReachIntent) -> UseStep {
    let (ReachAct::UseSkill { skill, way }, target) = (intent.act, intent.target) else {
        return UseStep::Wait;
    };
    let rank = match way {
        SkillUseWay::Lent => super::rank_of(world, user, skill).max(Rank::FIRST),
        SkillUseWay::Once | SkillUseWay::Repeated => super::rank_of(world, user, skill),
    };
    if stat::is_dead(world, user) || rank == Rank::NONE {
        return UseStep::Forget { refused: None };
    }
    if let ReachTarget::Actor(target) = target
        && reach::meetable(world, user, target)
        && !visibility::sees(world, user, target)
    {
        let lost = messages::of(world.resource::<Content>())
            .movement
            .target_lost();
        let refused = world.get::<player::PlayedBy>(user).map(|_| lost.into());
        return UseStep::Forget { refused };
    }
    if let Some(readying) = world.get::<ReadyingSkill>(user) {
        let then = usable(world, user, target, skill, rank);
        let readying = matches!(then, InReach::Perform { .. })
            && world.resource::<WallClock>().now < readying.until;
        return if readying {
            UseStep::Wait
        } else {
            UseStep::Stand(then)
        };
    }
    if playing::playing(world, user) {
        return UseStep::Wait;
    }
    let Some(range) = super::range_of(world, user, skill, rank) else {
        return UseStep::Stand(in_reach(world, user, target, skill, rank, None));
    };
    let pursuit = PursuitPlan::of(world, user, range);
    let then = if pursuit.arrived() {
        in_reach(world, user, target, skill, rank, Some(range))
    } else {
        InReach::Approaching
    };
    UseStep::Pursue { pursuit, then }
}

fn in_reach(
    world: &World,
    user: Entity,
    target: ReachTarget,
    skill: SkillId,
    rank: Rank,
    range: Option<Meters>,
) -> InReach {
    if !playing::ready(world, user) {
        return match range.and_then(|range| reach::settling(world, user, range)) {
            Some(berths) => InReach::Settle(berths),
            None => InReach::Waiting,
        };
    }
    match usable(world, user, target, skill, rank) {
        InReach::Perform { skill, rank } if timed(world, skill) => InReach::Begin { skill, rank },
        then => then,
    }
}

fn timed(world: &World, skill: SkillId) -> bool {
    skill.get(world.resource::<Content>()).use_time.is_some()
}

/// Performs the skill where it may be used on what it is aimed at right now, and gives it up
/// where it may not.
fn usable(world: &World, user: Entity, target: ReachTarget, skill: SkillId, rank: Rank) -> InReach {
    let targeting = skill.targeting(world.resource::<Content>());
    if let ReachTarget::Actor(target) = target
        && !fits(world, user, target, targeting)
    {
        return InReach::Forget { refused: None };
    }
    if let Err(reason) = ready(world, user, skill, world.resource::<WallClock>().now) {
        let refused = world.get::<player::PlayedBy>(user).map(|_| reason);
        return InReach::Forget { refused };
    }
    InReach::Perform { skill, rank }
}

fn apply(world: &mut World, user: Entity, intent: ReachIntent, step: UseStep) {
    let then = match step {
        UseStep::Forget { refused } => return give_up(world, user, refused),
        UseStep::Wait => return,
        UseStep::Pursue { pursuit, then } => {
            let sought = !matches!(pursuit, PursuitPlan::Lost);
            if pursuit.apply(world, user) == Pursuit::Lost {
                let beyond = intent.target.actor().filter(|_| sought);
                return out_of_reach(world, user, beyond);
            }
            then
        }
        UseStep::Stand(then) => {
            if matches!(then, InReach::Perform { .. } | InReach::Begin { .. }) {
                movement::halt(world, user);
            }
            then
        }
    };
    match then {
        InReach::Approaching | InReach::Waiting => {}
        InReach::Settle(berths) => berths.settle(world, user),
        InReach::Forget { refused } => give_up(world, user, refused),
        InReach::Begin { skill, rank } => begin(world, user, skill, rank, intent.target),
        InReach::Perform { skill, rank } => {
            perform(world, user, skill, rank, intent.target);
            if let ReachAct::UseSkill {
                way: SkillUseWay::Once | SkillUseWay::Lent,
                ..
            } = intent.act
            {
                match intent.resumes {
                    Some(attack) => reach::intend(
                        world,
                        user,
                        ReachTarget::Actor(attack.target),
                        ReachAct::UseSkill {
                            skill: attack.skill,
                            way: SkillUseWay::Repeated,
                        },
                    ),
                    None => reach::drop_intent(world, user),
                }
            }
        }
    }
}

fn give_up(world: &mut World, user: Entity, refused: Option<LineText>) {
    if let Some(reason) = refused {
        notification::error(world, user, reason);
    }
    reach::forget(world, user);
}

/// Gives up a use nothing leads into reach of. When it is `beyond` an actor still there to be
/// struck, with no spot to strike them from that a way leads to, a player is told where
/// something built stands in the line between the two, and an npc may give up the fight.
fn out_of_reach(world: &mut World, user: Entity, beyond: Option<Entity>) {
    let shut_off = beyond.is_some_and(|target| !reach::clear(world, user, target))
        && world.get::<player::PlayedBy>(user).is_some();
    let refused = shut_off.then(|| {
        messages::of(world.resource::<Content>())
            .skill
            .cant_see()
            .into()
    });
    give_up(world, user, refused);
    if let Some(target) = beyond {
        npc::body::unanswered(world, user, target);
    }
}

/// Begins the use time of a skill: its user turns to what it aims at and makes its move,
/// the skill sounds and its vfx shows.
fn begin(world: &mut World, user: Entity, skill: SkillId, rank: Rank, target: ReachTarget) {
    let content = world.resource::<Content>().clone();
    let def = skill.get(&content);
    let Some(time) = &def.use_time else {
        return;
    };
    let now = world.resource::<WallClock>().now;
    let aimed = target.position(world);
    if let Some(toward) = aimed {
        actor::face_toward(world, user, toward);
    }
    if let Some(sfx) = def.sound {
        notification::play_sound(world, Some(user), Some(user), sfx, Audience::Everyone);
    }
    let site = match (
        skill.shape_at(&content, rank),
        movement::position(world, user),
    ) {
        (Some(shape), Some(from)) => {
            let targeting = skill.targeting(&content);
            VfxSite::Area(targeting.place(shape, from, aimed.unwrap_or(from)))
        }
        _ => VfxSite::Actor(user),
    };
    let dealt = Delivery {
        on: Some(movement::storey(world, user)),
        ..Delivery::default()
    };
    let shown = time
        .effect
        .and_then(|shown| vfx::spawn_lasting(world, &VfxPlay::of(shown), site, dealt));
    let mut entity = world.entity_mut(user);
    entity.insert(ReadyingSkill {
        skill,
        since: now,
        until: now.after(time.seconds),
    });
    if let Some(shown) = shown {
        entity.insert(ReadyingVfx(shown));
    }
    let motion = Motion::Move(time.r#move.clone());
    if playing::plays(world, user, &motion) {
        playing::hold(world, user, motion, now.after(time.seconds));
    }
}

fn perform(world: &mut World, user: Entity, skill: SkillId, rank: Rank, target: ReachTarget) {
    stop(world, user);
    let content = world.resource::<Content>().clone();
    let def = skill.get(&content);
    let now = world.resource::<WallClock>().now;
    if let Some(toward) = target.position(world) {
        actor::face_toward(world, user, toward);
    }
    let mana = def.mana_at(rank);
    if stat::current(world, user, Vital::Mana) < mana {
        return;
    }
    if !def.uses_up.is_empty()
        && let Some(mut inventory) = world.get_mut::<Inventory>(user)
        && inventory.exchange(&content, &def.uses_up, &[]).is_err()
    {
        return;
    }
    stat::drain(world, user, Vital::Mana, mana);
    let cooldown = def.cooldown_at(rank);
    if cooldown.0 > 0.0 {
        let ready_at = now.after(cooldown);
        if let Some(mut cooldowns) = world.get_mut::<Cooldowns>(user) {
            cooldowns.0.insert(skill, ready_at);
        }
    }
    world
        .entity_mut(user)
        .insert(playing::LastAction { at: now });
    if let Some(sfx) = def.sound.filter(|_| def.use_time.is_none()) {
        notification::play_sound(world, Some(user), Some(user), sfx, Audience::Everyone);
    }
    let concealed = traits::conceals(world, user);
    visibility::reveal(world, user);
    let rank = i64::from(rank.0);
    world.resource_mut::<Instances>().raise(
        Owner::Row(SKILL_RUNNER, skill.raw()),
        EventKind::of::<Used>(),
        Some(user),
        item::used_payload(target.actor(), target.point(), rank, concealed),
        |_| true,
    );
    let types = def.types.clone();
    aspect::raise(world, user, Vec::new(), move |used: &aspect::SkillUsed| {
        used.skills.holds(&types)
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
            SkillUseWay::Lent
        } else {
            SkillUseWay::Once
        };
        let at: Option<Eval> = match &self.at {
            Some(at) => {
                let (eval, ty) = cx.typed(at)?;
                if !matches!(ty, ValueType::Actor | ValueType::Point) {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("one character or a point, not {}", ty.said()),
                    ));
                }
                Some(eval)
            }
            None => None,
        };
        Ok(Box::new(move |world, _, cx| {
            let Some(user) = effects::aimed(world, cx, &who) else {
                return EffectStep::Output(REFUSED);
            };
            let aim = match &at {
                None => SkillAim::None,
                Some(eval) => match eval(world, cx) {
                    Value::Actor(Some(actor)) => SkillAim::Actor(actor),
                    Value::Point(Some(point)) => SkillAim::Point(point),
                    _ => SkillAim::None,
                },
            };
            match use_skill(world, user, skill, aim, way) {
                Ok(()) => EffectStep::Output(NEXT),
                Err(_) => EffectStep::Output(REFUSED),
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(UsesSkill(self.skill))]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.effect::<UseSkill>("use_skill");
}
