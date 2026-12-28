pub mod render;
pub mod steps;
pub mod work;

use crate::core::script::EventDef;
use crate::core::script::RunnerSpec;
use crate::core::script::ValueType;
use crate::core::script::Vocabulary;
use crate::core::script::{
    Arrow, Compiler, EffectCall, EffectDef, EffectStep, Eval, Expr, Fill, NEXT, QueryDef,
    ScriptFault,
};
use crate::core::time;
use bevy_app::App;
use bevy_ecs::entity::MapEntities;
use bevy_ecs::prelude::*;
use bevy_replication::Replicated;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    Content, ContentProblem, GameText, Loading, NameForms, RowCheck, SchemaMark, serial,
};
use crate::core::math::{Pos, Rng};
use crate::core::script::Value;
use crate::core::script::{EventKind, Instances, Owner, RunnerKind};
use crate::core::text::LineText;
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::{MeterPos, Meters, Percent, PlaybackRate, Seconds, Storey};
use crate::systems::actor::playing::{self, Motion};
use crate::systems::actor::{self, Hitbox, Hurt};
use crate::systems::area::prop::does_site;
use crate::systems::area::{AreaId, AreaTag, LaidModule, PropDef, PropId};
use crate::systems::equipment::category::EquipmentCategoryDef;
use crate::systems::equipment::{self, EquipmentPlace};
use crate::systems::item::{
    DropRow, ExchangeRefusal, Inventory, ItemDef, ItemId, ItemStack, merged,
};
use crate::systems::messages::{self, messages};
use crate::systems::mount;
use crate::systems::movement::{self, Bodies, Position, Spot, Spots, position};
use crate::systems::notification;
use crate::systems::player::RequestNeeds;
use crate::systems::player::player_requests;
use crate::systems::reach::{self, Pursuit, ReachAct, ReachTarget};
use crate::systems::stat::{self, StatKind};
use crate::systems::status::Attempt;
use crate::systems::{area, visibility};

use self::work::WorkId;

messages! {
    /// What the game says of working resources.
    pub struct ResourceMessages {
        /// What a player is told working a resource without one of the tools `{tool}` in their
        /// tool slot.
        needs_tool[tool: Line],
        /// What a player is told working a resource as many already work as it has room for.
        no_room,
        /// What a player is told working a resource their bag has no room for the drops of.
        bag_room,
        /// What a player is told as the resource they work or set out for has nothing left.
        ran_out,
        /// What a resource's plate says while it is worked, by `{working}` of the `{room}` that may work it.
        working_of(room: Number, working: Number),
        /// What the hint under the screen says while the player works the resource `{name}`, where the input `{key}` stops the work too.
        working_keyed[key: Line, name: Text],
        /// What the hint under the screen says while the player works the resource `{name}`, where only moving stops the work.
        working_unkeyed(name: Text),
    }
}

pub fn register(app: &mut App) {
    use bevy_replication::{AppMessageExt, AppReplicationExt};
    app.replicate_once::<Resource>()
        .replicate::<Left>()
        .replicate_once::<ResourceAfloat>()
        .replicate::<Working>()
        .add_mapped_client_message::<GatherRequest>()
        .add_client_message::<StopGathering>();
}

/// What a prop gives to whoever works it until nothing is left: how much it holds, how many may work
/// it at once, how long an extraction takes and what it gives. How the work looks and sounds is its
/// labour's to say, and what must be worn for it that of the tools that do it. Its worker's gathering
/// speed is how many times faster than stated an extraction goes, and its gathering efficiency the
/// chance that an extraction rolls its drops again: every whole hundred percent is one more roll
/// every time, and what is left over the chance of another.
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Harvest {
    /// What players read over it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The labour it is worked by, with a tool that does it in the tool slot unless none does.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub work: WorkId,
    /// How often it can be harvested before nothing is left.
    #[schemars(transform = SchemaMark::Count.with(true))]
    pub holds: u32,
    /// How long one harvest takes at a gathering speed of one.
    pub takes: Seconds,
    /// How many may work it at once.
    #[schemars(transform = SchemaMark::Count.with(true))]
    #[schemars(extend("default" = serial::one()))]
    #[serde(default = "serial::one", skip_serializing_if = "serial::is_one")]
    pub at_once: u32,
    /// How far off it is worked from.
    #[schemars(transform = SchemaMark::Blank.with("from beside it"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub reach: Option<Meters>,
    /// Taken from the worker each time a harvest ends, in the exchange that gives the drops,
    /// whatever the drops come to. Work needs them in the bag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub uses_up: Vec<ItemStack>,
    /// Rolled once per harvest, every row. Work needs room in the bag for the most every row can
    /// drop.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub drops: Vec<DropRow>,
}

impl Harvest {
    pub fn check(&self, pointer: &str, check: &mut RowCheck) {
        let at = |field: &str| format!("{pointer}/{field}");
        check.text(at("name"), &self.name, 1, 60);
        check.at_least(at("holds"), self.holds, 1, "harvests");
        check.at_least(at("at_once"), self.at_once, 1, "workers");
        check.some(at("drops"), self.drops.len(), "drops");
        for (index, drop) in self.drops.iter().enumerate() {
            check.at_least(at(&format!("drops/{index}/count")), drop.count, 1, "items");
        }
        check.at_least(at("takes"), self.takes.0, 0.0, "seconds");
        for (index, spent) in self.uses_up.iter().enumerate() {
            check.at_least(
                at(&format!("uses_up/{index}/count")),
                spent.count,
                1,
                "items",
            );
        }
        if let Some(reach) = self.reach {
            check.at_least(at("reach"), reach.0, 0.0, "meters");
        }
    }

    /// How long one extraction takes a worker of gathering speed `speed`.
    pub fn takes_at(&self, speed: f32) -> Seconds {
        Seconds(self.takes.0 / speed.max(f32::EPSILON))
    }

    /// The most one extraction can drop a worker of gathering efficiency `efficiency`, row by row.
    pub fn most_at(&self, efficiency: Percent) -> Vec<ItemStack> {
        let rolls = 1 + (efficiency.0.max(0.0) / 100.0).ceil() as u32;
        self.drops
            .iter()
            .map(|drop| ItemStack::new(drop.item, drop.count.saturating_mul(rolls)))
            .collect()
    }

    /// What one extraction drops a worker of gathering efficiency `efficiency` this time, an item
    /// to a stack.
    pub fn rolled_at(&self, efficiency: Percent, rng: &mut Rng) -> Vec<ItemStack> {
        let whole = efficiency.0.max(0.0) / 100.0;
        let again = Percent(whole.fract() * 100.0).rolled(rng);
        let rolls = 1 + whole.floor() as u32 + u32::from(again);
        let dropped: Vec<ItemStack> = (0..rolls)
            .flat_map(|_| {
                self.drops
                    .iter()
                    .filter_map(|drop| drop.rolled(rng))
                    .collect::<Vec<_>>()
            })
            .collect();
        merged(&dropped)
    }
}

/// Every prop that is harvested lives somewhere, a labour that takes a tool has an item that does it, and
/// every labour's tools have something to work.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let spawned: Vec<PropId> = content
        .ids::<area::AreaDef>()
        .flat_map(|area| area::modules(&content, area))
        .flat_map(|module| -> Box<dyn Iterator<Item = PropId> + '_> {
            match module {
                LaidModule::Spawner(spawner) => Box::new(spawner.resources()),
                LaidModule::Population(lives) => Box::new(lives.population.resources()),
                _ => Box::new(std::iter::empty()),
            }
        })
        .collect();
    let made: Vec<WorkId> = content
        .table::<ItemDef>()
        .rows()
        .filter_map(|item| item.wear(&content)?.work())
        .collect();
    let mut needed: Vec<WorkId> = Vec::new();
    for (id, def) in loading.rows::<PropDef>(&content) {
        let Some(def) = &def.harvest else {
            continue;
        };
        if !spawned.contains(&id) {
            loading.row_warning(
                id,
                "/harvest",
                ContentProblem::new(
                    "never spawned",
                    id.path(&content),
                    "a life of some area that brings it",
                ),
            );
        }
        needed.push(def.work);
        if !def.work.by_hand(&content) && !made.contains(&def.work) {
            loading.row_warning(
                id,
                "/harvest/work",
                ContentProblem::new(
                    "no such tool",
                    def.work.path(&content),
                    "a labour some item is the tool of",
                ),
            );
        }
    }
    for (id, category) in loading.rows::<EquipmentCategoryDef>(&content) {
        if let Some(work) = category.work
            && !needed.contains(&work)
        {
            loading.row_warning(
                id,
                "/work",
                ContentProblem::new(
                    "never needed",
                    work.path(&content),
                    "a labour some resource is worked by",
                ),
            );
        }
    }
}

/// A resource standing in the world.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Resource {
    pub def: PropId,
}

/// What `prop` gives to whoever works it, where it gives anything.
pub fn harvest(content: &Content, prop: PropId) -> Option<&Harvest> {
    prop.get(content).harvest.as_ref()
}

/// How many extractions a standing resource still holds.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Left(pub u32);

/// On a resource that lies on liquid: it stands on the liquid's surface, over the bed below.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceAfloat;

/// On a character working a resource: which, with which tool from its tool slot if any, and when
/// the extraction under way began and completes by the server's clock. It holds one of the
/// resource's places.
#[derive(Component, Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq)]
pub struct Working {
    #[entities]
    pub resource: Entity,
    pub tool: Option<ItemId>,
    pub since: UnixMillis,
    pub until: UnixMillis,
}

/// How many blows a worker had taken as work began; one more ends the work.
#[derive(Component, Clone, Copy)]
struct Unhurt(u32);

/// On a worker, the labour whose move it makes over and over at the work it began.
#[derive(Component, Clone, Copy)]
struct Swing(WorkId);

#[derive(
    JsonSchema, Message, Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq,
)]
pub struct GatherRequest {
    #[entities]
    #[schemars(with = "u64")]
    pub target: Entity,
}

#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct StopGathering;

/// Stands a resource of `def` at `at`, holding all it holds; nothing where it gives nothing.
pub fn spawn(world: &mut World, def: PropId, at: Pos<Meters>, area: AreaId) -> Option<Entity> {
    let content = world.resource::<Content>().clone();
    let row = harvest(&content, def)?;
    let standing = (
        Replicated,
        Position::at(at),
        AreaTag { area },
        Resource { def },
        Left(row.holds),
        Spot {
            area,
            at,
            storey: Storey::GROUND,
        },
        Hitbox(def.get(&content).body(&content)),
        actor::Name {
            name: row.name.to_string(),
        },
    );
    Some(world.spawn(standing).id())
}

/// Whether a resource of `def` has room to stand at `at` in `area`: clear of every resource
/// standing there, by the room each takes.
pub fn room_at(world: &World, def: PropId, at: Pos<Meters>, area: AreaId) -> bool {
    let content = world.resource::<Content>();
    let room = |def: PropId| def.get(content).body(content).radius;
    let own = room(def);
    let widest = content
        .table::<PropDef>()
        .iter()
        .filter(|(_, other)| other.harvest.is_some())
        .map(|(other, _)| room(other))
        .fold(Meters(0.0), |widest, other| Meters(widest.0.max(other.0)));
    world
        .resource::<Spots>()
        .near(area, at, Meters(own.0 + widest.0))
        .all(|(standing, spot)| {
            world
                .get::<Hitbox>(standing)
                .filter(|_| world.get::<Resource>(standing).is_some())
                .is_none_or(|taken| spot.distance(at).0 >= own.0 + taken.0.radius.0)
        })
}

/// How many characters are working `resource`.
pub fn workers(world: &mut World, resource: Entity) -> u32 {
    world
        .query::<&Working>()
        .iter(world)
        .filter(|working| working.resource == resource)
        .count() as u32
}

/// The tool `worker` would work `resource` with, none for one worked by hand; or what stands in
/// the way, told as the game words it.
pub fn workable(
    world: &mut World,
    worker: Entity,
    resource: Entity,
) -> Result<Option<ItemId>, LineText> {
    let content = world.resource::<Content>().clone();
    let messages = &messages::of(&content).resource;
    let standing = world
        .get::<Resource>(resource)
        .zip(world.get::<Left>(resource))
        .filter(|(_, left)| left.0 > 0)
        .map(|(resource, _)| resource.def);
    let Some(row) = standing.and_then(|def| harvest(&content, def)) else {
        return Err(messages.ran_out().into());
    };
    let tool = if row.work.by_hand(&content) {
        None
    } else {
        let worn = equipment::in_slot(world, worker, &EquipmentPlace::Tool).filter(|worn| {
            let wear = worn.get(&content).wear(&content);
            wear.and_then(|wear| wear.work()) == Some(row.work)
        });
        let Some(worn) = worn else {
            return Err(messages.needs_tool(row.work.tools_named(&content)));
        };
        Some(worn)
    };
    let bag = Inventory::of(world, worker);
    if let Err(missing) = bag.clone().exchange(&content, &row.uses_up, &[]) {
        return Err(unpaid(&content, missing));
    }
    let working_it = world
        .get::<Working>(worker)
        .is_some_and(|working| working.resource == resource);
    if !working_it && workers(world, resource) >= row.at_once {
        return Err(messages.no_room().into());
    }
    let efficiency = Percent(stat::effective(
        world,
        worker,
        StatKind::GatheringEfficiency,
    ));
    let mut bag = bag;
    match bag.exchange(&content, &row.uses_up, &row.most_at(efficiency)) {
        Ok(()) => Ok(tool),
        Err(refusal) => Err(unpaid(&content, refusal)),
    }
}

pub fn gather_request(world: &mut World) {
    player_requests::<GatherRequest>(
        world,
        RequestNeeds::Free(Attempt::Gather),
        |world, player, request| {
            let target = request.target;
            if world.get::<Resource>(target).is_none()
                || !visibility::in_sight(world, player, target)
            {
                return Ok(());
            }
            if let Err(why) = workable(world, player, target) {
                notification::error(world, player, why);
                return Ok(());
            }
            stop(world, player);
            reach::intend(world, player, ReachTarget::Actor(target), ReachAct::Gather);
            Ok(())
        },
    );
    player_requests::<StopGathering>(world, RequestNeeds::Nothing, |world, player, _| {
        stop(world, player);
        Ok(())
    });
}

/// Walks every character that set out for a resource into reach of it, and starts the work there.
pub fn gathering(world: &mut World, intents: &mut reach::Intents) {
    for (worker, target) in reach::intending(world, intents, ReachAct::Gather) {
        let Some(reach) = work_reach(world, target) else {
            reach::forget(world, worker);
            continue;
        };
        match reach::pursue(world, worker, reach) {
            Pursuit::Approaching => {}
            Pursuit::Lost => reach::forget(world, worker),
            Pursuit::Arrived => {
                reach::forget(world, worker);
                start(world, worker, target);
            }
        }
    }
}

type Workers = QueryState<(Entity, &'static Working)>;

/// Ends the work of whoever no longer works, then completes the extractions that are due, in the
/// order they came due and then in the order their workers began, so what is left is spent once.
pub fn work(world: &mut World, workers: &mut Workers) {
    let now = world.resource::<WallClock>().now;
    let content = world.resource::<Content>().clone();
    let working: Vec<(Entity, Working)> = workers
        .iter(world)
        .map(|(worker, working)| (worker, *working))
        .collect();
    let mut due: Vec<(UnixMillis, UnixMillis, Entity)> = Vec::new();
    for (worker, working) in working {
        if let Some(why) = interrupted(world, worker, &working) {
            stop(world, worker);
            if let Some(why) = why {
                notification::error(world, worker, why);
            }
            continue;
        }
        if working.until <= now {
            due.push((working.until, working.since, worker));
        }
    }
    due.sort_unstable();
    for (done, _, worker) in due {
        extract(world, &content, worker, done);
    }
}

/// Ends the work `worker` has under way, if any, and the move it makes at it; the extraction under
/// way takes and gives nothing.
pub fn stop(world: &mut World, worker: Entity) {
    let Ok(mut entity) = world.get_entity_mut(worker) else {
        return;
    };
    entity.remove::<(Working, Unhurt)>();
    if let Some(Swing(kind)) = entity.take::<Swing>() {
        let work = kind.get(world.resource::<Content>()).makes.clone();
        playing::cut(world, worker, &Motion::Move(work));
    }
}

/// Has every worker make the move of its work again as the last ends. Run where moves end, ahead
/// of the tick: the tick that tells clients a swing is over then tells them of the next with it,
/// and no body stands between two swings without a move to show.
pub fn swings(world: &mut World, workers: &mut Workers) {
    let working: Vec<Entity> = workers.iter(world).map(|(worker, _)| worker).collect();
    for worker in working {
        swing(world, worker);
    }
}

/// Has a worker make the move of its work once the last has ended, as fast as it gathers and
/// landing with its labour's sound, where its body has a clip for the move with what it
/// holds.
fn swing(world: &mut World, worker: Entity) {
    if playing::playing(world, worker) {
        return;
    }
    let Some(Swing(work)) = world.get::<Swing>(worker).copied() else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let work = work.get(&content);
    let motion = Motion::Move(work.makes.clone());
    if playing::plays(world, worker, &motion) {
        let speed = PlaybackRate(stat::effective(world, worker, StatKind::GatheringSpeed));
        playing::play_at(world, worker, motion, None, speed, work.lands_sound);
    }
}

/// How near a resource its workers stand: within its reach, or against the body of its look
/// where it has none.
fn work_reach(world: &World, resource: Entity) -> Option<Meters> {
    let def = world.get::<Resource>(resource)?.def;
    let body = world.get::<Hitbox>(resource)?.0;
    let beside = Meters(body.radius.0 + world.resource::<Bodies>().spacing().0);
    let row = harvest(world.resource::<Content>(), def)?;
    Some(row.reach.unwrap_or(beside))
}

/// Why an extraction cannot be paid for out of a bag, as the game words it.
fn unpaid(content: &Content, refusal: ExchangeRefusal) -> LineText {
    match refusal {
        ExchangeRefusal::Missing(_) => refusal.line(content),
        ExchangeRefusal::NoRoom { .. } => messages::of(content).resource.bag_room().into(),
    }
}

fn start(world: &mut World, worker: Entity, resource: Entity) {
    let tool = match workable(world, worker, resource) {
        Ok(tool) => tool,
        Err(why) => return notification::error(world, worker, why),
    };
    if let Some(at) = position(world, resource) {
        actor::face_toward(world, worker, at);
    }
    let content = world.resource::<Content>().clone();
    let Some(work) = worked(world, &content, resource).map(|harvest| harvest.work) else {
        return;
    };
    let since = world.resource::<WallClock>().now;
    let blows = world.get::<Hurt>(worker).map_or(0, |hurt| hurt.0);
    world
        .entity_mut(worker)
        .insert((Unhurt(blows), Swing(work)));
    begin(world, worker, resource, tool, since);
    swing(world, worker);
}

/// What the resource standing as `resource` gives.
fn worked<'c>(world: &World, content: &'c Content, resource: Entity) -> Option<&'c Harvest> {
    harvest(content, world.get::<Resource>(resource)?.def)
}

/// Begins an extraction of `resource` at `since`, due as soon as the worker's gathering speed makes
/// it.
fn begin(
    world: &mut World,
    worker: Entity,
    resource: Entity,
    tool: Option<ItemId>,
    since: UnixMillis,
) {
    let content = world.resource::<Content>().clone();
    let Some(harvest) = worked(world, &content, resource) else {
        return;
    };
    let speed = stat::effective(world, worker, StatKind::GatheringSpeed);
    let takes = harvest.takes_at(speed);
    world.entity_mut(worker).insert(Working {
        resource,
        tool,
        since,
        until: since.after(takes),
    });
}

/// Why the work of `worker` is over without its doing, if it is: `Some(None)` where the worker
/// knows already, `Some(Some(_))` with what to tell them.
fn interrupted(world: &mut World, worker: Entity, working: &Working) -> Option<Option<String>> {
    let content = world.resource::<Content>().clone();
    let standing = world
        .get::<Left>(working.resource)
        .is_some_and(|left| left.0 > 0);
    if !standing {
        return Some(Some(messages::of(&content).resource.ran_out().to_owned()));
    }
    let blows = world.get::<Hurt>(worker).map_or(0, |hurt| hurt.0);
    let unhurt = world
        .get::<Unhurt>(worker)
        .is_some_and(|then| then.0 == blows);
    let in_reach = work_reach(world, working.resource)
        .zip(position(world, worker))
        .zip(position(world, working.resource))
        .is_some_and(|((reach, at), resource)| at.distance(resource) <= reach);
    let tool_worn = working.tool.is_none()
        || equipment::in_slot(world, worker, &EquipmentPlace::Tool) == working.tool;
    let busy = movement::moving(world, worker)
        || mount::under_way(world, worker)
        || reach::current(world, worker).is_some();
    (stat::is_dead(world, worker) || !unhurt || !in_reach || !tool_worn || busy).then_some(None)
}

/// Completes the extraction `worker` has under way, which came due at `done`: takes one from the
/// resource, and in one exchange takes what it spends out of the worker's bag and gives its
/// drops, rolled as many times as the worker's efficiency makes it; then begins the next where
/// the worker still can.
fn extract(world: &mut World, content: &Content, worker: Entity, done: UnixMillis) {
    let Some(working) = world.get::<Working>(worker).copied() else {
        return;
    };
    let resource = working.resource;
    let standing = world
        .get::<Resource>(resource)
        .zip(world.get::<Left>(resource))
        .filter(|(_, left)| left.0 > 0)
        .and_then(|(resource, left)| Some((resource.def, harvest(content, resource.def)?, left.0)));
    let Some((def, row, left)) = standing else {
        stop(world, worker);
        let ran_out = messages::of(content).resource.ran_out().to_owned();
        return notification::error(world, worker, ran_out);
    };
    let efficiency = Percent(stat::effective(
        world,
        worker,
        StatKind::GatheringEfficiency,
    ));
    let dropped = world.resource_scope(|_, mut rng: Mut<Rng>| row.rolled_at(efficiency, &mut rng));
    let paid = match world.get_mut::<Inventory>(worker) {
        Some(mut bag) => bag.exchange(content, &row.uses_up, &dropped),
        None => return stop(world, worker),
    };
    if let Err(refusal) = paid {
        stop(world, worker);
        return notification::error(world, worker, unpaid(content, refusal));
    }
    world.entity_mut(resource).insert(Left(left - 1));
    for stack in &dropped {
        raise(
            world,
            def,
            EventKind::of::<Extracted>(),
            Some(worker),
            Some(*stack),
        );
    }
    if left == 1 {
        stop(world, worker);
        run_out(world, content, resource, def, Some(worker));
        return;
    }
    match workable(world, worker, resource) {
        Ok(tool) => begin(world, worker, resource, tool, done),
        Err(why) => {
            stop(world, worker);
            notification::error(world, worker, why);
        }
    }
}

/// The resource has nothing left: its sound plays, its `ran_out` is raised for `by`, who took the
/// last of it, and it is gone.
fn run_out(
    world: &mut World,
    content: &Content,
    resource: Entity,
    def: PropId,
    by: Option<Entity>,
) {
    let work = harvest(content, def).map(|harvest| harvest.work.get(content));
    if let Some(sound) = work.and_then(|work| work.ran_out_sound) {
        notification::play_sound(world, resource, sound);
    }
    raise(world, def, EventKind::of::<RanOut>(), by, None);
    world.despawn(resource);
}

fn raise(
    world: &mut World,
    def: PropId,
    kind: EventKind,
    worker: Option<Entity>,
    stack: Option<ItemStack>,
) {
    let fields = stack.map_or_else(Vec::new, |stack| {
        vec![
            Value::Int(i64::from(stack.item.raw())),
            Value::Int(i64::from(stack.count)),
        ]
    });
    world.resource_mut::<Instances>().raise(
        Owner::Row(RESOURCE_RUNNER, def.raw()),
        kind,
        worker,
        fields,
        move |event| match event.downcast_ref::<Extracted>() {
            Some(Extracted { item }) => {
                item.is_none_or(|item| stack.is_some_and(|stack| stack.item == item))
            }
            None => event.is::<RanOut>(),
        },
    );
}

/// The resources standing within `within` of the point `from`, or of the owner without one, of
/// the kind `resource` alone where one is named.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<Fill<PropId>>,
    pub within: Box<Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Box<Expr>>,
}

impl QueryDef for Resources {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Actors)
    }

    fn reads_subject(&self) -> bool {
        false
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let resource = self
            .resource
            .as_ref()
            .map(|resource| cx.row(resource))
            .transpose()?;
        let within = cx.expr(&self.within, ValueType::Number)?;
        let from = cx.opt_expr(self.from.as_deref(), ValueType::Point)?;
        Ok(Box::new(move |world, cx| {
            let within = Meters(within(world, cx).as_num());
            let from = match &from {
                Some(from) => from(world, cx).as_point(),
                None => cx.owner.and_then(|owner| position(world, owner)),
            };
            let Some(from) = from else {
                return Value::Actors(Vec::new());
            };
            let mut standing = world.try_query::<(Entity, &Resource, &Position)>();
            let found = standing
                .as_mut()
                .map(|standing| {
                    standing
                        .iter(world)
                        .filter(|(_, standing, at)| {
                            resource.is_none_or(|resource| standing.def == resource)
                                && at.pos.distance(from) <= within
                        })
                        .map(|(entity, _, _)| entity)
                        .collect()
                })
                .unwrap_or_default();
            Value::Actors(found)
        }))
    }
}

/// Sets how many extractions each resource of `who` holds. One left with none runs out as the last
/// extraction runs it out: its sound plays, its `ran_out` is raised, and it is gone.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetLeft {
    pub who: Expr,
    pub left: Expr,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for SetLeft {
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = cx.actors(Some(&self.who))?;
        let left = cx.expr(&self.left, ValueType::Integer)?;
        Ok(Box::new(move |world, _, cx| {
            let left = u32::try_from(left(world, cx).as_int()).unwrap_or(0);
            let content = world.resource::<Content>().clone();
            for resource in who(world, cx).as_actors() {
                let Some(def) = world.get::<Resource>(resource).map(|standing| standing.def) else {
                    continue;
                };
                if left == 0 {
                    run_out(world, &content, resource, def, cx.subject);
                } else {
                    world.entity_mut(resource).insert(Left(left));
                }
            }
            EffectStep::Done
        }))
    }
}

/// Brings a worker's tool out into its hands as it begins to work.
pub fn take_out(insert: On<Insert<Working>>, world: &World, mut commands: Commands) {
    equipment::show(world, insert.entity, true, &mut commands);
}

/// Puts a worker's tool away as its work ends, which a worker leaving the world ends too, with no
/// one left to show it.
pub fn put_away(remove: On<Remove<Working>>, world: &World, mut commands: Commands) {
    equipment::show(world, remove.entity, false, &mut commands);
}

pub const RESOURCE_RUNNER: RunnerKind = RunnerKind::new("resource");

/// A stack an extraction drops into its worker's bag: raised once for every stack.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Extracted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
}

/// The resource has nothing left to extract.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct RanOut {}

impl EventDef for Extracted {
    fn owners(&self) -> &'static [RunnerKind] {
        &[RESOURCE_RUNNER]
    }

    fn fields(&self) -> &'static [(&'static str, ValueType)] {
        &[("item", ValueType::Integer), ("count", ValueType::Integer)]
    }
}

impl EventDef for RanOut {
    fn owners(&self) -> &'static [RunnerKind] {
        &[RESOURCE_RUNNER]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    vocabulary
        .runner(
            RESOURCE_RUNNER,
            RunnerSpec::at(does_site, |content, row| {
                Some(harvest(content, row.id::<PropDef>())?.name.to_string())
            })
            .starting_with_world(),
        )
        .event::<Extracted>("extracted")
        .event::<RanOut>("ran_out")
        .query::<Resources>("resources")
        .effect::<SetLeft>("set_left");
}

/// How far through the extraction under way a worker is, from none to all of it.
pub fn progress(world: &World, working: &Working) -> Option<f32> {
    time::server_now(world).map(|now| time::share_done(now, working.since, working.until))
}
