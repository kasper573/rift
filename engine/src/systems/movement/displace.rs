//! Taking actors somewhere without their walking there: a blink, a dash or a leap, as a skill
//! decides it. Only the server decides one. It works out where the move lands, and everyone who
//! sees the actor draws a dash or a leap from the same record of it, so nothing here is predicted.
//! A move stays in its area and never holds an arrival: the actor is put on its landing as a hop
//! puts it, once the move has run.

use bevy::prelude::Visibility;
use bevy_ecs::prelude::*;
use bevy_math::DVec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::query::{place, placed};
use super::{MoveTarget, Path, RenderPosition, hop_beside, position, walk_of};
use crate::core::content::{Content, SchemaMark, serial};
use crate::core::geometry::{PlacedShape, Shape, facing_from};
use crate::core::math::{Offset, Pos, Rect};
use crate::core::script::{
    self, Answer, Arrow, Compiler, EffectCall, EffectDef, EffectStep, Expr, FlowKey, NEXT, Reach,
    ReachDef, ScriptFault, Value, ValueType, Vocabulary,
};
use crate::core::time::{UnixMillis, WallClock, server_now, shown_now};
use crate::core::units::Storey;
use crate::core::units::{MeterPos, Meters, MetersPerSec, Seconds};
use crate::core::vfx::{VfxId, VfxPlay, VfxSite};
use crate::systems::actor::{Actor, Aloft, Hitbox};
use crate::systems::aim::is_character;
use crate::systems::area::sky::SkyOver;
use crate::systems::area::vfx::{self, Delivery};
use crate::systems::area::{self, Area};
use crate::systems::area::{ReachEnd, StoreyPos};
use crate::systems::messages::{self, messages};
use crate::systems::notification::pop::{PopShader, PopSubject};
use crate::systems::notification::{self};
use crate::systems::player::{self};
use crate::systems::skill::query::AimedPoint;
use crate::systems::skill::{SKILL_RUNNER, SkillDef, SkillId};
use crate::systems::stat;
use crate::systems::status::{Attempt, Exemption, traits};

messages! {
    /// What the game says of actors moved about, and of what keeps them from it.
    pub struct MovementMessages {
        /// What refuses a move that has nowhere to land.
        no_room,
        /// What a player is told when a skill of theirs would move them while a status,
        /// `{status}`, keeps them from moving.
        held_fast(status: Text),
        /// What a player is told when the target of what they were doing is no longer there for
        /// them to see.
        target_lost,
    }
}

/// Where a push of `by` carries `actor` from where it stands: none where it stands nowhere, or
/// where no body such as it goes on what lies there.
pub fn carried(world: &World, actor: Entity, by: Offset<Meters>) -> Option<Pos<Meters>> {
    let to = position(world, actor)? + by;
    let content = world.resource::<Content>();
    walk_of(content, world, actor)?.walkable(to).then_some(to)
}

/// How far apart the points of a move's line lie that it is tried to land on, and that its line
/// is tested over.
const STEP: Meters = Meters(0.25);

/// The output a script takes when nobody could be moved at all.
pub const BLOCKED: &str = "blocked";

/// The event value a move's `to` and `face` read the actor being taken by.
const MOVED: (&str, ValueType) = ("moved", ValueType::Actor);

/// Takes actors somewhere without their walking there.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::System.with("movement"))]
pub struct Displace {
    /// Who moves: the subject, unless it says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    /// Where to. Each of several actors is taken to its own reading of it: within it, the event
    /// value `moved` is the actor being taken.
    pub to: Expr,
    pub by: Way,
    /// What it faces as it lands: an actor or a point, read as `to` is. The way it went, when
    /// none, and whoever moved it for one that someone else moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Expr>,
    /// A vfx laid over the ground each mover crosses, from where it leaves to where it lands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<Trail>,
    /// Whether the flow goes on only once it has landed.
    #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
    pub wait: bool,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
    /// Taken when nobody could be moved at all.
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub blocked: Arrow,
}

/// The mark a move leaves on the ground it crosses: a vfx, over a lane `width` wide.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trail {
    pub vfx: VfxId,
    pub width: Meters,
}

impl Way {
    /// Whether the move is under way for a while, rather than done at once.
    pub fn takes_time(&self) -> bool {
        !matches!(self, Way::Blink { seconds, .. } if seconds.is_zero())
    }
}

/// How a move takes its actor there.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Way {
    /// There at once: a hop. `clear` says whether the line there must be clear, and one that
    /// needs it stops in front of whatever stands in its way. One given `seconds` is gone from
    /// sight for that long between leaving and arriving.
    Blink {
        #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
        clear: bool,
        #[serde(default, skip_serializing_if = "Seconds::is_zero")]
        seconds: Seconds,
    },
    /// Over the ground in a straight line, for as far as it can be walked.
    Dash { speed: MetersPerSec },
    /// Through the air, with or without needing a clear line, as a blink.
    Leap {
        seconds: Seconds,
        height: Meters,
        #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
        clear: bool,
    },
}

/// A move under way, as everyone who sees its actor is told it: a dash, a leap, or a blink that
/// takes time. A blink that takes none leaves no record. It goes `from` one point `to` another, in
/// the world's own metres: x east, y up, z south.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Displacement {
    pub from: DVec3,
    pub to: DVec3,
    /// When it began, by the server's clock.
    pub began: UnixMillis,
    pub lasts: Seconds,
    pub height: Meters,
    /// Whether the mover is gone from sight for as long as it lasts, as one blinking is.
    pub unseen: bool,
}

impl Displacement {
    /// Where the mover's feet are `share` of the way through: what is drawn, and what was tested.
    /// One gone from sight is where it left from until it arrives.
    pub fn at(&self, share: f32) -> DVec3 {
        let share = match (self.unseen, f64::from(share.clamp(0.0, 1.0))) {
            (true, share) => share.floor(),
            (false, share) => share,
        };
        self.from.lerp(self.to, share) + DVec3::Y * arc(self.height, share)
    }

    /// Where on the ground it lands.
    pub fn landing(&self) -> Pos<Meters> {
        Pos::new(self.to.x, self.to.z)
    }

    /// How far through it is at `now`.
    pub fn share(&self, now: UnixMillis) -> f32 {
        if self.lasts.0 <= 0.0 {
            return 1.0;
        }
        (now.since(self.began).0 / self.lasts.0).clamp(0.0, 1.0)
    }

    pub fn ends(&self) -> UnixMillis {
        self.began.after(self.lasts)
    }
}

/// A script that takes its subject to the point its skill is aimed at, and how: what an aim shows
/// the landing of before the skill is used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Displaces(pub Way);

impl ReachDef for Displaces {}

/// Where a move by `way` from where `mover` stands toward `to` would land: the farthest point of
/// the line that a walk over the storey it stands on leads to and, when the way needs it,
/// whose own line is clear. A move stays on its mover's storey: it lands on no other floor, and
/// one that needs a clear line stops before a wall, a floor or a roof as before anything else
/// that stands in its way. The server lands by it and the aim draws its marker by it.
pub fn landing(world: &World, mover: Entity, to: Pos<Meters>, way: &Way) -> Option<Pos<Meters>> {
    let content = world.resource::<Content>();
    let area = area::of_in(content, world, mover)?;
    let walk = walk_of(content, world, mover)?;
    let stands = super::standing(world, mover).filter(|at| walk.walkable(at.pos))?;
    let from = standing(world, mover)?;
    let start = Pos::new(from.x, from.z);
    let reached = walk.reach_around(stands.pos, Rect::from_points([start, to]));
    let reach = start.distance(to);
    let steps = (reach.0 / STEP.0).ceil().max(1.0) as usize;
    let stride = reach.0 / steps as f64;
    let point = |step: usize| start.toward(to, Meters(stride * step as f64));
    let lands = |step: usize| reached.holds(&walk, point(step));
    let landed = match *way {
        Way::Dash { .. } => (1..=steps).take_while(|&step| lands(step)).last(),
        Way::Blink { clear: false, .. } | Way::Leap { clear: false, .. } => {
            (1..=steps).rev().find(|&step| lands(step))
        }
        Way::Blink { clear: true, .. } | Way::Leap { clear: true, .. } => {
            let tall = world
                .get::<Hitbox>(mover)
                .map_or(0.0, |hitbox| hitbox.0.height.0);
            let points = (0..=steps).map(point);
            let line = Line::over((content, world), area, stands.storey, from.y, points);
            (1..=steps).rev().find(|&step| {
                lands(step)
                    && match *way {
                        Way::Leap { height, .. } => {
                            line.clear(step, LEAP_CLEARS, |share| arc(height, share))
                        }
                        _ => line.clear(step, 1, |_| tall),
                    }
            })
        }
    };
    landed.map(point)
}

/// How many straight stretches a leap's arc is tested as against what is built.
const LEAP_CLEARS: usize = 8;

/// Whether the line of sight between two ends of `area` is clear: nothing built stands in it,
/// and between two ends of one storey nothing standing on that storey is as tall as the line.
pub fn clear_between(world: &World, area: &Area, from: ReachEnd, to: ReachEnd) -> bool {
    let content = world.resource::<Content>();
    if !area.sees(from, to, SkyOver::of(world)) {
        return false;
    }
    if from.at.storey != to.at.storey {
        return true;
    }
    let reach = from.at.pos.distance(to.at.pos);
    let steps = (reach.0 / STEP.0).ceil().max(1.0) as usize;
    let stride = reach.0 / steps as f64;
    let point = |step: usize| from.at.pos.toward(to.at.pos, Meters(stride * step as f64));
    let start = area.height_at(from.at.pos, from.at.storey).0 + from.over.0;
    let line = Line::over(
        (content, world),
        area,
        from.at.storey,
        start,
        (0..=steps).map(point),
    );
    let rise = to.over.0;
    line.stands_under(steps, |share| rise * share)
}

/// Where the mover's feet are now, in the world's own metres: along the move that is taking it,
/// else on what it stands on, the ground or the floor of its storey.
pub fn standing(world: &World, mover: Entity) -> Option<DVec3> {
    if let (Some(record), Some(now)) = (world.get::<Displacement>(mover), now(world)) {
        return Some(record.at(record.share(now)));
    }
    let at = super::standing(world, mover)?;
    let area = area::of(world, mover)?;
    Some(DVec3::new(
        at.pos.x,
        area.height_at(at.pos, at.storey).0,
        at.pos.y,
    ))
}

/// Puts every actor whose dash or leap has run on its landing, and goes on with every script that
/// waited for one.
pub fn land(world: &mut World) {
    let now = world.resource::<WallClock>().now;
    let landed: Vec<(Entity, Pos<Meters>)> = world
        .query::<(Entity, &Displacement)>()
        .iter(world)
        .filter(|(_, record)| record.ends() <= now)
        .map(|(mover, record)| (mover, record.landing()))
        .collect();
    for (mover, at) in landed {
        world.entity_mut(mover).remove::<Displacement>();
        hop_beside(world, mover, at);
    }
    let arrived: Vec<(Entity, Arrival)> = world
        .query::<(Entity, &Arrival)>()
        .iter(world)
        .filter(|(_, arrival)| arrival.at <= now)
        .map(|(entity, arrival)| (entity, *arrival))
        .collect();
    for (entity, arrival) in arrived {
        world.despawn(entity);
        script::answer_at(world, arrival.flow, Answer::Output(NEXT), arrival.at);
    }
}

/// Draws every actor a move is taking where the move has it at the moment the client is showing,
/// as high as a leap carries it, and not at all while a blink has it gone. The client keeps each
/// record for itself until it has shown its end, which is after the server took its own away.
pub fn draw(world: &mut World) {
    let Some(now) = shown_now(world) else {
        return;
    };
    let told: Vec<(Entity, Displacement)> = world
        .query_filtered::<(Entity, &Displacement), With<RenderPosition>>()
        .iter(world)
        .map(|(mover, record)| (mover, *record))
        .collect();
    for (mover, record) in told {
        if world.get::<Shown>(mover).map(|shown| shown.0) != Some(record) {
            world.entity_mut(mover).insert(Shown(record));
        }
    }
    let shown: Vec<(Entity, Displacement)> = world
        .query::<(Entity, &Shown)>()
        .iter(world)
        .map(|(mover, shown)| (mover, shown.0))
        .collect();
    for (mover, record) in shown {
        let mut mover = world.entity_mut(mover);
        let gone = record.unseen && record.began <= now && now < record.ends();
        let wanted = if gone {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if record.unseen && mover.get::<Visibility>() != Some(&wanted) {
            mover.insert(wanted);
        }
        if record.ends() <= now {
            mover.remove::<Shown>();
            if mover.take::<Flown>().is_some() {
                mover.remove::<Aloft>();
            }
            continue;
        }
        let at = record.at(record.share(now));
        if let Some(mut drawn) = mover.get_mut::<RenderPosition>() {
            drawn.0 = Pos::new(at.x, at.z);
        }
        if record.height.0 > 0.0 {
            mover.insert((Aloft(Meters(at.y)), Flown));
        }
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.effect::<Displace>("displace");
}

impl EffectDef for Displace {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next, BLOCKED => blocked);
    fn pauses(&self) -> bool {
        self.wait && self.by.takes_time()
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        if self.trail.is_some_and(|trail| trail.width.0 <= 0.0) {
            return Err(ScriptFault::new("out of range", "a trail has a width"));
        }
        let fault = match self.by {
            Way::Blink { seconds, .. } if seconds.0 < 0.0 => Some("a blink takes time, or none"),
            Way::Dash { speed } if speed.0.0 <= 0.0 => Some("a dash covers ground at a speed"),
            Way::Leap { seconds, .. } if seconds.0 <= 0.0 => Some("a leap takes time"),
            Way::Leap { height, .. } if height.0 < 0.0 => Some("a leap rises, or stays level"),
            _ => None,
        };
        if let Some(fault) = fault {
            return Err(ScriptFault::new("out of range", fault));
        }
        let who = cx.actors(self.who.as_ref())?;
        let (read, moved) = cx.reading_beside(MOVED, |cx| {
            let to = cx.expr(&self.to, ValueType::Point)?;
            let face = self
                .face
                .as_ref()
                .map(|face| place(cx, "face", face))
                .transpose()?;
            Ok::<_, ScriptFault>((to, face))
        });
        let (to, face) = read?;
        let (way, wait, trail) = (self.by, self.wait, self.trail);
        let skill = cx
            .owner_row()
            .filter(|row| row.kind == SKILL_RUNNER)
            .map(|row| row.id::<SkillDef>());
        Ok(Box::new(move |world, flow, cx| {
            let started = cx.moment(world);
            let mut lands: Option<UnixMillis> = None;
            for mover in who(world, cx).as_actors() {
                let mut reading = cx.clone();
                reading.event.resize(moved, Value::Actor(None));
                reading.event.push(Value::Actor(Some(mover)));
                let Some(to) = to(world, &reading).as_point() else {
                    continue;
                };
                let face = face
                    .as_ref()
                    .and_then(|face| placed(world, &face(world, &reading)));
                let taking = Taking {
                    mover,
                    by: cx.subject,
                    skill,
                    to,
                    face,
                    trail,
                    started,
                };
                if let Some(landed) = taking.take(world, &way) {
                    lands = Some(lands.map_or(landed, |latest| latest.max(landed)));
                }
            }
            let Some(lands) = lands else {
                return EffectStep::Output(BLOCKED);
            };
            if !wait {
                return EffectStep::Done;
            }
            let now = world.resource::<WallClock>().now;
            if lands <= now {
                cx.late = now.since(lands);
                return EffectStep::Done;
            }
            world.spawn(Arrival { flow, at: lands });
            EffectStep::Pause
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        let aimed = matches!(
            &self.to,
            Expr::Query(query) if query.downcast_ref::<AimedPoint>().is_some()
        );
        if self.who.is_none() && aimed {
            vec![Reach::new(Displaces(self.by))]
        } else {
            Vec::new()
        }
    }
}

/// One actor a move takes: toward `to`, as `by`'s doing through `skill`, to face `face` there.
struct Taking {
    mover: Entity,
    by: Option<Entity>,
    skill: Option<SkillId>,
    to: Pos<Meters>,
    face: Option<Pos<Meters>>,
    trail: Option<Trail>,
    started: UnixMillis,
}

impl Taking {
    /// Starts the move at `started`, and tells when it lands: at once for a blink. None when the mover may not
    /// be moved or the move has nowhere to land.
    fn take(&self, world: &mut World, way: &Way) -> Option<UnixMillis> {
        let mover = self.mover;
        if !stat::stands(world, mover) || player::arriving(world, mover) {
            return None;
        }
        if self.by == Some(mover) {
            if let Some(holds) = traits::barring(world, mover, Attempt::Move) {
                let content = world.resource::<Content>().clone();
                let said = messages::of(&content)
                    .movement
                    .held_fast(holds.named(&content).0);
                if is_character(world, mover) {
                    notification::error(world, mover, said);
                }
                return None;
            }
        } else if traits::exempting(world, mover, Exemption::Displacement).is_some() {
            let unmoved = PopSubject::Unmoved(self.skill);
            notification::pop_about(world, mover, "", PopShader::ImmunePop, unmoved);
            return None;
        }
        let landing = landing(world, mover, self.to, way)?;
        let from = standing(world, mover)?;
        let ground = area::of(world, mover)?.height_at(landing, super::storey(world, mover));
        let start = Pos::new(from.x, from.z);
        let facing = match (self.face, self.by) {
            (Some(face), _) => Some(facing_from(landing, face)),
            (None, Some(by)) if by != mover => {
                position(world, by).map(|by| facing_from(landing, by))
            }
            (None, _) => Some(facing_from(start, landing)),
        };
        if let (Some(facing), Some(mut actor)) = (facing, world.get_mut::<Actor>(mover))
            && actor.facing != facing
        {
            actor.facing = facing;
        }
        if let Some(trail) = self.trail {
            let lane = Shape::Line {
                length: start.distance(landing),
                width: trail.width,
            };
            let lane = PlacedShape::from_start(lane, start, facing_from(start, landing));
            let dealt = Delivery {
                dealer: Some(mover),
                struck: None,
                started: Some(self.started),
                on: None,
            };
            vfx::spawn(world, &VfxPlay::of(trail.vfx), VfxSite::Area(lane), dealt);
        }
        let started = self.started;
        let (lasts, height, unseen) = match *way {
            Way::Blink { seconds, .. } if seconds.is_zero() => {
                world.entity_mut(mover).remove::<Displacement>();
                hop_beside(world, mover, landing);
                return Some(started);
            }
            Way::Blink { seconds, .. } => (seconds, Meters(0.0), true),
            Way::Dash { speed } => (
                Seconds((start.distance(landing).0 / speed.0.0) as f32),
                Meters(0.0),
                false,
            ),
            Way::Leap {
                seconds, height, ..
            } => (seconds, height, false),
        };
        world
            .entity_mut(mover)
            .remove::<(MoveTarget, Path)>()
            .insert(Displacement {
                from,
                to: DVec3::new(landing.x, ground.0, landing.y),
                began: started,
                lasts,
                height,
                unseen,
            });
        Some(started.after(lasts))
    }
}

/// A script waiting for those it moved to land, and when the last of them does.
#[derive(Component, Clone, Copy)]
struct Arrival {
    flow: FlowKey,
    at: UnixMillis,
}

/// An actor a leap is drawn carrying over the ground.
#[derive(Component)]
struct Flown;

/// On a client, the move it is showing take an actor.
#[derive(Component)]
struct Shown(Displacement);

/// The heights of a line of points over one storey of an area: what is stood on at each, and
/// the tallest of that and what takes it up there, with how high the line starts.
struct Line<'a> {
    area: &'a Area,
    sky: SkyOver<'a>,
    start: f64,
    points: Vec<Pos<Meters>>,
    ground: Vec<f64>,
    tops: Vec<f64>,
}

impl<'a> Line<'a> {
    fn over(
        (content, world): (&Content, &'a World),
        area: &'a Area,
        storey: Storey,
        start: f64,
        points: impl Iterator<Item = Pos<Meters>>,
    ) -> Line<'a> {
        let points: Vec<Pos<Meters>> = points.collect();
        let (ground, tops) = points
            .iter()
            .map(|&at| {
                let ground = area.height_at(at, storey).0;
                let top = area
                    .top_over(content, StoreyPos::new(at, storey))
                    .map_or(ground, |top| top.0);
                (ground, ground.max(top))
            })
            .unzip();
        Line {
            area,
            sky: SkyOver::of(world),
            start,
            points,
            ground,
            tops,
        }
    }

    /// How high the straight line from the line's start to its point `end`, raised by `rise`
    /// at each share of the way, lies `share` of the way.
    fn high(&self, end: usize, share: f64, rise: &impl Fn(f64) -> f64) -> f64 {
        self.start + (self.ground[end] - self.start) * share + rise(share)
    }

    /// Whether everything that stands between the line's start and its point `end` stands
    /// lower than the straight line between them raised by `rise` at each share of the way.
    fn stands_under(&self, end: usize, rise: impl Fn(f64) -> f64) -> bool {
        (1..end).all(|step| self.tops[step] < self.high(end, step as f64 / end as f64, &rise))
    }

    /// Whether the way from the line's start to its point `end`, raised by `rise` at each
    /// share of it, is clear: everything standing under it stands lower, and nothing built
    /// stands in it, tested as `stretches` straight stretches.
    fn clear(&self, end: usize, stretches: usize, rise: impl Fn(f64) -> f64) -> bool {
        let (from, to) = (self.points[0], self.points[end]);
        let at = |stretch: usize| {
            let share = stretch as f64 / stretches as f64;
            (from.lerp(to, share), Meters(self.high(end, share, &rise)))
        };
        self.stands_under(end, &rise)
            && (0..stretches)
                .all(|stretch| self.area.clear_line(at(stretch), at(stretch + 1), self.sky))
    }
}

/// How high over the straight line between its ends an arc of `height` stands `share` of the way.
fn arc(height: Meters, share: f64) -> f64 {
    height.0 * 4.0 * share * (1.0 - share)
}

/// The server's time, as the server keeps it or as a client reckons it.
fn now(world: &World) -> Option<UnixMillis> {
    world
        .get_resource::<WallClock>()
        .map(|clock| clock.now)
        .or_else(|| server_now(world))
}
