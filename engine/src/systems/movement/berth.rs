use std::cmp::Ordering;

use bevy_ecs::prelude::*;

use super::spots::{Bodies, Spots, crowding, spot_of};
use super::{
    MoveTarget, Wayfinder, goto, hop, moving, position, relocate, speed_of, standing, walk_in,
};
use crate::core::content::Content;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, MetersPerSec};
use crate::systems::actor::Hitbox;
use crate::systems::area::sky::SkyOver;
use crate::systems::area::{self, AreaClimb, AreaId, AreaReads, AreaTag, AreaWalk, ReachEnd};

/// What an approach ends beside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aim {
    /// A point of a storey, reached along a clear line.
    Point(StoreyPos),
    /// A spot of a storey come near, whatever stands between: what is done at it weighs that.
    Spot(StoreyPos),
    /// An actor or thing where it stands.
    Actor(Entity),
    /// An actor coming for the approacher, met at the spot it took.
    Meeting(Entity),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approach {
    /// Resting in reach.
    Arrived,
    Approaching,
    Unreachable,
}

impl Aim {
    pub fn actor(self) -> Option<Entity> {
        match self {
            Aim::Point(_) | Aim::Spot(_) => None,
            Aim::Actor(actor) | Aim::Meeting(actor) => Some(actor),
        }
    }

    fn mark(self) -> Mark {
        match self {
            Aim::Point(point) | Aim::Spot(point) => Mark::Point(point),
            Aim::Actor(actor) | Aim::Meeting(actor) => Mark::Actor(actor),
        }
    }

    /// What `entity` aims at as it sees it.
    fn sight(self, world: &World, entity: Entity) -> Option<Sight<'_>> {
        let sight = Sight {
            area: area::of(world, entity).map(|area| AreaReads::in_world(world, area)),
            sky: SkyOver::of(world),
            eye: top_of(world, entity),
            origin: StoreyPos::ground(Pos::origin()),
            over: Meters(0.0),
            actor: None,
            footing: None,
            avoid: Vec::new(),
            walking: false,
            lined: true,
            bodies: *world.resource::<Bodies>(),
        };
        Some(match self {
            Aim::Point(point) => Sight {
                origin: point,
                ..sight
            },
            Aim::Spot(spot) => Sight {
                origin: spot,
                lined: false,
                ..sight
            },
            Aim::Actor(actor) => {
                let footing = standing(world, actor)?;
                Sight {
                    origin: footing,
                    over: top_of(world, actor),
                    actor: Some(actor),
                    footing: Some(footing),
                    avoid: vec![footing],
                    walking: moving(world, actor),
                    ..sight
                }
            }
            Aim::Meeting(actor) => {
                let footing = standing(world, actor)?;
                let origin = spot_of(world, actor).map_or(footing, |spot| spot.stands());
                Sight {
                    origin,
                    over: top_of(world, actor),
                    actor: Some(actor),
                    footing: Some(footing),
                    avoid: vec![origin, footing],
                    ..sight
                }
            }
        })
    }
}

/// How high over what it stands on a line of reach ends at `entity`: the top of its body, or
/// its feet for what has no body.
pub fn top_of(world: &World, entity: Entity) -> Meters {
    world
        .get::<Hitbox>(entity)
        .map_or(Meters(0.0), |hitbox| hitbox.0.height)
}

/// Walks the actor to a berth in `reach` of what it aims at, and tells when it rests there.
///
/// A spot is in reach of what is aimed at when it is near enough, a storey's height counted, and
/// nothing built stands in the line between the two. A berth is sought on the storey the actor
/// stands on first, and where none is in reach there, on the storey of what it aims at, by the
/// climbs that lead to it.
///
/// A berth is the spot in reach whose body would overlap the fewest others, the nearest of those,
/// then the southernmost and westernmost, never one overlapping the actor aimed at while another is
/// in reach; while that actor walks, nearness counts before emptiness. A berth is kept while it stays
/// in reach, so an approach never wavers. An actor walking away is closed on to a body's width inside
/// the reach, and met wherever the approacher gets that near, so it is still in reach once the
/// approacher has stopped. An actor that can't take a step, held fast or never moving at all, waits
/// where it stands for what it aims at to come in reach. An approacher that has come to rest in reach
/// keeps what it aims at in reach a body's radius past the reach, for as long as it stands there, so
/// a small step of either doesn't break off what it does there.
pub fn approach(world: &mut World, entity: Entity, aim: Aim, reach: Meters) -> Approach {
    ApproachPlan::of(world, entity, aim, reach).apply(world, entity)
}

/// What an [`approach`] comes to, worked out from the world as it stood, so many can be planned on
/// every core and written in order: the berths it may choose from are found on the ground, which
/// doesn't change meanwhile, and the one chosen among them by the crowd as it stands when the plan
/// is applied.
pub enum ApproachPlan {
    Unreachable,
    /// Standing in reach of what it aims at: `met` once that is in reach of the actor's body too.
    Resting {
        halt: bool,
        met: bool,
        aim: Aim,
    },
    /// Waiting where it stands or walking on to the berth it has.
    Holding {
        halt: bool,
    },
    /// Choosing a berth to walk to.
    Berthing {
        halt: bool,
        berths: Berths,
        nearest_first: bool,
    },
}

impl ApproachPlan {
    pub fn of(world: &World, entity: Entity, aim: Aim, reach: Meters) -> ApproachPlan {
        let (Some(at), Some(sight)) = (standing(world, entity), aim.sight(world, entity)) else {
            return ApproachPlan::Unreachable;
        };
        let rooted = speed_of(world, entity) <= MetersPerSec(Meters(0.0));
        let caught = sight.walking && sight.reaches(at, sight.closing(reach));
        let halt = moving(world, entity) && (rooted || caught);
        let berthed = world
            .get::<Berthed>(entity)
            .is_some_and(|berthed| berthed.mark == aim.mark() && berthed.at == at);
        let holds = if berthed { sight.leeway(reach) } else { reach };
        if (halt || !moving(world, entity)) && sight.reaches(at, holds) {
            let met = sight
                .footing
                .is_none_or(|footing| sight.apart(at, footing) <= holds);
            return ApproachPlan::Resting { halt, met, aim };
        }
        if rooted {
            return ApproachPlan::Holding { halt };
        }
        let reach = if sight.walking {
            sight.closing(reach)
        } else {
            reach
        };
        let kept = !halt
            && world
                .get::<MoveTarget>(entity)
                .is_some_and(|goal| sight.berths(goal.to(), reach));
        if kept {
            return ApproachPlan::Holding { halt };
        }
        ApproachPlan::Berthing {
            halt,
            berths: Berths::within(world, entity, at, &sight, reach),
            nearest_first: sight.walking,
        }
    }

    pub fn arrived(&self) -> bool {
        matches!(self, ApproachPlan::Resting { met: true, .. })
    }

    /// Whether the approach leads nowhere: no spot in reach of what it aims at is one a way
    /// leads to.
    pub fn hopeless(&self) -> bool {
        match self {
            ApproachPlan::Unreachable => true,
            ApproachPlan::Berthing { berths, .. } => berths.candidates.is_empty(),
            ApproachPlan::Resting { .. } | ApproachPlan::Holding { .. } => false,
        }
    }

    pub fn apply(self, world: &mut World, entity: Entity) -> Approach {
        let berthed = match &self {
            ApproachPlan::Resting { met: true, aim, .. } => Some(aim.mark()),
            _ => None,
        };
        let approach = self.go(world, entity);
        match berthed.zip(standing(world, entity)) {
            Some((mark, at)) => {
                world.entity_mut(entity).insert(Berthed { mark, at });
            }
            None => {
                world.entity_mut(entity).remove::<Berthed>();
            }
        }
        approach
    }

    fn go(self, world: &mut World, entity: Entity) -> Approach {
        match self {
            ApproachPlan::Unreachable => Approach::Unreachable,
            ApproachPlan::Resting { halt, met, .. } => {
                halt_if(world, entity, halt);
                if met {
                    Approach::Arrived
                } else {
                    Approach::Approaching
                }
            }
            ApproachPlan::Holding { halt } => {
                halt_if(world, entity, halt);
                Approach::Approaching
            }
            ApproachPlan::Berthing {
                halt,
                berths,
                nearest_first,
            } => {
                halt_if(world, entity, halt);
                match berths.pick(world, entity, nearest_first) {
                    Some(spot) => {
                        goto(world, entity, spot);
                        Approach::Approaching
                    }
                    None => Approach::Unreachable,
                }
            }
        }
    }
}

/// Where an approacher came to rest in reach of what it aimed at.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct Berthed {
    mark: Mark,
    at: StoreyPos,
}

/// What an approach is for, however it is aimed at.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Actor(Entity),
    Point(StoreyPos),
}

/// Moves a resting actor in reach of what it aims at to a better berth: off the body of the actor it
/// aims at, or onto a spot overlapping at least two fewer, the smallest gap that evens a crowd out
/// without two actors trading places back and forth.
pub fn settle(world: &mut World, entity: Entity, aim: Aim, reach: Meters) {
    if let Some(berths) = Berths::for_settling(world, entity, aim, reach) {
        berths.settle(world, entity);
    }
}

/// The spots in reach of what an actor aims at that it can walk to, found on the ground as it
/// stands, ranked among themselves by nearness alone; the crowd on each is read as one is picked.
pub struct Berths {
    aimed_at: Option<Entity>,
    candidates: Vec<Candidate>,
    bodies: Bodies,
}

impl Berths {
    /// The berths an actor resting at `at` may [`settle`] on, when its berth is worth leaving:
    /// overlapping the body of the actor it aims at, or crowded by another.
    pub fn for_settling(world: &World, entity: Entity, aim: Aim, reach: Meters) -> Option<Berths> {
        if moving(world, entity) || aim.actor() == Some(entity) {
            return None;
        }
        let (Some(at), Some(sight)) = (standing(world, entity), aim.sight(world, entity)) else {
            return None;
        };
        worth_leaving(world, entity, at, sight.actor, &sight.bodies)
            .then(|| Berths::within(world, entity, at, &sight, reach))
    }

    /// Moves the actor to the best of these berths when that evens the crowd out, as it stands now.
    pub fn settle(&self, world: &mut World, entity: Entity) {
        let Some(at) = standing(world, entity) else {
            return;
        };
        if !worth_leaving(world, entity, at, self.aimed_at, &self.bodies) {
            return;
        }
        let Some(best) = self.pick(world, entity, false) else {
            return;
        };
        let crowd = crowding(world, entity, at) + 1;
        let on_target = on_target(world, at, self.aimed_at, &self.bodies);
        if best != at && (on_target || crowding(world, entity, best) + 2 <= crowd) {
            goto(world, entity, best);
        }
    }

    fn within(
        world: &World,
        entity: Entity,
        at: StoreyPos,
        sight: &Sight,
        reach: Meters,
    ) -> Berths {
        let content = world.resource::<Content>();
        let mut candidates: Vec<Candidate> = Wayfinder::of(content, world, entity)
            .map(|finder| {
                let near = sight.berths_on(&finder.field(at.storey), at, reach);
                if near.is_empty() {
                    sight.berths_beyond(&finder, at, reach)
                } else {
                    near
                }
            })
            .unwrap_or_default()
            .into_iter()
            .map(|point| Candidate {
                at: point,
                distance: at.pos.distance(point.pos),
                avoided: sight.avoided(point),
            })
            .collect();
        candidates.sort_by(Candidate::nearest);
        Berths {
            aimed_at: sight.actor,
            candidates,
            bodies: sight.bodies,
        }
    }

    /// The berth whose body would overlap the fewest others as the crowd stands now, the nearest of
    /// those (the nearest outright, when `nearest_first`), then the southernmost and westernmost; one
    /// to avoid only when no other is in reach.
    fn pick(&self, world: &World, entity: Entity, nearest_first: bool) -> Option<StoreyPos> {
        let crowd = |candidate: &Candidate| crowding(world, entity, candidate.at);
        self.best(|candidate| !candidate.avoided, crowd, nearest_first)
            .or_else(|| self.best(|_| true, crowd, nearest_first))
    }

    fn best(
        &self,
        among: impl Fn(&Candidate) -> bool,
        crowd: impl Fn(&Candidate) -> u16,
        nearest_first: bool,
    ) -> Option<StoreyPos> {
        let mut best: Option<(u16, &Candidate)> = None;
        for candidate in self.candidates.iter().filter(|candidate| among(candidate)) {
            if let Some((best_crowd, best_candidate)) = best
                && (best_crowd == 0
                    || (nearest_first && candidate.distance != best_candidate.distance))
            {
                break;
            }
            let crowd = crowd(candidate);
            if best.is_none_or(|(best_crowd, _)| crowd < best_crowd) {
                best = Some((crowd, candidate));
            }
        }
        best.map(|(_, candidate)| candidate.at)
    }
}

/// Whether a berth at `at` is worth leaving for an actor aiming at `aimed_at`: it overlaps the
/// body of the actor aimed at, or another crowds it.
fn worth_leaving(
    world: &World,
    entity: Entity,
    at: StoreyPos,
    aimed_at: Option<Entity>,
    bodies: &Bodies,
) -> bool {
    on_target(world, at, aimed_at, bodies) || crowding(world, entity, at) >= 1
}

fn on_target(world: &World, at: StoreyPos, aimed_at: Option<Entity>, bodies: &Bodies) -> bool {
    aimed_at
        .and_then(|actor| spot_of(world, actor))
        .is_some_and(|spot| spot.storey == at.storey && bodies.overlap(spot.at, at.pos))
}

/// `spot` when a body stands there and none rests on it, else the nearest point of its storey a
/// body stands at where one fits beside those already there. `walk` is where bodies go on that
/// storey.
pub fn place_beside(world: &World, area: AreaId, walk: &AreaWalk, spot: StoreyPos) -> Pos<Meters> {
    let spots = world.resource::<Spots>();
    let spacing = world.resource::<Bodies>().spacing();
    let free = |at| spots.crowding(area, StoreyPos::new(at, spot.storey), None) == 0;
    walk.nearest_where(spot.pos, spacing, free)
        .unwrap_or(spot.pos)
}

/// Puts the actor down at `spot`, or beside it when someone else rests there.
pub fn relocate_beside(world: &mut World, entity: Entity, spot: StoreyPos) {
    let at = free_beside(world, entity, spot);
    relocate(world, entity, StoreyPos::new(at, spot.storey));
}

/// Puts the actor down at `spot` close by, on the storey it names, or beside it when someone
/// else rests there, as [`hop`] does.
pub fn hop_beside(world: &mut World, entity: Entity, spot: StoreyPos) {
    let at = free_beside(world, entity, spot);
    hop(world, entity, StoreyPos::new(at, spot.storey));
}

/// `spot`, or the free ground beside it when someone else rests there, the actor's own spot
/// given up.
fn free_beside(world: &mut World, entity: Entity, spot: StoreyPos) -> Pos<Meters> {
    world.entity_mut(entity).remove::<super::Spot>();
    let content = world.resource::<Content>();
    match (
        world.get::<AreaTag>(entity).map(|tag| tag.area),
        Wayfinder::of(content, world, entity),
    ) {
        (Some(area), Some(finder)) => place_beside(world, area, &finder.field(spot.storey), spot),
        _ => spot.pos,
    }
}

/// `spot` while some point within `reach` of it is free for the actor, else the nearest free point
/// it can walk to, so an actor sent to a taken spot stops beside it rather than on someone. A
/// spot on another storey than the actor stands on is the spot itself.
pub fn vacant_near(world: &World, entity: Entity, spot: StoreyPos, reach: Meters) -> StoreyPos {
    let (Some(at), Some(walk)) = (standing(world, entity), walk_in(world, entity)) else {
        return spot;
    };
    if at.storey != spot.storey || !walk.walkable(at.pos) {
        return spot;
    }
    let on = |point: Pos<Meters>| StoreyPos::new(point, spot.storey);
    let reached = walk.reach_around(at.pos, within_reach(spot.pos, reach));
    let free =
        |point: Pos<Meters>| reached.holds(&walk, point) && crowding(world, entity, on(point)) == 0;
    let bodies = *world.resource::<Bodies>();
    if around(spot.pos, reach, bodies).any(free) {
        return spot;
    }
    walk.nearest_where(spot.pos, bodies.spacing(), free)
        .map_or(spot, on)
}

/// Whether the actor can walk from where it is to `point`.
pub fn reachable(world: &World, entity: Entity, point: Pos<Meters>) -> bool {
    let (Some(at), Some(walk)) = (position(world, entity), walk_in(world, entity)) else {
        return false;
    };
    walk.connects(at, point)
}

/// The ground within `reach` of `origin`.
fn within_reach(origin: Pos<Meters>, reach: Meters) -> Rect<Meters> {
    Rect::new(origin, Size::zero()).inflate(reach.0, reach.0)
}

fn halt_if(world: &mut World, entity: Entity, halt: bool) {
    if halt {
        super::halt(world, entity);
    }
}

struct Sight<'a> {
    /// The area the approach is in, whose storeys and buildings a reach counts.
    area: Option<AreaReads<'a>>,
    sky: SkyOver<'a>,
    /// How high over what the approacher stands on its line of reach begins.
    eye: Meters,
    origin: StoreyPos,
    /// How high over what the aim stands on the line of reach ends.
    over: Meters,
    /// The actor aimed at, where it stands.
    actor: Option<Entity>,
    footing: Option<StoreyPos>,
    avoid: Vec<StoreyPos>,
    walking: bool,
    /// Whether the reach needs a clear line to what is aimed at.
    lined: bool,
    bodies: Bodies,
}

impl Sight<'_> {
    /// How near an approacher closes on an actor walking away: a body's width inside its reach,
    /// but never onto the actor's body, so stopping takes the approacher no further than the reach.
    fn closing(&self, reach: Meters) -> Meters {
        let spacing = self.bodies.spacing();
        Meters((reach.0 - spacing.0).max(spacing.0).min(reach.0))
    }

    /// How far what an approacher rests in reach of may stand before it must be followed: a body's
    /// radius past the reach.
    fn leeway(&self, reach: Meters) -> Meters {
        Meters(reach.0 + self.bodies.radius.0)
    }

    /// Whether the approacher standing at `point` has what it aims at within `reach`.
    fn reaches(&self, point: StoreyPos, reach: Meters) -> bool {
        match self.area.filter(|_| self.lined) {
            Some(area) => area.reaches(
                ReachEnd {
                    at: point,
                    over: self.eye,
                },
                ReachEnd {
                    at: self.origin,
                    over: self.over,
                },
                reach,
                self.sky,
            ),
            None => self.apart(point, self.origin) <= reach,
        }
    }

    /// How far apart two places are, as a reach measures it.
    fn apart(&self, a: StoreyPos, b: StoreyPos) -> Meters {
        match self.area {
            Some(area) => area.apart(a, b),
            None => a.pos.distance(b.pos),
        }
    }

    fn avoided(&self, point: StoreyPos) -> bool {
        self.avoid
            .iter()
            .any(|avoid| avoid.storey == point.storey && self.bodies.overlap(avoid.pos, point.pos))
    }

    fn berths(&self, point: StoreyPos, reach: Meters) -> bool {
        self.reaches(point, reach) && !self.avoided(point)
    }

    /// The spots of the storey of `from` in reach of what is aimed at that a walk over `field`,
    /// where bodies go on that storey, leads to from `from`.
    fn berths_on(&self, field: &AreaWalk, from: StoreyPos, reach: Meters) -> Vec<StoreyPos> {
        if !field.walkable(from.pos) {
            return Vec::new();
        }
        // A reach across storeys is no longer than one over the ground, so no spot in reach
        // lies outside the ring.
        let reached = field.reach_around(from.pos, within_reach(self.origin.pos, reach));
        around(self.origin.pos, reach, self.bodies)
            .map(|point| StoreyPos::new(point, from.storey))
            .filter(|&point| reached.holds(field, point.pos) && self.reaches(point, reach))
            .collect()
    }

    /// The spots in reach of what is aimed at that only a way by a climb leads to from `at`: on
    /// the storey of what is aimed at, over the ground a walk leads over from where that
    /// stands, or along the climb it stands part way up.
    fn berths_beyond(&self, finder: &Wayfinder, at: StoreyPos, reach: Meters) -> Vec<StoreyPos> {
        let Some((area, _)) = finder
            .climbed()
            .filter(|(area, _)| !area.storeys.climbs.is_empty())
        else {
            return Vec::new();
        };
        if finder.way(at, self.origin).is_none() {
            return Vec::new();
        }
        let field = finder.field(self.origin.storey);
        match area.climb_at(self.origin) {
            Some((_, climb)) if !field.walkable(self.origin.pos) => {
                along(climb, self.origin, reach, self.bodies)
                    .filter(|&point| self.reaches(point, reach))
                    .collect()
            }
            _ => self.berths_on(&field, self.origin, reach),
        }
    }
}

/// The spots along `climb` within `reach` of `origin`, which stands part way up it: the origin,
/// then a body apart each way to the ends of the climb.
fn along(
    climb: &AreaClimb,
    origin: StoreyPos,
    reach: Meters,
    bodies: Bodies,
) -> impl Iterator<Item = StoreyPos> + '_ {
    let line = climb.line;
    let (run, spacing) = (line.run().0, bodies.spacing().0);
    let way = (line.top.at - line.foot.at) / run.max(f64::EPSILON);
    let from = line.along(origin.pos);
    let steps = (reach.0 / spacing).floor() as i64;
    std::iter::once(0)
        .chain((1..=steps).flat_map(|step| [step, -step]))
        .map(move |step| from + spacing * step as f64)
        .filter(move |along| (0.0..=run).contains(along))
        .map(move |along| {
            let point = line.foot.at + way * along;
            StoreyPos::new(point, line.storey_at(point))
        })
}

struct Candidate {
    at: StoreyPos,
    distance: Meters,
    avoided: bool,
}

impl Candidate {
    fn nearest(&self, other: &Candidate) -> Ordering {
        self.distance
            .0
            .total_cmp(&other.distance.0)
            .then(other.at.pos.y.total_cmp(&self.at.pos.y))
            .then(self.at.pos.x.total_cmp(&other.at.pos.x))
    }
}

/// The spots within `reach` of `origin` where bodies stand without overlapping: the origin, then
/// rings a body apart out to the reach.
fn around(origin: Pos<Meters>, reach: Meters, bodies: Bodies) -> impl Iterator<Item = Pos<Meters>> {
    let spacing = bodies.spacing().0;
    let rings = (reach.0 / spacing).floor() as usize;
    let outer = (reach.0 - spacing * rings as f64 > RING_FUZZ).then_some(reach.0 - RING_FUZZ);
    let radii = (1..=rings)
        .map(move |ring| spacing * ring as f64)
        .chain(outer);
    std::iter::once(origin).chain(radii.flat_map(move |radius| {
        let count = ((std::f64::consts::TAU * radius / spacing).floor() as usize).max(1);
        (0..count).map(move |index| {
            let angle = std::f64::consts::TAU * index as f64 / count as f64;
            origin + Offset::new(angle.cos() * radius, angle.sin() * radius)
        })
    }))
}

/// Keeps the outermost ring inside the reach despite rounding.
const RING_FUZZ: f64 = 1e-3;
