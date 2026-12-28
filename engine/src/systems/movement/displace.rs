//! Taking actors somewhere without their walking there, as a skill decides it: what the move
//! does (over the ground, through the air, or gone from sight between its ends) and how far up
//! and down it may take its mover. The engine works out the rest, the same for every move: which
//! floor, or the ground, at the aimed spot it lands on, what stands in its way, and the edges it
//! comes down off. Only the server decides one. Everyone who sees the actor draws a move from the
//! same record of it, so nothing here is predicted. A move stays in its area and never holds an
//! arrival: the actor is put on its landing as a hop puts it, once the move has run.

use bevy::prelude::Visibility;
use bevy_ecs::prelude::*;
use bevy_math::DVec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::query::{place, placed};
use super::{MoveTarget, Path, RenderPosition, Wayfinder, hop_beside, position};
use crate::core::content::{Content, serial};
use crate::core::geometry::{PlacedShape, Shape, facing_from};
use crate::core::math::{Offset, Pos, Rect};
use crate::core::script::{
    self, Answer, Arrow, Compiler, EffectCall, EffectDef, EffectStep, Expr, FlowKey, NEXT, Reach,
    ReachDef, ScriptFault, Value, ValueType, Vocabulary,
};
use crate::core::time::{UnixMillis, WallClock, server_now, shown_now};
use crate::core::units::Storey;
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, MetersPerSec, Seconds};
use crate::core::vfx::{VfxId, VfxPlay, VfxSite};
use crate::systems::actor::{Actor, Aloft, Hitbox};
use crate::systems::aim::is_character;
use crate::systems::area::ReachEnd;
use crate::systems::area::sky::SkyOver;
use crate::systems::area::vfx::{self, Delivery};
use crate::systems::area::{self, Area, AreaReads};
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
        /// What a climb someone goes up is called where something keeps them from doing it there.
        climb,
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
    super::walk_of(content, world, actor)?
        .walkable(to)
        .then_some(to)
}

/// How far apart the points of a move's line lie that it is tried to land on, and that its line
/// is tested over.
const STEP: Meters = Meters(0.25);

/// The output a script takes when nobody could be moved at all.
pub const BLOCKED: &str = "blocked";

/// The event value a move's `to` and `face` read the actor being taken by.
const MOVED: (&str, ValueType) = ("moved", ValueType::Actor);

/// Takes actors somewhere without their walking there.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Displace {
    /// Who moves: the subject, unless it says otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    /// Where to. Each of several actors is taken to its own reading of it: within it, the event
    /// value `moved` is the actor being taken.
    pub to: Expr,
    pub by: DisplaceWay,
    /// What it faces as it lands: an actor or a point, read as `to` is. The way it went, when
    /// none, and whoever moved it for one that someone else moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Expr>,
    /// A vfx laid over the ground each mover crosses, from where it leaves to where it lands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<Trail>,
    /// Whether the flow goes on only once it has landed.
    #[schemars(extend("default" = true))]
    #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
    pub wait: bool,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
    /// Taken when nobody could be moved at all.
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

impl DisplaceWay {
    /// Whether the move is under way for a while, rather than done at once.
    pub fn takes_time(&self) -> bool {
        !matches!(self.travel, DisplaceTravel::Vanish { seconds, .. } if seconds.is_zero())
    }
}

/// How a move takes its actor there: what it does on the way, and how far over and under where
/// it starts it may come to stand. Which floor, or the ground, at the aimed spot it lands on,
/// what stops it short and the edges it comes down off, the engine works out alike for every
/// move. It lands only where its mover could walk to, on whichever storey.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplaceWay {
    pub travel: DisplaceTravel,
    /// The highest over where it starts it comes to stand: no higher than a step, unless it says.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub up: Meters,
    /// The deepest under where it starts it comes to stand: any depth, unless it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub down: Option<Meters>,
}

/// What a move does between where it starts and where it lands.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DisplaceTravel {
    /// Over what its mover walks on, straight on at `speed` for as far as it can be walked, on
    /// the storey it stands on.
    Ground { speed: MetersPerSec },
    /// Through the air in `seconds`, along an arc `arc` high over the straight line to where it
    /// lands: whatever is built or stands in the arc's way stops it short.
    Air { seconds: Seconds, arc: Meters },
    /// Gone from sight between leaving and arriving, `seconds` later or at once. One that is
    /// `clear` needs the line there clear to its mover's height, and stops short of whatever is
    /// built or stands in it; one that isn't passes anything.
    Vanish {
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "Seconds::is_zero")]
        seconds: Seconds,
        #[schemars(extend("default" = true))]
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
    /// The storey it lands on.
    pub storey: Storey,
}

impl Displacement {
    /// Where the mover's feet are `share` of the way through: what is drawn, and what was tested.
    /// One gone from sight is where it left from until it arrives.
    pub fn at(&self, share: f32) -> DVec3 {
        let share = match (self.unseen, f64::from(share.clamp(0.0, 1.0))) {
            (true, share) => share.floor(),
            (false, share) => share,
        };
        self.from.lerp(self.to, share) + DVec3::Y * arc_over(self.height, share)
    }

    /// Where it lands, on which storey.
    pub fn landing(&self) -> StoreyPos {
        StoreyPos::new(Pos::new(self.to.x, self.to.z), self.storey)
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
pub struct Displaces(pub DisplaceWay);

impl ReachDef for Displaces {}

/// Where a move by `way` from where `mover` stands toward `aim` would land: the farthest point
/// of the line there that its mover could walk to, on the aimed storey where something of it
/// lies there and else on the storey the mover stands on, within the reach up and down `way`
/// gives it. A move over the ground goes on for as long as it can be walked, and so keeps to
/// its storey as a walk does; one through the air or one that needs a clear line stops short
/// of whatever is built or stands in its way. The server lands by it,
/// and the aim draws its marker by it.
pub fn landing(
    world: &World,
    mover: Entity,
    aim: StoreyPos,
    way: &DisplaceWay,
) -> Option<StoreyPos> {
    let content = world.resource::<Content>();
    let area = area::of_in(content, world, mover)?;
    let finder = Wayfinder::of(content, world, mover)?;
    let walk = finder.field(super::storey(world, mover));
    let stands = super::standing(world, mover).filter(|at| walk.walkable(at.pos))?;
    let from = standing(world, mover)?;
    let start = Pos::new(from.x, from.z);
    let reached = walk.reach_around(stands.pos, Rect::from_points([start, aim.pos]));
    let reach = start.distance(aim.pos);
    let steps = (reach.0 / STEP.0).ceil().max(1.0) as usize;
    let stride = reach.0 / steps as f64;
    let point = |step: usize| start.toward(aim.pos, Meters(stride * step as f64));
    let step_up = area.step().0;
    let fits = |at: StoreyPos| {
        let rise = AreaReads::in_world(world, area)
            .height_at(at.pos, at.storey)
            .0
            - from.y;
        finder.field(at.storey).walkable(at.pos)
            && rise <= way.up.0.max(step_up)
            && way.down.is_none_or(|down| -rise <= down.0)
    };
    let walked_to = |at: StoreyPos| {
        if at.storey == stands.storey {
            reached.holds(&walk, at.pos)
        } else {
            super::reaches(world, mover, at)
        }
    };
    let storeys = [aim.storey, stands.storey];
    let storeys = &storeys[..if aim.storey == stands.storey { 1 } else { 2 }];
    match way.travel {
        DisplaceTravel::Ground { .. } => {
            let on = |step: usize| StoreyPos::new(point(step), stands.storey);
            (1..=steps)
                .take_while(|&step| walked_to(on(step)))
                .last()
                .map(on)
        }
        DisplaceTravel::Air { arc, .. } => (1..=steps).rev().find_map(|step| {
            storeys.iter().find_map(|&storey| {
                let at = StoreyPos::new(point(step), storey);
                let landed = AreaReads::in_world(world, area).height_at(at.pos, storey).0;
                let line = Line::over(
                    (content, world),
                    area,
                    [stands.storey, storey],
                    (from.y, landed),
                    (0..=step).map(point),
                );
                (fits(at) && line.clear(LEAP_CLEARS, |share| arc_over(arc, share)) && walked_to(at))
                    .then_some(at)
            })
        }),
        DisplaceTravel::Vanish { clear, .. } => {
            let tall = world
                .get::<Hitbox>(mover)
                .map_or(0.0, |hitbox| hitbox.0.height.0);
            (1..=steps).rev().find_map(|step| {
                storeys.iter().find_map(|&storey| {
                    let at = StoreyPos::new(point(step), storey);
                    let landed = AreaReads::in_world(world, area).height_at(at.pos, storey).0;
                    let seen = !clear
                        || Line::over(
                            (content, world),
                            area,
                            [stands.storey, storey],
                            (from.y, landed),
                            (0..=step).map(point),
                        )
                        .clear(1, |_| tall);
                    (fits(at) && seen && walked_to(at)).then_some(at)
                })
            })
        }
    }
}

/// How many straight stretches a leap's arc is tested as against what is built.
const LEAP_CLEARS: usize = 8;

/// Whether the line of sight between two ends of `area` is clear: nothing built stands in it,
/// and between two ends of one storey nothing standing on that storey is as tall as the line.
pub fn clear_between(world: &World, area: &Area, from: ReachEnd, to: ReachEnd) -> bool {
    let content = world.resource::<Content>();
    if !AreaReads::in_world(world, area).sees(from, to, SkyOver::of(world)) {
        return false;
    }
    if from.at.storey != to.at.storey {
        return true;
    }
    let reach = from.at.pos.distance(to.at.pos);
    let steps = (reach.0 / STEP.0).ceil().max(1.0) as usize;
    let stride = reach.0 / steps as f64;
    let point = |step: usize| from.at.pos.toward(to.at.pos, Meters(stride * step as f64));
    let height = |end: ReachEnd| {
        AreaReads::in_world(world, area)
            .height_at(end.at.pos, end.at.storey)
            .0
    };
    let line = Line::over(
        (content, world),
        area,
        [from.at.storey, to.at.storey],
        (height(from) + from.over.0, height(to)),
        (0..=steps).map(point),
    );
    let rise = to.over.0;
    line.stands_under(|share| rise * share)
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
        AreaReads::in_world(world, area)
            .height_at(at.pos, at.storey)
            .0,
        at.pos.y,
    ))
}

/// Puts every actor whose dash or leap has run on its landing, and goes on with every script that
/// waited for one.
pub fn land(world: &mut World) {
    let now = world.resource::<WallClock>().now;
    let landed: Vec<(Entity, StoreyPos)> = world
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
        let fault = match self.by.travel {
            _ if self.by.up.0 < 0.0 => Some("a move comes up no lower than where it starts"),
            _ if self.by.down.is_some_and(|down| down.0 < 0.0) => {
                Some("a move comes down no higher than where it starts")
            }
            DisplaceTravel::Vanish { seconds, .. } if seconds.0 < 0.0 => {
                Some("a move gone from sight takes time, or none")
            }
            DisplaceTravel::Ground { speed } if speed.0.0 <= 0.0 => {
                Some("a move over the ground covers it at a speed")
            }
            DisplaceTravel::Air { seconds, .. } if seconds.0 <= 0.0 => {
                Some("a move through the air takes time")
            }
            DisplaceTravel::Air { arc, .. } if arc.0 < 0.0 => {
                Some("a move through the air rises, or stays level")
            }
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
                let Some(to) = to(world, &reading).as_place() else {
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
    to: StoreyPos,
    face: Option<Pos<Meters>>,
    trail: Option<Trail>,
    started: UnixMillis,
}

impl Taking {
    /// Starts the move at `started`, and tells when it lands: at once for a blink. None when the mover may not
    /// be moved or the move has nowhere to land.
    fn take(&self, world: &mut World, way: &DisplaceWay) -> Option<UnixMillis> {
        let mover = self.mover;
        if !stat::stands(world, mover) || player::arriving(world, mover) {
            return None;
        }
        if self.by == Some(mover) {
            if let Some(holds) = traits::barring(world, mover, Attempt::Move) {
                let content = world.resource::<Content>().clone();
                let said = messages::of(&content)
                    .movement
                    .held_fast(&*holds.named(&content).0);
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
        let landed = landing(world, mover, self.to, way)?;
        let landing = landed.pos;
        let from = standing(world, mover)?;
        let ground =
            AreaReads::in_world(world, area::of(world, mover)?).height_at(landing, landed.storey);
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
        let (lasts, height, unseen) = match way.travel {
            DisplaceTravel::Vanish { seconds, .. } if seconds.is_zero() => {
                world.entity_mut(mover).remove::<Displacement>();
                hop_beside(world, mover, landed);
                return Some(started);
            }
            DisplaceTravel::Vanish { seconds, .. } => (seconds, Meters(0.0), true),
            DisplaceTravel::Ground { speed } => (
                Seconds((start.distance(landing).0 / speed.0.0) as f32),
                Meters(0.0),
                false,
            ),
            DisplaceTravel::Air { seconds, arc } => (seconds, arc, false),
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
                storey: landed.storey,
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

/// The heights of a line of points over an area, from where a move starts to where it ends:
/// how high it starts and ends, and at each point the tallest of what is stood on and what
/// stands there, on the storey it starts on and on the one it ends on, where that lies there.
struct Line<'a> {
    area: &'a Area,
    sky: SkyOver<'a>,
    start: f64,
    end: f64,
    points: Vec<Pos<Meters>>,
    tops: Vec<f64>,
}

impl<'a> Line<'a> {
    fn over(
        (content, world): (&Content, &'a World),
        area: &'a Area,
        storeys: [Storey; 2],
        (start, end): (f64, f64),
        points: impl Iterator<Item = Pos<Meters>>,
    ) -> Line<'a> {
        let points: Vec<Pos<Meters>> = points.collect();
        let tops = points
            .iter()
            .map(|&at| {
                storeys
                    .into_iter()
                    .filter(|&storey| area.floored(at, storey))
                    .map(|storey| {
                        let ground = AreaReads::in_world(world, area).height_at(at, storey).0;
                        AreaReads::in_world(world, area)
                            .top_over(content, StoreyPos::new(at, storey))
                            .map_or(ground, |top| ground.max(top.0))
                    })
                    .fold(f64::MIN, f64::max)
            })
            .collect();
        Line {
            area,
            sky: SkyOver::of(world),
            start,
            end,
            points,
            tops,
        }
    }

    /// How high the straight line from its start to its end, raised by `rise` at each share of
    /// the way, lies `share` of the way.
    fn high(&self, share: f64, rise: &impl Fn(f64) -> f64) -> f64 {
        self.start + (self.end - self.start) * share + rise(share)
    }

    /// Whether everything that stands between its start and its end stands lower than the
    /// straight line between them raised by `rise` at each share of the way.
    fn stands_under(&self, rise: impl Fn(f64) -> f64) -> bool {
        let last = self.points.len() - 1;
        (1..last).all(|step| self.tops[step] < self.high(step as f64 / last as f64, &rise))
    }

    /// Whether the way from its start to its end, raised by `rise` at each share of it, is
    /// clear: everything standing under it stands lower, and nothing built stands in it, tested
    /// as `stretches` straight stretches.
    fn clear(&self, stretches: usize, rise: impl Fn(f64) -> f64) -> bool {
        let (from, to) = (self.points[0], self.points[self.points.len() - 1]);
        let at = |stretch: usize| {
            let share = stretch as f64 / stretches as f64;
            (from.lerp(to, share), Meters(self.high(share, &rise)))
        };
        self.stands_under(&rise)
            && (0..stretches)
                .all(|stretch| self.area.clear_line(at(stretch), at(stretch + 1), self.sky))
    }
}

/// How high over the straight line between its ends an arc `height` high stands `share` of the
/// way.
fn arc_over(height: Meters, share: f64) -> f64 {
    height.0 * 4.0 * share * (1.0 - share)
}

/// The server's time, as the server keeps it or as a client reckons it.
fn now(world: &World) -> Option<UnixMillis> {
    world
        .get_resource::<WallClock>()
        .map(|clock| clock.now)
        .or_else(|| server_now(world))
}
