mod berth;
pub mod displace;
pub mod field;
mod predict;
pub mod query;
mod spots;
pub mod steps;

pub use berth::{
    Aim, Approach, ApproachPlan, Berths, approach, hop_beside, place_beside, reachable,
    relocate_beside, settle, top_of, vacant_near,
};
pub use predict::{request_walk, walk_ahead};
pub use spots::{Bodies, Spot, Spots, crowding};

use bevy_app::{App, Plugin, Update};
use bevy_ecs::prelude::*;
use bevy_ecs::query::QueryState;
use bevy_time::Time;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::chunk::{Chunk, InChunk};
use crate::core::content::Content;
use crate::core::interpolate::{
    Interpolate, InterpolatePlugin, Jumps, PlaybackSystems, RenderValueSystems,
};
use crate::core::math::PosSchema;
use crate::core::math::{Offset, Pos};
use crate::core::par;
use crate::core::render::Pointed;
use crate::core::tick::{Cached, Planner};
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, MetersPerSec, Millimeters, Radians, Seconds, Storey};
use crate::systems::actor::{Action, Actor, ActorModel, appearance, held, set_facing};
use crate::systems::area::sky::SkyOver;
use crate::systems::area::{Area, AreaWalk, FoundWay, Goer};
use crate::systems::mount::{self, Travels};
use crate::systems::npc::Npc;
use crate::systems::player::{conn_player, may_command};
use crate::systems::stat::{self, StatKind};
use crate::systems::status::{Attempt, aspect, traits};
use crate::systems::{GameSettings, area, drain_requests, notification, reach};

pub fn register(app: &mut App) {
    use bevy_replication::{AppMessageExt, AppReplicationExt};

    app.replicate::<Position>()
        .replicate::<displace::Displacement>()
        .replicate_private_while::<MoveTarget, HeardMove>()
        .replicate_private::<HeardMove>()
        .add_client_message::<MoveRequest>();
}

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "PositionSent", into = "PositionSent")]
pub struct Position {
    pub pos: Pos<Meters>,
    /// The storey it stands on: the ground's, or a floor laid over it.
    pub storey: Storey,
    /// Counts each time the server put the entity somewhere rather than walked it there, so a client
    /// shows it there at once rather than a walk that never happened.
    pub jumps: Jumps,
    /// Counts each time the server put the entity on a spot close by, as onto a mount or off it.
    /// A client shows it there at once as well, but where it looked already: its surroundings
    /// are the ones it stood in.
    #[serde(default)]
    pub hops: Jumps,
}

/// A position as it is sent and kept, to the millimetre: finer than anything shows it, in as few
/// bytes as its distance from the ground's corner takes, however far out it lies.
#[derive(Serialize, Deserialize)]
struct PositionSent {
    x: Millimeters,
    y: Millimeters,
    jumps: Jumps,
    #[serde(default)]
    hops: Jumps,
    #[serde(default)]
    storey: Storey,
}

impl From<Position> for PositionSent {
    fn from(position: Position) -> PositionSent {
        PositionSent {
            x: Millimeters::of(Meters(position.pos.x)),
            y: Millimeters::of(Meters(position.pos.y)),
            jumps: position.jumps,
            hops: position.hops,
            storey: position.storey,
        }
    }
}

impl From<PositionSent> for Position {
    fn from(sent: PositionSent) -> Position {
        Position {
            pos: Pos::new(sent.x.meters().0, sent.y.meters().0),
            storey: sent.storey,
            jumps: sent.jumps,
            hops: sent.hops,
        }
    }
}

impl Position {
    /// Standing at `pos` on the ground's own storey.
    pub fn at(pos: Pos<Meters>) -> Position {
        Position::on(StoreyPos::ground(pos))
    }

    pub fn on(at: StoreyPos) -> Position {
        Position {
            pos: at.pos,
            storey: at.storey,
            jumps: Jumps::default(),
            hops: Jumps::default(),
        }
    }

    /// Where it stands, and on which storey.
    pub fn stands(&self) -> StoreyPos {
        StoreyPos::new(self.pos, self.storey)
    }

    /// A count that changes whenever the entity was put somewhere rather than walked there,
    /// near or far.
    pub fn put(&self) -> Jumps {
        Jumps(self.jumps.0.wrapping_add(self.hops.0))
    }
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MoveRequest {
    #[schemars(with = "PosSchema")]
    pub pos: Pos<Meters>,
    /// The storey the spot is on. The server finds the way there itself, over the climbs that
    /// lead to it, or finds none.
    #[serde(default)]
    pub storey: Storey,
    pub seq: MoveSeq,
}

/// A client numbers its [`MoveRequest`]s in the order it sends them.
#[derive(
    JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord,
)]
pub struct MoveSeq(pub u32);

/// The latest [`MoveRequest`] the server has heard from a player, heeded or not, so its client can
/// tell when the server's walk accounts for every one it sent.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct HeardMove(pub MoveSeq);

pub fn scripting(vocabulary: &mut crate::core::script::Vocabulary) {
    steps::scripting(vocabulary);
    displace::scripting(vocabulary);
    query::scripting(vocabulary);
}

pub fn position(world: &World, entity: Entity) -> Option<Pos<Meters>> {
    world.get::<Position>(entity).map(|p| p.pos)
}

/// Where the entity stands, and on which storey.
pub fn standing(world: &World, entity: Entity) -> Option<StoreyPos> {
    world.get::<Position>(entity).map(Position::stands)
}

/// The storey the entity stands on: the ground's for one that stands nowhere.
pub fn storey(world: &World, entity: Entity) -> Storey {
    world
        .get::<Position>(entity)
        .map_or(Storey::GROUND, |position| position.storey)
}

/// Files every entity that moved under the chunk it now stands in.
pub fn file_by_chunk(
    mut commands: Commands,
    moved: Query<(Entity, &Position, Option<&InChunk>), Changed<Position>>,
) {
    for (entity, position, filed) in &moved {
        let chunk = Chunk::at(position.pos);
        if filed.map(|filed| filed.0) != Some(chunk) {
            commands.entity(entity).insert(InChunk(chunk));
        }
    }
}

pub struct MovementRenderPlugin;

impl Plugin for MovementRenderPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InterpolatePlugin::<RenderPosition>::default())
            .add_systems(
                Update,
                (walk_ahead, displace::draw)
                    .chain()
                    .in_set(RenderValueSystems)
                    .after(PlaybackSystems),
            );
    }
}

/// Played back between replication snapshots, or for the client's own character walked ahead of
/// them, rather than read live, so every client-side depiction of an entity (model, camera, health
/// bar, hitbox, positional audio) reads this, never [`Position`]: where it is, and the storey it
/// is on there.
#[derive(Component, Clone, Copy, PartialEq)]
pub struct RenderPosition(pub Pos<Meters>, pub Storey);

impl RenderPosition {
    pub fn stands(&self) -> StoreyPos {
        StoreyPos::new(self.0, self.1)
    }
}

impl Interpolate for RenderPosition {
    type Source = Position;

    fn sample(position: &Position) -> RenderPosition {
        RenderPosition(position.pos, position.storey)
    }

    /// Between two storeys an entity is on the rise of a climb, which carries those of either
    /// storey: it is shown on the higher of the two, whose floor it is on wherever it is off
    /// the rise.
    fn interpolate(&self, next: &RenderPosition, t: f32) -> RenderPosition {
        RenderPosition(
            self.0 + (next.0 - self.0) * f64::from(t),
            self.1.max(next.1),
        )
    }

    fn jumps(position: &Position) -> Jumps {
        position.put()
    }
}

/// The corners left to walk, straight from one to the next, stored back-to-front: the next corner
/// is `corners.last()`, so reaching it pops it off the end in O(1) instead of shifting the vec.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub corners: Vec<Pos<Meters>>,
    /// The storey the walk ends on.
    pub ends_on: Storey,
    /// Whether any stretch of the walk is along a climb. One with none stays on the storey it
    /// ends on.
    pub climbs: bool,
}

impl Path {
    pub fn next(&self) -> Option<Pos<Meters>> {
        self.corners.last().copied()
    }

    pub fn end(&self) -> Option<StoreyPos> {
        let end = self.corners.first().copied()?;
        Some(StoreyPos::new(end, self.ends_on))
    }

    /// Whether a walk along the path from `at` passes `goal` on its way.
    pub fn passes(&self, at: Pos<Meters>, goal: StoreyPos) -> bool {
        self.level_with(goal) && self.segment_through(at, goal.pos).is_some()
    }

    /// Whether all of the walk lies on the storey of `goal`.
    fn level_with(&self, goal: StoreyPos) -> bool {
        !self.climbs && self.ends_on == goal.storey
    }

    /// The path cut short where it passes `goal`, when it does.
    fn through(&self, at: Pos<Meters>, goal: Pos<Meters>) -> Option<Vec<Pos<Meters>>> {
        let passed = self.segment_through(at, goal)?;
        let mut corners = vec![goal];
        corners.extend(self.corners.iter().rev().take(passed).rev());
        Some(corners)
    }

    /// The path led on to `goal` from a little short of its end, when the goal has drifted by
    /// little beside what is left to walk: the walk keeps its route and is routed afresh only over
    /// its last stretch, twice the drift long, so chasing a goal on the move costs a short route
    /// a time rather than a whole one.
    fn amended(
        &self,
        walk: &AreaWalk,
        at: Pos<Meters>,
        goal: Pos<Meters>,
    ) -> Option<Vec<Pos<Meters>>> {
        let end = self.end()?.pos;
        let drift = end.distance(goal);
        if drift.0 > self.length_from(at).0 * DRIFT_SHARE {
            return None;
        }
        let mut lead = Meters(drift.0 * 2.0);
        let mut from = end;
        for (kept, &corner) in self.corners.iter().enumerate().skip(1) {
            let stretch = from.distance(corner);
            if stretch >= lead {
                let cut = from.toward(corner, lead);
                let mut corners = walk.route(cut, goal)?;
                corners.reverse();
                corners.push(cut);
                corners.extend(&self.corners[kept..]);
                return Some(corners);
            }
            lead -= stretch;
            from = corner;
        }
        None
    }

    /// What is left to walk from `at`.
    fn length_from(&self, at: Pos<Meters>) -> Meters {
        let mut from = at;
        let mut length = Meters(0.0);
        for &corner in self.corners.iter().rev() {
            length = length + from.distance(corner);
            from = corner;
        }
        length
    }

    /// How many corners a walk from `at` reaches before it passes `goal`.
    fn segment_through(&self, at: Pos<Meters>, goal: Pos<Meters>) -> Option<usize> {
        let mut from = at;
        for (passed, &corner) in self.corners.iter().rev().enumerate() {
            if distance_to_segment(from, corner, goal) <= ON_THE_WAY {
                let reached = if goal.distance(corner) <= ON_THE_WAY {
                    passed + 1
                } else {
                    passed
                };
                return Some(reached);
            }
            from = corner;
        }
        None
    }
}

/// How far from a walk's line a goal may lie and still count as on its way.
const ON_THE_WAY: Meters = Meters(1e-3);
/// How far a goal may drift, as a share of what is left to walk, before the walk is routed afresh
/// from where the actor stands: a walk led on to a drifted goal is at most twice the drift longer
/// than the shortest, so this bounds the detour to a fifth of the walk.
const DRIFT_SHARE: f64 = 0.1;

/// Where an actor's walk ends. An actor walks for as long as it has one, along a [`Path`] planned to
/// it whenever the path ends elsewhere. Only a player's goes out, for its own client to follow.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[require(Path)]
pub struct MoveTarget {
    pub pos: Pos<Meters>,
    #[serde(default)]
    pub storey: Storey,
}

impl MoveTarget {
    /// Where the walk ends, and on which storey.
    pub fn to(&self) -> StoreyPos {
        StoreyPos::new(self.pos, self.storey)
    }
}

pub fn move_request(world: &mut World) {
    for request in drain_requests::<MoveRequest>(world) {
        let Some(player) = conn_player(world, request.client) else {
            continue;
        };
        if let Some(mut heard) = world.get_mut::<HeardMove>(player) {
            heard.0 = heard.0.max(request.message.seq);
        }
        if !may_command(world, player) || world.get::<displace::Displacement>(player).is_some() {
            continue;
        }
        if let Some(refusal) = traits::refused(world, player, Attempt::Move) {
            notification::error(world, player, refusal);
            continue;
        }
        reach::drop_intent(world, player);
        let MoveRequest { pos, storey, .. } = request.message;
        goto(world, player, StoreyPos::new(pos, storey));
    }
}

pub fn relocate(world: &mut World, entity: Entity, to: impl Into<StoreyPos>) {
    let to = to.into();
    world.entity_mut(entity).remove::<(MoveTarget, Path)>();
    if let Some(mut position) = world.get_mut::<Position>(entity) {
        position.pos = to.pos;
        position.storey = to.storey;
        position.jumps = position.jumps.next();
        spots::claim(world, entity, to);
        settle_climb(world, entity);
    }
}

/// Whether the actor is going up or down the rise of a climb that is climbed rather than walked:
/// one the air or the liquid carries is on no climb.
pub fn climbing(world: &World, entity: Entity) -> bool {
    let climbed = || {
        let at = standing(world, entity)?;
        area::of(world, entity)?.climbed_at(at)?.climbed()
    };
    climbed().is_some() && afoot(world, entity)
}

/// Brings what the actor is kept from by the climb it is on in step with where it stands: it
/// holds it from stepping onto a climb that is climbed until it steps off.
fn settle_climb(world: &mut World, entity: Entity) {
    if climbing(world, entity) != aspect::climbing(world, entity) {
        aspect::resettle(world, entity);
    }
}

/// Puts the actor on a spot close by, as onto a mount or off it, or off a balcony: it is there
/// at once, and its player's view stays on the surroundings it stood in.
pub fn hop(world: &mut World, entity: Entity, to: StoreyPos) {
    world.entity_mut(entity).remove::<(MoveTarget, Path)>();
    if let Some(mut position) = world.get_mut::<Position>(entity) {
        position.pos = to.pos;
        position.storey = to.storey;
        position.hops = position.hops.next();
        let to = position.stands();
        spots::claim(world, entity, to);
        settle_climb(world, entity);
    }
}

/// Stops the actor's walk where it stands.
pub fn halt(world: &mut World, entity: Entity) {
    world.entity_mut(entity).remove::<(MoveTarget, Path)>();
    if let Some(at) = standing(world, entity) {
        spots::claim(world, entity, at);
    }
}

/// Whether the actor has a way from where it stands to `goal`: over the storey it is on and,
/// where the goal lies on another or the ground between is parted, by the climbs it takes.
pub fn reaches(world: &World, entity: Entity, goal: impl Into<StoreyPos>) -> bool {
    plan(world, entity, goal.into()).is_some()
}

pub fn moving(world: &World, entity: Entity) -> bool {
    world.get::<MoveTarget>(entity).is_some()
}

/// How far any walk may go, as the game sets it: the bounds every walk keeps to, whoever sets out
/// on it, and so every search for a way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkLimits {
    pub destination_radius: Meters,
    pub distance_cap: Meters,
}

impl WalkLimits {
    pub fn of(content: &Content) -> WalkLimits {
        let settings = content.built::<GameSettings>();
        WalkLimits {
            destination_radius: settings.walk_destination_radius,
            distance_cap: settings.walk_distance_cap,
        }
    }

    /// Whether a walk from `at` may be headed for `goal`.
    pub fn may_head(self, at: Pos<Meters>, goal: Pos<Meters>) -> bool {
        at.distance(goal) <= self.destination_radius
    }

    /// The way from `at` along `corners`, back to front, when it is no longer than a walk may be.
    fn kept(self, at: Pos<Meters>, corners: Vec<Pos<Meters>>) -> Option<Vec<Pos<Meters>>> {
        let mut from = at;
        let mut length = 0.0;
        for &corner in corners.iter().rev() {
            length += from.distance(corner).0;
            from = corner;
        }
        (length <= self.distance_cap.0).then_some(corners)
    }
}

/// Sends the actor walking to `to`, exactly there, and takes the spot. A walk already headed there
/// carries on untouched, and one heading elsewhere turns toward it from where it is. An actor
/// barred from moving sets out on no walk, and none sets out for a goal farther than a walk may be
/// headed.
pub fn goto(world: &mut World, entity: Entity, to: impl Into<StoreyPos>) {
    let to = to.into();
    if traits::barring(world, entity, Attempt::Move).is_some() {
        return;
    }
    let limits = WalkLimits::of(world.resource::<Content>());
    if position(world, entity).is_some_and(|at| !limits.may_head(at, to.pos)) {
        return;
    }
    if world
        .get::<MoveTarget>(entity)
        .is_none_or(|target| target.to() != to)
    {
        world.entity_mut(entity).insert(MoveTarget {
            pos: to.pos,
            storey: to.storey,
        });
        spots::claim(world, entity, to);
    }
}

/// Walks every mover its tick's stride: worked out on every core from the world as the tick found
/// it, then written in the order the movers stand.
#[derive(Default)]
pub struct AdvanceWalks {
    movers: Cached<Entity, With<MoveTarget>>,
    walking: Option<QueryState<Movers, With<MoveTarget>>>,
    strides: Vec<MoverStep>,
    /// Each mover's stride, under the mover's index.
    stride_of: Vec<Option<u32>>,
}

type Movers = (
    Entity,
    &'static mut Position,
    &'static mut Path,
    Option<&'static mut Actor>,
);

impl Planner for AdvanceWalks {
    fn prepare(&mut self, world: &mut World) {
        self.movers.ready(world);
        self.walking.get_or_insert_with(|| world.query_filtered());
    }

    fn plan(&mut self, world: &World) {
        let dt = Seconds(world.resource::<Time>().delta_secs());
        let ids: Vec<Entity> = self.movers.query(world).iter().collect();
        self.strides = ids
            .par_iter()
            .with_min_len(par::grain(world, ids.len()))
            .map(|&id| stride(world, id, dt))
            .collect();
        self.stride_of.clear();
        self.stride_of.resize(world.entities().len() as usize, None);
        for (slot, id) in ids.iter().enumerate() {
            self.stride_of[id.index_u32() as usize] = Some(slot as u32);
        }
    }

    fn apply(&mut self, world: &mut World) {
        let (mut halted, mut arrived, mut climbing) = (Vec::new(), Vec::new(), Vec::new());
        let walking = self.walking.as_mut().expect("the movers' query is readied");
        for (id, mut position, mut path, mut actor) in walking.iter_mut(world) {
            let Some(slot) = self
                .stride_of
                .get(id.index_u32() as usize)
                .copied()
                .flatten()
            else {
                continue;
            };
            let MoverStep::Walk {
                at,
                planned,
                reached,
                heading,
                speed,
                gait,
            } = std::mem::replace(&mut self.strides[slot as usize], MoverStep::Halt)
            else {
                halted.push(id);
                continue;
            };
            if let Some(planned) = planned {
                *path = planned;
            }
            if reached > 0 {
                let left = path.corners.len() - reached;
                path.corners.truncate(left);
            }
            if position.stands() != at {
                position.pos = at.pos;
                position.storey = at.storey;
            }
            if path.climbs {
                climbing.push(id);
            }
            if let Some(facing) = heading
                && let Some(actor) = actor.as_mut()
            {
                set_facing(actor, facing, gait);
                if actor.speed != speed {
                    actor.speed = speed;
                }
            }
            if path.corners.is_empty() {
                arrived.push(id);
            }
        }
        for id in climbing {
            settle_climb(world, id);
        }
        for id in arrived {
            world.entity_mut(id).remove::<(MoveTarget, Path)>();
        }
        for id in halted {
            halt(world, id);
        }
    }
}

/// What a mover's tick comes to, worked out from the world as the tick found it.
enum MoverStep {
    /// The walk ends where the mover stands: it fell, or no way leads to its goal.
    Halt,
    Walk {
        at: StoreyPos,
        /// A walk routed afresh this tick.
        planned: Option<Path>,
        /// How many corners of the walk the mover reached this tick.
        reached: usize,
        /// Where the mover faces after the stretch it walked, if it walked at all.
        heading: Option<Radians>,
        speed: MetersPerSec,
        gait: Action,
    },
}

fn stride(world: &World, id: Entity, dt: Seconds) -> MoverStep {
    if stat::is_dead(world, id)
        || world.get::<displace::Displacement>(id).is_some()
        || traits::barring(world, id, Attempt::Move).is_some()
    {
        return MoverStep::Halt;
    }
    let (Some(goal), Some(mut at)) = (
        world.get::<MoveTarget>(id).map(MoveTarget::to),
        standing(world, id),
    ) else {
        return MoverStep::Halt;
    };
    let held = world.get::<Path>(id);
    let planned = match held {
        Some(path) if path.end() == Some(goal) => None,
        _ => match plan(world, id, goal) {
            Some(path) => Some(path),
            None => return MoverStep::Halt,
        },
    };
    let Some(path) = planned.as_ref().or(held) else {
        return MoverStep::Halt;
    };
    let speed = speed_of(world, id);
    let gait = gait_of(world, id, speed);
    let climbed = path
        .climbs
        .then(|| Wayfinder::of(world.resource::<Content>(), world, id)?.climbed())
        .flatten();
    let Walked {
        reached,
        heading,
        shut_out,
    } = walk(climbed, &mut at, &path.corners, speed * dt);
    if shut_out && heading.is_none() {
        return MoverStep::Halt;
    }
    MoverStep::Walk {
        at,
        planned,
        reached,
        heading: heading.map(Radians::of),
        speed,
        gait,
    }
}

/// How fast the actor moves: its pace, slowed by the liquid it wades through.
pub fn speed_of(world: &World, entity: Entity) -> MetersPerSec {
    let pace = stat::effective(world, entity, StatKind::MovementSpeed);
    MetersPerSec(Meters(
        f64::from(pace) * f64::from(wading_share(world, entity)),
    ))
}

/// The share of its pace the actor keeps in the liquid it stands in or on the steps it climbs:
/// all of it on dry ground, in the air, or on what carries it over the liquid.
fn wading_share(world: &World, entity: Entity) -> f32 {
    if !afoot(world, entity) {
        return 1.0;
    }
    let content = world.resource::<Content>();
    match (area::of_in(content, world, entity), standing(world, entity)) {
        (Some(area), Some(at)) => area.pace_at(content, at),
        _ => 1.0,
    }
}

/// Whether the actor goes on the ground, through whatever liquid lies on it: not one that
/// flies, nor one a mount carries through the air or over the liquid.
pub fn afoot(world: &World, entity: Entity) -> bool {
    !airborne(world, entity) && !mount::lifted(world.resource::<Content>(), world, entity)
}

/// Where the actor goes as it stands: over the storey of its area it is on, or through its air
/// for a flyer, kept out of the safe zones when it is wild. A rider goes where what they ride
/// goes: over the storey they are on, through the air, or on the liquid deep enough to float it.
pub fn walk_of<'a>(content: &'a Content, world: &World, entity: Entity) -> Option<AreaWalk<'a>> {
    walk_on(content, world, entity, storey(world, entity))
}

/// Where the actor goes on `storey` of its area, as [`walk_of`] tells it of the storey it
/// stands on.
pub fn walk_on<'a>(
    content: &'a Content,
    world: &World,
    entity: Entity,
    storey: Storey,
) -> Option<AreaWalk<'a>> {
    Some(Wayfinder::of(content, world, entity)?.field(storey))
}

/// How an actor finds its way about its area, under the sky of its world.
#[derive(Clone, Copy)]
pub(super) enum Wayfinder<'a, 'w> {
    /// On foot, or on a mount that goes over the ground: over the storeys and by the climbs
    /// between them.
    Afoot { area: &'a Area, goer: Goer<'w> },
    /// Through the air or on the liquid: over the one field of what carries it.
    Borne(AreaWalk<'a>),
}

impl<'a, 'w> Wayfinder<'a, 'w> {
    pub(super) fn of(
        content: &'a Content,
        world: &'w World,
        entity: Entity,
    ) -> Option<Wayfinder<'a, 'w>> {
        let area = area::of_in(content, world, entity)?;
        let afoot = |wild: bool, climbs: bool| Wayfinder::Afoot {
            area,
            goer: Goer {
                wild,
                climbs,
                sky: SkyOver::of(world),
            },
        };
        Some(match mount::travels(content, world, entity) {
            // No mount goes up a climb that is climbed.
            Some(Travels::Riding) => afoot(false, false),
            Some(Travels::Flying { .. }) => Wayfinder::Borne(area.walk_for(false, true)),
            Some(Travels::Floating { draught }) => Wayfinder::Borne(area.afloat(draught)?),
            None if airborne(world, entity) => {
                Wayfinder::Borne(area.walk_for(area::wild(world, entity), true))
            }
            None => afoot(area::wild(world, entity), climbs(content, world, entity)),
        })
    }

    /// The field the actor goes over on `storey`.
    pub(super) fn field(&self, storey: Storey) -> AreaWalk<'a> {
        match *self {
            Wayfinder::Afoot { area, goer } => area.walk_on(storey, goer.wild),
            Wayfinder::Borne(field) => field,
        }
    }

    /// The area whose climbs the actor goes by, and the actor as its ways know it: none for
    /// one that takes none.
    pub(super) fn climbed(&self) -> Option<(&'a Area, Goer<'w>)> {
        match *self {
            Wayfinder::Afoot { area, goer } => Some((area, goer)),
            Wayfinder::Borne(_) => None,
        }
    }

    /// A walk from `from` to `to`. What the air or the liquid carries knows no storey but the
    /// ground's.
    pub(super) fn way(&self, from: StoreyPos, to: StoreyPos) -> Option<FoundWay> {
        match *self {
            Wayfinder::Afoot { area, goer } => area.way(goer, from, to),
            Wayfinder::Borne(field) => Some(FoundWay {
                corners: to
                    .storey
                    .is_ground()
                    .then(|| field.route(from.pos, to.pos))??,
                climbs: false,
            }),
        }
    }
}

/// Whether the actor takes the climbs that are climbed rather than walked: an npc does only
/// when its file says so.
fn climbs(content: &Content, world: &World, entity: Entity) -> bool {
    world
        .get::<Npc>(entity)
        .is_none_or(|npc| npc.def.get(content).climbs)
}

/// Whether the actor goes through the air: on a mount that flies, or riding nothing, with a body
/// that flies.
pub fn aloft(content: &Content, world: &World, entity: Entity) -> bool {
    match mount::travels(content, world, entity) {
        Some(travels) => matches!(travels, Travels::Flying { .. }),
        None => airborne(world, entity),
    }
}

/// The point `walker` would head for where the pointer points: on the liquid's surface for one
/// whose mount carries them over it, and for anyone else on what is stood on there, the ground
/// or the floor of a storey over it.
pub fn pointed_spot(world: &World, walker: Entity, pointed: &Pointed) -> Option<StoreyPos> {
    if mount::lifted(world.resource::<Content>(), world, walker) {
        pointed.surface.map(StoreyPos::ground)
    } else {
        Some(StoreyPos::new(pointed.ground?, pointed.storey))
    }
}

/// Whether `walker` goes to `at` on what they walk: nowhere farther off than a walk may be
/// headed, which no walk sets out for.
pub fn walks_at(world: &World, walker: Entity, at: StoreyPos) -> bool {
    let content = world.resource::<Content>();
    let limits = WalkLimits::of(content);
    position(world, walker).is_some_and(|from| limits.may_head(from, at.pos))
        && walk_on(content, world, walker, at.storey).is_some_and(|walk| walk.walkable(at.pos))
}

fn walk_in(world: &World, entity: Entity) -> Option<AreaWalk<'_>> {
    walk_of(world.resource::<Content>(), world, entity)
}

/// The gait the actor's model covers ground at `speed` in, in the stance it stands in.
pub(super) fn gait_of(world: &World, entity: Entity, speed: MetersPerSec) -> Action {
    appearance::model_of(world, entity).map_or(Action::Walk, |model| {
        model.gait(held::stance_of(world, entity), speed)
    })
}

/// What a walker's tick along its walk comes to.
pub(super) struct Walked {
    /// How many corners of the walk it reached.
    pub reached: usize,
    /// The heading of the last stretch walked, if it walked at all.
    pub heading: Option<Offset<Meters>>,
    /// Whether it stands before a door that has shut since the walk was planned, which ends
    /// the walk there.
    pub shut_out: bool,
}

/// Walks `at` along `corners`, back to front, for the `distance` its pace takes it over a floor.
/// A stretch along a climb of the area `climbed` names is gone at the pace the climb leaves, and
/// takes the walker from the storey of one end of the climb to the storey of the other; the way
/// through a door is set out on only while the door stands open to the walker.
pub(super) fn walk(
    climbed: Option<(&Area, Goer)>,
    at: &mut StoreyPos,
    corners: &[Pos<Meters>],
    distance: Meters,
) -> Walked {
    let mut walked = Walked {
        reached: 0,
        heading: None,
        shut_out: false,
    };
    let mut remaining = distance;
    while remaining > Meters(1e-6)
        && let Some(&target) = corners[..corners.len() - walked.reached].last()
    {
        let gap = at.pos.distance(target);
        if gap < Meters(1e-4) {
            at.pos = target;
            walked.reached += 1;
            continue;
        }
        let step = climbed.and_then(|(area, _)| area.climb_step(*at, target));
        if let (Some(step), Some((area, goer))) = (step, climbed)
            && step.climb.shut(goer.sky)
            && area.climb_at(*at).is_none()
        {
            walked.shut_out = true;
            break;
        }
        let (pace, stretch) = step.map_or((1.0, gap), |step| {
            (step.pace, Meters(gap.0.min(step.ahead.0)))
        });
        let covered = Meters(remaining.0 * pace);
        walked.heading = Some(step.map_or(target - at.pos, |step| step.heading(at.pos, target)));
        if stretch <= covered {
            at.pos = if stretch == gap {
                walked.reached += 1;
                target
            } else {
                at.pos.toward(target, stretch)
            };
            remaining -= Meters(stretch.0 / pace);
        } else {
            at.pos = at.pos.toward(target, covered);
            remaining = Meters(0.0);
        }
        if let Some(step) = step {
            at.storey = step.storey_at(at.pos);
        }
    }
    walked
}

fn plan(world: &World, entity: Entity, goal: StoreyPos) -> Option<Path> {
    let content = world.resource::<Content>();
    let at = standing(world, entity)?;
    let finder = Wayfinder::of(content, world, entity)?;
    plan_on(
        &finder,
        WalkLimits::of(content),
        at,
        world.get::<Path>(entity),
        goal,
    )
}

/// A walk to `goal` by an actor at `at` walking `path`, within the `limits`. A goal the walk
/// already passes keeps the walk as it is up to there; any other is routed afresh from where the
/// actor stands.
fn plan_on(
    finder: &Wayfinder,
    limits: WalkLimits,
    at: StoreyPos,
    path: Option<&Path>,
    goal: StoreyPos,
) -> Option<Path> {
    if !limits.may_head(at.pos, goal.pos) {
        return None;
    }
    let level = |corners: Vec<Pos<Meters>>| Path {
        corners,
        ends_on: goal.storey,
        climbs: false,
    };
    let held = path.filter(|path| path.level_with(goal) && at.storey == goal.storey);
    if let Some(kept) = held.and_then(|path| path.through(at.pos, goal.pos)) {
        return Some(level(kept));
    }
    let field = finder.field(goal.storey);
    if let Some(led_on) = held.and_then(|path| path.amended(&field, at.pos, goal.pos)) {
        return limits.kept(at.pos, led_on).map(level);
    }
    let FoundWay {
        mut corners,
        climbs,
    } = finder.way(at, goal)?;
    corners.reverse();
    limits.kept(at.pos, corners).map(|corners| Path {
        corners,
        ends_on: goal.storey,
        climbs,
    })
}

fn distance_to_segment(a: Pos<Meters>, b: Pos<Meters>, point: Pos<Meters>) -> Meters {
    let along = b - a;
    let length2 = along.square_length();
    let nearest = if length2 < f64::EPSILON {
        a
    } else {
        a + along * ((point - a).dot(along) / length2).clamp(0.0, 1.0)
    };
    nearest.distance(point)
}

fn airborne(world: &World, entity: Entity) -> bool {
    appearance::model_of(world, entity).is_some_and(ActorModel::airborne)
}
