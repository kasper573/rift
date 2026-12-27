use bevy_ecs::entity::MapEntities;
use bevy_ecs::prelude::*;
use serde::{Deserialize, Serialize};

use crate::core::math::Pos;
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters};
use crate::systems::area::sky::SkyOver;
use crate::systems::area::transition::Crossing;
use crate::systems::area::{self, AreaReads, ReachEnd};
use crate::systems::interact::Interactive;
use crate::systems::movement::displace::Displacement;
use crate::systems::movement::{self, Aim, Approach, ApproachPlan, Berths};
use crate::systems::skill::SkillId;
use crate::systems::skill::using::{self, SkillUseWay};
use crate::systems::status::{AspectSource, Attempt, traits};
use crate::systems::{stat, visibility};

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ReachIntent {
    pub target: ReachTarget,
    pub act: ReachAct,
    /// The basic attack a skill was used in the middle of, taken up again once the skill is.
    pub resumes: Option<ResumedAttack>,
}

/// A basic attack set aside for a skill: the skill it swings, and whom at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResumedAttack {
    pub skill: SkillId,
    pub target: Entity,
}

/// The actor a character is using a skill on, replicated so its client knows whom a single-target
/// skill goes on without another click.
#[derive(Component, Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq)]
pub struct Engaged(#[entities] pub Entity);

pub fn register(app: &mut bevy_app::App) {
    use bevy_replication::AppReplicationExt;
    app.replicate::<Engaged>();
}

/// Keeps every character's `Engaged` in step with the actor the skill it is set on aims at.
pub fn mirror_engaged(
    world: &mut World,
    intents: &mut Intents,
    engaged: &mut QueryState<(Entity, &Engaged)>,
) {
    let aims_at = |intent: &ReachIntent| intent.skill().and_then(|_| intent.target.actor());
    let idle: Vec<Entity> = engaged
        .iter(world)
        .filter(|(actor, _)| {
            let intent = world.get::<ReachIntent>(*actor);
            intent.and_then(aims_at).is_none()
        })
        .map(|(actor, _)| actor)
        .collect();
    let anew: Vec<(Entity, Engaged)> = intents
        .iter(world)
        .filter_map(|(actor, intent)| Some((actor, Engaged(aims_at(intent)?))))
        .filter(|(actor, aimed)| world.get::<Engaged>(*actor) != Some(aimed))
        .collect();
    for actor in idle {
        world.entity_mut(actor).remove::<Engaged>();
    }
    for (actor, aimed) in anew {
        world.entity_mut(actor).insert(aimed);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReachTarget {
    Actor(Entity),
    /// A point of the ground or a floor, reached along a clear line.
    Point(StoreyPos),
    /// A spot of the ground or a floor come near, whatever stands between: what is done at it
    /// weighs that.
    Spot(StoreyPos),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReachAct {
    UseSkill { skill: SkillId, way: SkillUseWay },
    Pickup,
    Interact,
    Gather,
    Trade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pursuit {
    Arrived,
    Approaching,
    Lost,
}

/// What keeps a window open for a player: `to` still standing where they see it, and the player
/// within `range` of `from`, a storey's height counted, with a clear line to `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tether {
    pub to: Entity,
    pub from: StoreyPos,
    pub range: Meters,
}

impl Tether {
    /// What ties `player` to `opener`, the thing in the world that opened a window for them, and
    /// how far from it they may stand. A window opened by nothing, or by the player themselves,
    /// ties them to nothing.
    pub fn opened_by(world: &World, player: Entity, opener: Option<Entity>) -> Option<Tether> {
        let to = opener.filter(|opener| *opener != player)?;
        Tether::around(world, player, to, world.get::<Interactive>(to)?.reach)
    }

    /// What ties `player` to `to` for as long as they stay within `range` of where they stand now,
    /// so a player who walked up to the edge of a reach isn't let go by the next small step.
    pub fn around(world: &World, player: Entity, to: Entity, range: Meters) -> Option<Tether> {
        Some(Tether {
            to,
            from: movement::standing(world, player)?,
            range,
        })
    }

    /// What ties `player` to `to` while they stand within `range` of each other, wherever that is.
    pub fn beside(world: &World, to: Entity, range: Meters) -> Option<Tether> {
        Some(Tether {
            to,
            from: movement::standing(world, to)?,
            range,
        })
    }
}

/// Where the line of reach to or from `actor` ends: where it stands, at the top of its body.
pub fn end(world: &World, actor: Entity) -> Option<ReachEnd> {
    Some(ReachEnd {
        at: movement::standing(world, actor)?,
        over: movement::top_of(world, actor),
    })
}

/// How far apart two actors of one area stand, a storey's height counted.
pub fn apart(world: &World, one: Entity, other: Entity) -> Option<Meters> {
    let (from, to) = (
        movement::standing(world, one)?,
        movement::standing(world, other)?,
    );
    Some(AreaReads::in_world(world, area::of(world, one)?).apart(from, to))
}

/// Whether the line between two actors of one area is clear of everything built: no wall, no
/// floor and no roof stands in it.
pub fn clear(world: &World, one: Entity, other: Entity) -> bool {
    match (end(world, one), end(world, other), area::of(world, one)) {
        (Some(from), Some(to), Some(area)) => {
            AreaReads::in_world(world, area).sees(from, to, SkyOver::of(world))
        }
        _ => false,
    }
}

/// Why a player can no longer keep a window open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lapse {
    Fell,
    Crossing,
    /// What they hold bars interacting: the seat of a mount, or a status.
    Barred(AspectSource),
    OutOfReach,
}

impl ReachTarget {
    pub fn actor(self) -> Option<Entity> {
        match self {
            ReachTarget::Actor(actor) => Some(actor),
            ReachTarget::Point(_) | ReachTarget::Spot(_) => None,
        }
    }

    pub fn point(self) -> Option<StoreyPos> {
        match self {
            ReachTarget::Point(point) | ReachTarget::Spot(point) => Some(point),
            ReachTarget::Actor(_) => None,
        }
    }

    pub fn position(self, world: &World) -> Option<Pos<Meters>> {
        match self {
            ReachTarget::Actor(actor) => movement::position(world, actor),
            ReachTarget::Point(point) | ReachTarget::Spot(point) => Some(point.pos),
        }
    }
}

impl ReachIntent {
    pub fn skill(&self) -> Option<SkillId> {
        match self.act {
            ReachAct::UseSkill { skill, .. } => Some(skill),
            ReachAct::Pickup | ReachAct::Interact | ReachAct::Gather | ReachAct::Trade => None,
        }
    }
}

/// Why `player` can no longer keep a window open, if they can't: they fell, are crossing to
/// another area, hold a ban on interacting, or, when the window has a `tether`, are out of
/// reach of what it ties them to. This is the one rule that closes every window.
pub fn lapse(world: &World, player: Entity, tether: Option<&Tether>) -> Option<Lapse> {
    if stat::is_dead(world, player) {
        return Some(Lapse::Fell);
    }
    if world.get::<Crossing>(player).is_some() {
        return Some(Lapse::Crossing);
    }
    if let Some(by) = traits::barring(world, player, Attempt::Interact) {
        return Some(Lapse::Barred(by));
    }
    let tether = tether?;
    let near = || {
        let (at, area) = (movement::standing(world, player)?, area::of(world, player)?);
        Some(AreaReads::in_world(world, area).apart(at, tether.from) <= tether.range)
    };
    let within = stat::stands(world, tether.to)
        && area::same_area(world, player, tether.to)
        && visibility::coexist(world, player, tether.to)
        && near().unwrap_or(false)
        && clear(world, player, tether.to);
    (!within).then_some(Lapse::OutOfReach)
}

/// Sets an actor out for something. A skill it was readying for anything else is given up; one
/// for this very thing goes on.
pub fn intend(world: &mut World, actor: Entity, target: ReachTarget, act: ReachAct) {
    movement::halt(world, actor);
    let same = world
        .get::<ReachIntent>(actor)
        .is_some_and(|now| now.target == target && now.act == act);
    if !same {
        using::stop(world, actor);
        world.entity_mut(actor).insert(ReachIntent {
            target,
            act,
            resumes: None,
        });
    }
}

/// The basic attack the actor would take up again after a skill used now: the one it is in the
/// middle of, or the one the skill it is set on already sets aside.
pub fn attack_to_resume(world: &World, actor: Entity) -> Option<ResumedAttack> {
    let intent = current(world, actor)?;
    match (intent.act, intent.target) {
        (
            ReachAct::UseSkill {
                skill,
                way: SkillUseWay::Repeated,
            },
            ReachTarget::Actor(target),
        ) => Some(ResumedAttack { skill, target }),
        _ => intent.resumes,
    }
}

/// Has the skill the actor is set on take `attack` up once it is used.
pub fn resume_after(world: &mut World, actor: Entity, attack: Option<ResumedAttack>) {
    if let Some(mut intent) = world.get_mut::<ReachIntent>(actor)
        && matches!(
            intent.act,
            ReachAct::UseSkill {
                way: SkillUseWay::Once,
                ..
            }
        )
    {
        intent.resumes = attack;
    }
}

/// Lets a basic attack on `target` wait for the skill the actor is set on, when that skill goes
/// for `target` too or already sets an attack on it aside: the skill comes first, and the attack
/// follows it. Whether it waits.
pub fn attack_after_skill(world: &mut World, actor: Entity, attack: ResumedAttack) -> bool {
    let Some(intent) = current(world, actor) else {
        return false;
    };
    let using = matches!(
        intent.act,
        ReachAct::UseSkill {
            way: SkillUseWay::Once,
            ..
        }
    );
    let toward = intent.target == ReachTarget::Actor(attack.target)
        || intent
            .resumes
            .is_some_and(|resumed| resumed.target == attack.target);
    if !(using && toward) {
        return false;
    }
    resume_after(world, actor, Some(attack));
    true
}

pub type Intents = QueryState<(Entity, &'static ReachIntent)>;

/// Every actor reaching for another actor with exactly this act.
pub fn intending(world: &World, intents: &mut Intents, act: ReachAct) -> Vec<(Entity, Entity)> {
    intents
        .iter(world)
        .filter(|(_, intent)| intent.act == act)
        .filter_map(|(actor, intent)| Some((actor, intent.target.actor()?)))
        .collect()
}

pub fn using_skills<'a>(
    intents: impl Iterator<Item = (Entity, &'a ReachIntent)>,
) -> Vec<(Entity, ReachIntent)> {
    intents
        .filter(|(_, intent)| intent.skill().is_some())
        .map(|(actor, intent)| (actor, *intent))
        .collect()
}

pub fn current(world: &World, actor: Entity) -> Option<ReachIntent> {
    world.get::<ReachIntent>(actor).copied()
}

/// The actor a skill is aimed at, while the actor is using one on them.
pub fn attacking(world: &World, actor: Entity) -> Option<Entity> {
    current(world, actor)
        .filter(|intent| intent.skill().is_some())
        .and_then(|intent| intent.target.actor())
}

/// Walks the actor into reach of what it intends to act on, by way of [`movement::approach`], and
/// tells whether it's there. An actor setting out for one coming for it meets it between them,
/// each covering the share of the gap its pace allows, whether or not the other has set out
/// already, rather than both heading for where the other stands; one that can't take a step
/// covers none of it.
pub fn pursue(world: &mut World, actor: Entity, range: Meters) -> Pursuit {
    PursuitPlan::of(world, actor, range).apply(world, actor)
}

/// What a [`pursue`] comes to, worked out from the world as it stood, so many can be planned on
/// every core and written in order.
pub enum PursuitPlan {
    Lost,
    /// Setting out to meet an actor coming for this one.
    Meeting {
        target: Entity,
        at: Pos<Meters>,
        /// Whether the other had set out already when the meeting was planned.
        set_out: bool,
    },
    Approaching(ApproachPlan),
}

impl PursuitPlan {
    pub fn of(world: &World, actor: Entity, range: Meters) -> PursuitPlan {
        let Some(target) = pursued(world, actor) else {
            return PursuitPlan::Lost;
        };
        if let ReachTarget::Actor(target) = target
            && let Some(at) = meeting_point(world, actor, target, range)
        {
            return PursuitPlan::Meeting {
                target,
                at,
                set_out: movement::moving(world, target),
            };
        }
        PursuitPlan::Approaching(ApproachPlan::of(
            world,
            actor,
            aim(world, actor, target),
            range,
        ))
    }

    pub fn arrived(&self) -> bool {
        match self {
            PursuitPlan::Approaching(approach) => approach.arrived(),
            PursuitPlan::Lost | PursuitPlan::Meeting { .. } => false,
        }
    }

    /// A meeting planned while neither actor had set out is kept only while that still holds: the
    /// other may have set out for the same meeting meanwhile, and is then approached where it is
    /// going instead, from the next plan on.
    pub fn apply(self, world: &mut World, actor: Entity) -> Pursuit {
        match self {
            PursuitPlan::Lost => Pursuit::Lost,
            PursuitPlan::Meeting {
                target,
                at,
                set_out,
            } => {
                if !movement::moving(world, actor) && (set_out || !movement::moving(world, target))
                {
                    let on = movement::storey(world, actor);
                    movement::goto(world, actor, StoreyPos::new(at, on));
                }
                Pursuit::Approaching
            }
            PursuitPlan::Approaching(approach) => match approach.apply(world, actor) {
                Approach::Arrived => Pursuit::Arrived,
                Approach::Approaching => Pursuit::Approaching,
                Approach::Unreachable => Pursuit::Lost,
            },
        }
    }
}

/// Spreads an actor that has arrived out over the ground in reach, by way of
/// [`movement::settle`], while it waits to act again.
pub fn settle(world: &mut World, actor: Entity, range: Meters) {
    if let Some(berths) = settling(world, actor, range) {
        berths.settle(world, actor);
    }
}

/// The berths an arrived actor may [`settle`] on, when its berth is worth leaving.
pub fn settling(world: &World, actor: Entity, range: Meters) -> Option<Berths> {
    let target = pursued(world, actor)?;
    Berths::for_settling(world, actor, aim(world, actor, target), range)
}

/// Whether an actor can still be reached for: one it could meet, there for it to see.
pub fn pursuable(world: &World, actor: Entity, target: Entity) -> bool {
    meetable(world, actor, target) && visibility::sees(world, actor, target)
}

/// Whether two actors could meet: the target alive, in the same area and sharing a world with
/// the other, whether or not it is there for the other to see.
pub fn meetable(world: &World, actor: Entity, target: Entity) -> bool {
    stat::stands(world, target)
        && area::same_area(world, actor, target)
        && visibility::coexist(world, actor, target)
}

pub fn forget(world: &mut World, actor: Entity) {
    drop_intent(world, actor);
    movement::halt(world, actor);
}

/// Gives up reaching for anything, and with it a skill being readied, leaving the actor's walk
/// as it is.
pub fn drop_intent(world: &mut World, actor: Entity) {
    world.entity_mut(actor).remove::<ReachIntent>();
    using::stop(world, actor);
}

fn pursued(world: &World, actor: Entity) -> Option<ReachTarget> {
    let target = current(world, actor)?.target;
    if stat::is_dead(world, actor) {
        return None;
    }
    match target {
        ReachTarget::Actor(target) => {
            pursuable(world, actor, target).then_some(ReachTarget::Actor(target))
        }
        ReachTarget::Point(_) | ReachTarget::Spot(_) => Some(target),
    }
}

fn aim(world: &World, actor: Entity, target: ReachTarget) -> Aim {
    match target {
        ReachTarget::Point(point) => Aim::Point(point),
        ReachTarget::Spot(spot) => Aim::Spot(spot),
        ReachTarget::Actor(target) if coming_for(world, target, actor) => Aim::Meeting(target),
        ReachTarget::Actor(target) => Aim::Actor(target),
    }
}

fn coming_for(world: &World, actor: Entity, target: Entity) -> bool {
    current(world, actor).is_some_and(|intent| intent.target.actor() == Some(target))
}

/// Where an actor out of reach of one coming for it heads as it sets out: the point on the line
/// between them that each reaches at once, going at the paces they can walk at.
fn meeting_point(
    world: &World,
    actor: Entity,
    target: Entity,
    reach: Meters,
) -> Option<Pos<Meters>> {
    if !coming_for(world, target, actor) || movement::moving(world, actor) {
        return None;
    }
    let (at, there) = (
        movement::standing(world, actor)?,
        movement::standing(world, target)?,
    );
    // Two on different storeys meet where the climbs between them lead, not on the line
    // between them.
    if at.storey != there.storey {
        return None;
    }
    let (at, there) = (at.pos, there.pos);
    if at.distance(there) <= reach {
        return None;
    }
    let pace = walking_pace(world, actor);
    let theirs = walking_pace(world, target);
    if pace + theirs <= 0.0 {
        return None;
    }
    let meeting = at.lerp(there, pace / (pace + theirs));
    let spacing = world.resource::<movement::Bodies>().spacing();
    (meeting.distance(there) > spacing
        && meeting.distance(at) > spacing
        && movement::reachable(world, actor, meeting))
    .then_some(meeting)
}

/// How fast an actor can walk right now: not at all while a move takes it or a ban holds it still.
fn walking_pace(world: &World, actor: Entity) -> f64 {
    let held = world.get::<Displacement>(actor).is_some()
        || traits::barring(world, actor, Attempt::Move).is_some();
    if held {
        0.0
    } else {
        movement::speed_of(world, actor).0.0
    }
}
