use bevy_ecs::prelude::*;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::IntoStaticStr;

use crate::core::content::Content;
use crate::core::content::SchemaMark;
use crate::core::math::{Pos, Rect, Rng, Size};
use crate::core::par;
use crate::core::script::{
    Answer, Arrow, Compiler, EffectDef, EffectStep, Eval, FlowCx, ScriptFault, Value, ValueType,
};
use crate::core::script::{
    EffectCall, EffectLook, Expr, FlowKey, Instances, Reach, ReachDef, RunnerKind, Vocabulary,
};
use crate::core::tick::{Cached, Planner};
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, Storey};
use crate::systems::actor::{self, Actor};
use crate::systems::aim;
use crate::systems::area::Place;
use crate::systems::area::meant::SaysThing;
use crate::systems::area::{self, AreaTag, WalkReach, object};
use crate::systems::combat::{self, Attackers};
use crate::systems::dialogue::ConversationSession;
use crate::systems::movement::{self, Approach, ApproachPlan, WalkLimits};
use crate::systems::npc::NPC_RUNNER;
use crate::systems::npc::{Home, Npc, Roams};
use crate::systems::stat::Vital;
use crate::systems::{dialogue, reach, skill, stat};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Priority(pub u8);

impl Priority {
    pub const LOWEST: u8 = 1;
    pub const HIGHEST: u8 = 9;

    pub fn checked(priority: u8) -> Result<Priority, ScriptFault> {
        if (Priority::LOWEST..=Priority::HIGHEST).contains(&priority) {
            Ok(Priority(priority))
        } else {
            Err(ScriptFault::new(
                "out of range",
                format!(
                    "a priority {} to {}, not {priority}",
                    Priority::LOWEST,
                    Priority::HIGHEST
                ),
            ))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Wander { leash: Option<Meters> },
    WalkTo { to: Destination, within: Meters },
    Attack { target: Entity, within: Meters },
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum Outcome {
    Next,
    Arrived,
    Blocked,
    Defeated,
    Lost,
    Interrupted,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        self.into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Destination {
    Place(StoreyPos),
    Object(Entity),
    Actor(Entity),
}

#[derive(Component, Default)]
pub struct Body {
    current: Option<Running>,
    waiting: Vec<Running>,
}

#[derive(Clone, Copy, PartialEq)]
struct Running {
    act: Act,
    priority: Priority,
    flow: Option<FlowKey>,
    started: bool,
}

impl Running {
    fn pauses(&self) -> bool {
        matches!(self.act, Act::WalkTo { .. } | Act::Attack { .. })
    }
}

pub fn order(world: &mut World, npc: Entity, act: Act, priority: Priority, flow: Option<FlowKey>) {
    let running = Running {
        act,
        priority,
        flow,
        started: false,
    };
    if flow.is_none() && doing(world, npc, act, priority) {
        return;
    }
    let interrupted = {
        let Some(mut body) = world.get_mut::<Body>(npc) else {
            world.entity_mut(npc).insert(Body {
                current: Some(running),
                waiting: Vec::new(),
            });
            return;
        };
        match body.current {
            Some(current) if current.priority > priority => {
                body.waiting.push(running);
                body.waiting
                    .sort_by_key(|running| std::cmp::Reverse(running.priority));
                return;
            }
            current => {
                body.current = Some(running);
                current
            }
        }
    };
    if let Some(interrupted) = interrupted {
        reach::forget(world, npc);
        answer(world, interrupted, Outcome::Interrupted);
    }
}

pub fn target(world: &World, npc: Entity) -> Option<Entity> {
    match world.get::<Body>(npc)?.current?.act {
        Act::Attack { target, .. } => Some(target),
        _ => None,
    }
}

/// Drives every npc's body on: what each does next is worked out on every core from the world as
/// the tick found it, then done in the order the npcs were found.
#[derive(Default)]
pub struct DriveBodies {
    bodies: Cached<Entity, With<Body>>,
    sessions: Cached<(Entity, &'static ConversationSession), ()>,
    drives: Vec<(Entity, Drive)>,
}

impl Planner for DriveBodies {
    fn prepare(&mut self, world: &mut World) {
        self.bodies.ready(world);
        self.sessions.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let npcs: Vec<Entity> = self.bodies.query(world).iter().collect();
        let mut talking = dialogue::counterparts(self.sessions.query(world).iter());
        talking.sort_unstable();
        self.drives = npcs
            .par_iter()
            .with_min_len(par::grain(world, npcs.len()))
            .filter_map(|&npc| Some((npc, drive_of(world, npc, &talking)?)))
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (npc, drive) in self.drives.drain(..) {
            if !drive.still_current(world, npc) {
                continue;
            }
            match drive {
                Drive::Halt => movement::halt(world, npc),
                Drive::Drop => {
                    let Some(mut body) = world.get_mut::<Body>(npc) else {
                        continue;
                    };
                    let dropped: Vec<Running> = body
                        .current
                        .take()
                        .into_iter()
                        .chain(body.waiting.drain(..))
                        .collect();
                    for running in dropped {
                        answer(world, running, Outcome::Lost);
                    }
                }
                Drive::Start => start_waiting(world, npc),
                Drive::Walk(current, plan) => {
                    let outcome = walk_on(world, npc, current, plan);
                    carry_on(world, npc, current, outcome);
                }
                Drive::Step(current) => {
                    let outcome = step(world, npc, current);
                    carry_on(world, npc, current, outcome);
                }
                Drive::Wander(_, roam) => {
                    if let Some(roam) = roam {
                        wander_to(world, npc, roam);
                    }
                    mark_started(world, npc);
                }
                Drive::Done(current, output) => done(world, npc, current, output),
            }
        }
    }
}

/// Whether the npc's body is on `act` at `priority` already, with no flow waiting on it: an
/// order for the same is nothing new.
pub fn doing(world: &World, npc: Entity, act: Act, priority: Priority) -> bool {
    world
        .get::<Body>(npc)
        .and_then(|body| body.current)
        .is_some_and(|current| {
            !current.pauses() && current.act == act && current.priority == priority
        })
}

/// What an npc's body does this tick, as the tick found it.
enum Drive {
    /// Stands still to talk.
    Halt,
    /// Fallen: every act of its is lost.
    Drop,
    Start,
    /// Steps its current act, which may move it.
    Step(Running),
    /// Walks on toward where its current act leads, as planned from the world as the tick found it.
    Walk(Running, Option<ApproachPlan>),
    /// Sets out on its current act, wandering over the ground it may wander, if there is any.
    Wander(Running, Option<Roam>),
    /// Its current act came to an end on its own.
    Done(Running, Outcome),
}

impl Drive {
    /// Whether the act the drive was worked out for is still the npc's current one. Drives are
    /// worked out from the world as the tick found it, and an order made since in the same tick
    /// replaces the act: the drive is then left for the next tick to work out anew, so it never
    /// ends or moves an act it wasn't worked out for. A wander isn't set out on while the body
    /// plays a motion either, which the walk would cut short.
    fn still_current(&self, world: &World, npc: Entity) -> bool {
        match self {
            Drive::Step(running) | Drive::Walk(running, _) | Drive::Done(running, _) => {
                world.get::<Body>(npc).and_then(|body| body.current) == Some(*running)
            }
            Drive::Wander(running, _) => {
                world.get::<Body>(npc).and_then(|body| body.current) == Some(*running)
                    && !actor::playing::playing(world, npc)
            }
            Drive::Halt | Drive::Drop | Drive::Start => true,
        }
    }
}

fn drive_of(world: &World, npc: Entity, talking: &[Entity]) -> Option<Drive> {
    if talking.binary_search(&npc).is_ok() {
        return movement::moving(world, npc).then_some(Drive::Halt);
    }
    let body = world.get::<Body>(npc)?;
    if stat::is_dead(world, npc) {
        return (body.current.is_some() || !body.waiting.is_empty()).then_some(Drive::Drop);
    }
    let Some(current) = body.current else {
        return (!body.waiting.is_empty()).then_some(Drive::Start);
    };
    Some(match current.act {
        Act::Wander { .. } if current.started => {
            if movement::moving(world, npc) {
                return None;
            }
            Drive::Done(current, Outcome::Next)
        }
        Act::Wander { .. } if actor::playing::playing(world, npc) => return None,
        Act::Wander { leash } => Drive::Wander(current, wander_ground(world, npc, leash)),
        Act::WalkTo { to, within } => Drive::Walk(
            current,
            destination(world, npc, to, within)
                .map(|aim| ApproachPlan::of(world, npc, aim, within)),
        ),
        Act::Attack { .. } | Act::Stop => Drive::Step(current),
    })
}

/// The ground a wander may lead an npc over: the part of where it roams that lies `near`, no
/// farther than a walk may be headed from where it stands, no farther than the leash from where
/// it is leashed to, and what a walk leads it to there. However wide it roams, a wander asks
/// only of the ground around it.
struct Roam {
    near: Rect<Meters>,
    leashed: Option<(Pos<Meters>, Meters)>,
    from: Pos<Meters>,
    headed: Meters,
    /// The storey it wanders on: its home's, where it has one.
    storey: Storey,
    reached: WalkReach,
}

/// The ground a wander may lead over: within the leash of the npc's home, within the range it
/// roams, or within the leash of where it stands when it has neither. The leash is the wander's
/// own, else the npc's.
fn wander_ground(world: &World, npc: Entity, leash: Option<Meters>) -> Option<Roam> {
    let content = world.resource::<Content>();
    let (stands, body) = (movement::standing(world, npc)?, world.get::<Npc>(npc)?);
    let at = stands.pos;
    let leash = leash.unwrap_or(body.def.get(content).leash);
    let home = world.get::<Home>(npc).map(|home| home.0);
    let roams = world.get::<Roams>(npc).map(|roams| roams.0);
    let around = |center: Pos<Meters>, reach: Meters| {
        Rect::new(center, Size::zero()).inflate(reach.0, reach.0)
    };
    let (bounds, leashed) = match (home, roams) {
        (Some(home), _) => (around(home.pos, leash), Some((home.pos, leash))),
        (None, Some(roams)) => (roams, None),
        (None, None) => (around(at, leash), Some((at, leash))),
    };
    let headed = WalkLimits::of(content).destination_radius;
    let near = bounds
        .intersection(&around(at, headed))
        .unwrap_or(Rect::new(at, Size::zero()));
    // Off the storey it lives on, it wanders back onto it: over the ground a walk leads over
    // from its home.
    let from = home
        .filter(|home| home.storey != stands.storey)
        .unwrap_or(stands);
    let walk = movement::walk_on(content, world, npc, from.storey)?;
    walk.walkable(from.pos).then(|| Roam {
        near,
        leashed,
        from: at,
        headed,
        storey: from.storey,
        reached: walk.reach_around(from.pos, near),
    })
}

/// Sends the npc wandering to a free spot of `roam`.
fn wander_to(world: &mut World, npc: Entity, roam: Roam) {
    let goal = world.resource_scope(|world, mut rng: Mut<Rng>| {
        let walk = movement::walk_on(world.resource::<Content>(), world, npc, roam.storey)?;
        walk.random_point_within(&mut rng, roam.near, |spot| {
            roam.leashed
                .is_none_or(|(center, leash)| center.distance(spot) <= leash)
                && roam.from.distance(spot) <= roam.headed
                && roam.reached.holds(&walk, spot)
                && movement::crowding(world, npc, StoreyPos::new(spot, roam.storey)) == 0
        })
    });
    if let Some(goal) = goal {
        movement::goto(world, npc, StoreyPos::new(goal, roam.storey));
    }
}

/// Ends the npc's current act with its outcome, and takes up the next waiting.
fn carry_on(world: &mut World, npc: Entity, current: Running, outcome: Option<Outcome>) {
    if !current.started {
        mark_started(world, npc);
    }
    if let Some(output) = outcome {
        done(world, npc, current, output);
    }
}

fn mark_started(world: &mut World, npc: Entity) {
    if let Some(mut body) = world.get_mut::<Body>(npc)
        && let Some(running) = body.current.as_mut()
    {
        running.started = true;
    }
}

fn done(world: &mut World, npc: Entity, current: Running, output: Outcome) {
    reach::forget(world, npc);
    if let Some(mut body) = world.get_mut::<Body>(npc) {
        body.current = None;
    }
    answer(world, current, output);
    start_waiting(world, npc);
}

fn start_waiting(world: &mut World, npc: Entity) {
    let Some(mut body) = world.get_mut::<Body>(npc) else {
        return;
    };
    if body.current.is_none() && !body.waiting.is_empty() {
        body.current = Some(body.waiting.remove(0));
    }
}

fn answer(world: &mut World, running: Running, outcome: Outcome) {
    if running.pauses()
        && let Some(flow) = running.flow
    {
        world
            .resource_mut::<Instances>()
            .answer(flow, Answer::Output(outcome.name()));
    }
}

fn step(world: &mut World, npc: Entity, running: Running) -> Option<Outcome> {
    match running.act {
        Act::Stop => {
            movement::halt(world, npc);
            Some(Outcome::Next)
        }
        Act::Wander { .. } | Act::WalkTo { .. } => {
            (!movement::moving(world, npc)).then_some(Outcome::Next)
        }
        Act::Attack { target, within } => {
            if world.get_entity(target).is_err() || stat::is_dead(world, target) {
                return Some(Outcome::Defeated);
            }
            let Some(skill) = world
                .get::<Npc>(npc)
                .and_then(|body| body.def.get(world.resource::<Content>()).basic_attack)
            else {
                return Some(Outcome::Lost);
            };
            let intent = reach::current(world, npc);
            let casting = intent.is_some_and(|intent| {
                intent.target.actor() == Some(target) && intent.cast() == Some(skill)
            });
            // A skill its script set it to use comes before its next swing, and is seen through:
            // coming for the target again would cut what the skill still has it doing.
            let using_another = intent
                .and_then(|intent| intent.cast())
                .is_some_and(|cast| cast != skill)
                || skill::in_use(world, npc);
            if !casting
                && !using_another
                && skill::cast(
                    world,
                    npc,
                    skill,
                    skill::CastAim::Actor(target),
                    skill::CastWay::Repeated,
                )
                .is_err()
            {
                return Some(Outcome::Lost);
            }
            let lost = (|| {
                let there = movement::position(world, target)?;
                let sheltered = area::wild(world, npc)
                    && area::of(world, npc).is_some_and(|area| area.safe(there));
                Some(
                    !reach::pursuable(world, npc, target)
                        || reach::apart(world, npc, target)? > within
                        || sheltered,
                )
            })()
            .unwrap_or(true);
            if lost {
                return Some(Outcome::Lost);
            }
            None
        }
    }
}

/// A strike of `npc`'s found no spot in reach of `target` that a way leads it to. Where that is
/// the one it fights, standing on another storey than it or up a climb, it can neither come for
/// them nor answer along a line: it gives the fight up and recovers, so nobody wears it down
/// from where it cannot answer. It recovers from nothing while someone it can answer fights it
/// too. Whoever it cannot reach on the storey it stands on, it deals with as it ever did.
pub fn unanswered(world: &mut World, npc: Entity, target: Entity) {
    let Some(current) = world.get::<Body>(npc).and_then(|body| body.current) else {
        return;
    };
    let Act::Attack {
        target: fought,
        within,
    } = current.act
    else {
        return;
    };
    if fought != target || level_with(world, npc, target) {
        return;
    }
    if !answers_another(world, npc, target, within) {
        for vital in Vital::BOTH {
            stat::refill(world, npc, vital);
        }
    }
    done(world, npc, current, Outcome::Lost);
}

/// Whether two actors stand on one storey, neither up a climb: what reaches from one to the
/// other does so over a floor.
fn level_with(world: &World, one: Entity, other: Entity) -> bool {
    let (Some(at), Some(there), Some(area)) = (
        movement::standing(world, one),
        movement::standing(world, other),
        area::of(world, one),
    ) else {
        return true;
    };
    at.storey == there.storey && area.rise_under(at).is_none() && area.rise_under(there).is_none()
}

/// Whether someone other than `target` is fighting `npc` from where it can answer them: one
/// of those who struck it, still in the fight within `within` of it, whom it stands level with
/// or has a spot to strike from that a way leads it to.
fn answers_another(world: &World, npc: Entity, target: Entity, within: Meters) -> bool {
    let Some(attackers) = world.get::<Attackers>(npc) else {
        return false;
    };
    let range = world
        .get::<Npc>(npc)
        .and_then(|body| body.def.get(world.resource::<Content>()).basic_attack)
        .and_then(|skill| skill::range_of(world, npc, skill, skill::rank_of(world, npc, skill)));
    attackers.ids.iter().any(|&other| {
        other != target
            && combat::in_combat(world, other)
            && reach::pursuable(world, npc, other)
            && reach::apart(world, npc, other).is_some_and(|apart| apart <= within)
            && (level_with(world, npc, other)
                || range.is_some_and(|range| {
                    !ApproachPlan::of(world, npc, movement::Aim::Actor(other), range).hopeless()
                }))
    })
}

fn walk_on(
    world: &mut World,
    npc: Entity,
    running: Running,
    plan: Option<ApproachPlan>,
) -> Option<Outcome> {
    let Some(plan) = plan else {
        return Some(Outcome::Blocked);
    };
    match plan.apply(world, npc) {
        Approach::Arrived => Some(Outcome::Arrived),
        Approach::Unreachable => Some(Outcome::Blocked),
        Approach::Approaching => {
            (running.started && !movement::moving(world, npc)).then_some(Outcome::Blocked)
        }
    }
}

/// A place or object stood on by others is walked to beside them instead.
fn destination(
    world: &World,
    npc: Entity,
    to: Destination,
    within: Meters,
) -> Option<movement::Aim> {
    let spot = match to {
        Destination::Place(at) => at,
        Destination::Object(object) => StoreyPos::new(
            object::shape_of(world, object)?.center(),
            movement::storey(world, object),
        ),
        Destination::Actor(actor) => {
            let there = !stat::is_dead(world, actor) && area::same_area(world, npc, actor);
            return there.then_some(movement::Aim::Actor(actor));
        }
    };
    Some(movement::Aim::Point(movement::vacant_near(
        world, npc, spot, within,
    )))
}

/// Walks to a random spot within `leash` of the npc's home, the npc's own leash when none is
/// given, or wherever it roams.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc body"))]
pub struct Wander {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Value.with("number"))]
    pub leash: Option<Expr>,
    #[schemars(extend("minimum" = Priority::LOWEST, "maximum" = Priority::HIGHEST))]
    pub priority: u8,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Walks to a place, an object or an actor.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc body"))]
pub struct WalkTo {
    pub to: WalkTarget,
    #[schemars(extend("default" = 1.0))]
    pub within: Expr,
    #[schemars(extend("minimum" = Priority::LOWEST, "maximum" = Priority::HIGHEST))]
    pub priority: u8,
    /// Taken on getting there.
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub arrived: Arrow,
    /// Taken when no way leads there.
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub blocked: Arrow,
    /// Taken when another act of at least its priority takes the body.
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub interrupted: Arrow,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WalkTarget {
    #[schemars(title = "A place")]
    Place(Place),
    #[schemars(title = "An object")]
    Object(String),
    #[schemars(extend("default" = {"type": "subject"}))]
    Actor(Expr),
}

/// Chases and swings at a target.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc body"))]
pub struct Attack {
    #[schemars(extend("default" = {"type": "subject"}))]
    pub target: Expr,
    #[schemars(extend("default" = 1.5))]
    pub within: Expr,
    #[schemars(extend("minimum" = Priority::LOWEST, "maximum" = Priority::HIGHEST))]
    pub priority: u8,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub defeated: Arrow,
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub lost: Arrow,
    /// Taken when another act of at least its priority takes the body.
    #[schemars(transform = SchemaMark::Fails.with(true))]
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub interrupted: Arrow,
}

/// Interrupts the body.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc body"))]
pub struct Stop {
    #[schemars(extend("minimum" = Priority::LOWEST, "maximum" = Priority::HIGHEST))]
    pub priority: u8,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// Turns an actor toward a place, an actor or a point: the owner when it is an actor such as an
/// npc, else the subject, unless `who` names someone.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("actor"))]
pub struct FaceToward {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("examples" = [{"type": "subject"}]))]
    pub who: Option<Expr>,
    pub toward: FaceTarget,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FaceTarget {
    #[schemars(title = "A place")]
    Place(Place),
    #[schemars(extend("default" = {"type": "subject"}))]
    Actor(Expr),
}

type Aimed<T> = Box<dyn Fn(&World, &FlowCx) -> Option<T> + Send + Sync>;

impl EffectDef for Wander {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(Outcome::Next.name() => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let priority = Priority::checked(self.priority)?;
        let leash = cx.opt_expr(self.leash.as_ref(), ValueType::Number)?;
        Ok(Box::new(move |world, _, cx| {
            let leash = leash
                .as_ref()
                .map(|leash| Meters(leash(world, cx).as_num()));
            if let Some(npc) = cx.owner {
                order(world, npc, Act::Wander { leash }, priority, None);
            }
            EffectStep::Done
        }))
    }
    fn look<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Option<EffectLook>, ScriptFault> {
        let priority = Priority::checked(self.priority)?;
        let leash = cx.opt_expr(self.leash.as_ref(), ValueType::Number)?;
        Ok(Some(Box::new(move |world, _, cx| {
            let leash = leash
                .as_ref()
                .map(|leash| Meters(leash(world, cx).as_num()));
            let npc = cx.owner?;
            doing(world, npc, Act::Wander { leash }, priority).then_some(EffectStep::Done)
        })))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Walks)]
    }
}

impl EffectDef for WalkTo {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(Outcome::Arrived.name() => arrived, Outcome::Blocked.name() => blocked, Outcome::Interrupted.name() => interrupted);
    fn pauses(&self) -> bool {
        true
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let priority = Priority::checked(self.priority)?;
        let within = cx.expr(&self.within, ValueType::Number)?;
        let to: Aimed<Destination> = match &self.to {
            WalkTarget::Place(place) => {
                let at = place.stands();
                Box::new(move |_, _| Some(Destination::Place(at)))
            }
            WalkTarget::Object(name) => {
                cx.reaching(Reach::new(SaysThing(name.clone())));
                let name = name.clone();
                Box::new(move |world, cx| {
                    let area = cx.owner.and_then(|npc| world.get::<AreaTag>(npc))?.area;
                    object::named(world, area, &name, cx.owner).map(Destination::Object)
                })
            }
            WalkTarget::Actor(actor) => {
                let actor: Eval = cx.expr(actor, ValueType::Actor)?;
                Box::new(move |world, cx| aim::actor(world, cx, &actor).map(Destination::Actor))
            }
        };
        Ok(Box::new(move |world, flow, cx| {
            let Some(npc) = cx.owner else {
                return EffectStep::Output(Outcome::Blocked.name());
            };
            let Some(to) = to(world, cx) else {
                return EffectStep::Output(Outcome::Blocked.name());
            };
            let within = Meters(within(world, cx).as_num());
            order(world, npc, Act::WalkTo { to, within }, priority, Some(flow));
            EffectStep::Pause
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Walks)]
    }
}

impl EffectDef for Attack {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(Outcome::Defeated.name() => defeated, Outcome::Lost.name() => lost, Outcome::Interrupted.name() => interrupted);
    fn pauses(&self) -> bool {
        true
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let priority = Priority::checked(self.priority)?;
        let target = cx.expr(&self.target, ValueType::Actor)?;
        let within = cx.expr(&self.within, ValueType::Number)?;
        Ok(Box::new(move |world, flow, cx| {
            let Some(npc) = cx.owner else {
                return EffectStep::Output(Outcome::Lost.name());
            };
            let Some(target) = aim::actor(world, cx, &target) else {
                return EffectStep::Output(Outcome::Lost.name());
            };
            let within = Meters(within(world, cx).as_num());
            order(
                world,
                npc,
                Act::Attack { target, within },
                priority,
                Some(flow),
            );
            EffectStep::Pause
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Targets)]
    }
}

impl EffectDef for Stop {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(Outcome::Next.name() => next);
    fn compile(&self, _cx: &mut Compiler) -> Result<EffectCall, ScriptFault> {
        let priority = Priority::checked(self.priority)?;
        Ok(Box::new(move |world, _, cx| {
            if let Some(npc) = cx.owner {
                order(world, npc, Act::Stop, priority, None);
            }
            EffectStep::Done
        }))
    }
    fn look(&self, _cx: &mut Compiler) -> Result<Option<EffectLook>, ScriptFault> {
        let priority = Priority::checked(self.priority)?;
        Ok(Some(Box::new(move |world, _, cx| {
            let npc = cx.owner?;
            doing(world, npc, Act::Stop, priority).then_some(EffectStep::Done)
        })))
    }
}

impl EffectDef for FaceToward {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(Outcome::Next.name() => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let toward: Aimed<Pos<Meters>> = match &self.toward {
            FaceTarget::Place(place) => {
                let at = place.at;
                Box::new(move |_, _| Some(at))
            }
            FaceTarget::Actor(target) => {
                let (target, ty) = cx.typed(target)?;
                if !matches!(ty, ValueType::Actor | ValueType::Point) {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("toward is {}, expected an actor or a point", ty.name()),
                    ));
                }
                Box::new(move |world, cx| match target(world, cx) {
                    Value::Actor(Some(who)) => movement::position(world, who),
                    Value::Point(point) => point.map(|point| point.pos),
                    _ => None,
                })
            }
        };
        let who = self
            .who
            .as_ref()
            .map(|who| cx.expr(who, ValueType::Actor))
            .transpose()?;
        Ok(Box::new(move |world, _, cx| {
            let turning = match &who {
                Some(who) => aim::actor(world, cx, who),
                None => cx
                    .owner
                    .filter(|owner| world.get::<Actor>(*owner).is_some())
                    .or(cx.subject),
            };
            if let (Some(turning), Some(at)) = (turning, toward(world, cx)) {
                actor::face_toward(world, turning, at);
            }
            EffectStep::Done
        }))
    }
}

/// A script that may make an npc walk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walks;

impl ReachDef for Walks {}

/// A script that may make an npc go for a target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Targets;

impl ReachDef for Targets {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .effect::<Wander>("wander")
        .effect::<WalkTo>("walk_to")
        .effect::<Attack>("attack")
        .effect::<Stop>("stop")
        .effect::<FaceToward>("face");
}
