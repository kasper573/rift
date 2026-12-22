//! The ground near characters is all a world holds of its area, chunk by chunk: where bodies walk
//! on a chunk is worked out as a character comes within reach of it, what the area's scene places
//! on it comes to life then, and all of that goes again once every character has left. A land
//! costs only what its characters are near, however much of it there is and however far they
//! have roamed.

use std::collections::{HashMap, HashSet, VecDeque};

pub use client::{ClientHeldGroundPlugin, held_around_me, hold_ground_around_me};

use bevy_ecs::prelude::*;
use rayon::prelude::*;

use crate::core::aged::AgedHold;
use crate::core::chunk::{CHUNK_SIDE, Chunk, ChunkIndex, ChunkSpan};
use crate::core::content::Content;
use crate::core::jobs::Handoff;
use crate::core::math::{Pos, Rect, Size};
use crate::core::par::{self, BesideJob};
use crate::core::units::Meters;
use crate::systems::area::spawnable::SpawnedObject;
use crate::systems::area::{Area, AreaModule};
use crate::systems::movement::WalkLimits;
use crate::systems::npc::{self, Npc};
use crate::systems::population::{Inhabits, LivedOnChunk};
use crate::systems::sleep::Sleep;
use crate::systems::spawner::{Spawned, SpawnerAt};
use crate::systems::{WorldArea, area, population, sleep, spawner, visibility};

mod client;

/// The chunks a world holds of its area, and what of them is alive.
#[derive(Resource)]
pub struct HeldGround {
    reach: Meters,
    /// The chunks characters stand in and something waits to arrive at, as of the last time the
    /// ground was asked for, sorted, each once.
    anchors: Vec<Chunk>,
    /// Where something waits to arrive since then.
    asked: Vec<Pos<Meters>>,
    /// Whether all of the area is held, whoever stands where.
    whole: bool,
    /// How many of those each chunk is kept for: the chunks within reach of one, and a chunk
    /// farther, so a character pacing over the edge of a chunk lets nothing go.
    kept: HashMap<Chunk, u32>,
    /// The chunks to hold that no hold has taken up yet, in the order they were asked for, some
    /// of them maybe let go since.
    fresh: VecDeque<Chunk>,
    queued: HashSet<Chunk>,
    /// The hold under way, which ends with its chunks, nearest a character first.
    holding: Option<BesideJob<Vec<Hold>>>,
    taken: HashSet<Chunk>,
    /// The chunks held, each with its ground: where bodies walk on it and how it lies stay at
    /// hand for as long as the chunk is held, however long nobody asks.
    held: HashMap<Chunk, AgedHold>,
    /// What the ground of each chunk held offers the populations, until they come to live on it.
    offered: HashMap<Chunk, LivedOnChunk>,
    /// How many of the things each chunk brings to life have come to life.
    alive: HashMap<Chunk, u32>,
    /// The chunks held that not all of their things have come to life on.
    unwoken: HashSet<Chunk>,
    waking: VecDeque<Chunk>,
    /// The chunks let go that what stands on them is still to be taken from.
    leaving: VecDeque<Chunk>,
}

impl HeldGround {
    pub fn of(content: &Content) -> HeldGround {
        HeldGround {
            reach: held_reach(content),
            anchors: Vec::new(),
            asked: Vec::new(),
            whole: false,
            kept: HashMap::new(),
            fresh: VecDeque::new(),
            queued: HashSet::new(),
            holding: None,
            taken: HashSet::new(),
            held: HashMap::new(),
            offered: HashMap::new(),
            alive: HashMap::new(),
            unwoken: HashSet::new(),
            waking: VecDeque::new(),
            leaving: VecDeque::new(),
        }
    }

    /// How many chunks the world holds.
    pub fn held(&self) -> usize {
        self.held.len()
    }

    fn alive_at(&self, chunk: Chunk) -> bool {
        self.held.contains_key(&chunk) && !self.unwoken.contains(&chunk)
    }
}

/// Holds the chunks within reach of every character and of every place something waits to arrive
/// at, and lets go of the rest. Where bodies walk on the chunks to hold is worked out beside the
/// tick, which goes on meanwhile, and taken up as the world's [`Handoff`] says; what stands on them
/// then comes to life, and what stands on those let go is taken away, a fixed amount of work a tick,
/// so ground coming and going never makes a tick long. Players walk far slower than ground is held,
/// and it is held as far past them as anything awake stands and a walk is headed, so they never
/// reach its edge, and nothing awake stands on ground let go. Runs after the sleep settles.
pub fn settle(world: &mut World) {
    let stood = world.resource::<Sleep>().stood().to_vec();
    follow(world, stood);
    let waiting = Handoff::of(world) == Handoff::NextFrame;
    take_up(world, waiting);
    let most = work_a_tick(world, WORK_A_TICK);
    work(world, most as u32);
}

/// Whether the ground within reach of the world's characters, and of every place something waits
/// to arrive at, is held and alive.
pub fn settled(world: &World) -> bool {
    let held_ground = world.resource::<HeldGround>();
    held_ground.holding.is_none()
        && held_ground.fresh.is_empty()
        && held_ground.unwoken.is_empty()
        && !spawner::owes(world)
        && !population::owes(world)
}

/// Whether the ground within reach of `at` is held and alive, for something to arrive there.
/// Asking keeps it held until the next tick, and holds it where it isn't: the arrival asks again
/// each tick until it is, and from then on stands there.
pub fn ground_held(world: &mut World, at: Pos<Meters>) -> bool {
    let bounds = ground(world);
    let mut held_ground = world.resource_mut::<HeldGround>();
    let reach = held_ground.reach;
    let alive = within(bounds, Chunk::at(at), reach).all(|chunk| held_ground.alive_at(chunk));
    if !held_ground.asked.contains(&at) {
        held_ground.asked.push(at);
    }
    // What is due in the arrival's sight stands before it does, so nothing comes to be before
    // its eyes.
    let sight = visibility::sight(world);
    alive
        && !Chunk::around(at, sight)
            .any(|chunk| spawner::owes_on(world, chunk) || population::owes_on(world, chunk))
}

/// Whether the world holds all the ground of `bounds`, alive.
pub fn holds(world: &World, bounds: Rect<Meters>) -> bool {
    let held_ground = world.resource::<HeldGround>();
    ChunkSpan::holding(bounds)
        .chunks()
        .all(|chunk| held_ground.alive_at(chunk))
}

/// Holds at once, besides what is held, the ground around every place something waits to arrive
/// at: what a world stepped by hand, as a test's is, asks for to put an arrival down in the step
/// it arrives in.
pub fn hold_asked_at_once(world: &mut World) {
    if world.resource::<HeldGround>().asked.is_empty() {
        return;
    }
    let standing = world.resource::<HeldGround>().anchors.clone();
    follow(world, standing);
    hold_at_once(world);
}

/// Holds every chunk of the area and brings all of it to life: what a world small enough to hold
/// whole asks for, as a test's does.
pub fn hold_whole(world: &mut World) {
    let bounds = ground(world);
    let mut held_ground = world.resource_mut::<HeldGround>();
    if !held_ground.whole {
        held_ground.whole = true;
        for chunk in ChunkSpan::holding(bounds).chunks() {
            held_ground.keep(chunk);
            held_ground.ask(chunk);
        }
    }
    hold_at_once(world);
}

/// How much of what ground coming and going asks for a tick does, at the `least`: as much
/// again for every [`STOOD_A_SHARE`] chunks characters stand in, as that much more ground comes
/// and goes in a world they stand all over. The work is bounded each tick, so ground coming
/// and going never makes a tick long, and keeps up however many they are.
pub fn work_a_tick(world: &World, least: usize) -> usize {
    least * (1 + world.resource::<HeldGround>().anchors.len() / STOOD_A_SHARE)
}

const STOOD_A_SHARE: usize = 32;

/// How much is brought to life or taken away in a tick: a thing that stands in the world counts
/// [`STANDING`], and anything less (a chunk gone over, a spawner told of its ground) one.
const WORK_A_TICK: usize = 512;
const STANDING: u32 = 32;

/// The most chunks one hold works out, so one asked for late never waits behind a hold of
/// everything asked for before it.
const HELD_A_HOLD: usize = 256;

/// What a chunk brings to life as it comes to be held.
#[derive(Clone, Copy)]
enum Thing {
    /// The scripts of a blueprint placed on it, by the placement's place among the area's.
    Scripts(u32),
    /// An object standing on it, by its place among the area's modules.
    Object(u32),
    /// A spawner whose ground it holds some of, or a resident whose home it holds.
    Spawner(SpawnerAt),
    /// What the area's populations have live on it.
    Wildlife,
}

impl Thing {
    fn work(self) -> u32 {
        match self {
            Thing::Scripts(_) | Thing::Object(_) => STANDING,
            Thing::Spawner(_) | Thing::Wildlife => 1,
        }
    }
}

impl HeldGround {
    fn keep(&mut self, chunk: Chunk) {
        *self.kept.entry(chunk).or_default() += 1;
    }

    /// Asks for `chunk` to be held, where it isn't and no hold has taken it up.
    fn ask(&mut self, chunk: Chunk) {
        if !self.held.contains_key(&chunk)
            && !self.taken.contains(&chunk)
            && self.queued.insert(chunk)
        {
            self.fresh.push_back(chunk);
        }
    }

    /// Keeps `chunk` for one fewer, and lets it go once it is kept for none.
    fn release(&mut self, chunk: Chunk) {
        let Some(kept) = self.kept.get_mut(&chunk) else {
            return;
        };
        *kept -= 1;
        if *kept > 0 {
            return;
        }
        self.kept.remove(&chunk);
        self.offered.remove(&chunk);
        if self.held.remove(&chunk).is_some() {
            self.unwoken.remove(&chunk);
            self.leaving.push_back(chunk);
        }
    }
}

/// Keeps the chunks around where characters stand now, `stood`, and around every place asked
/// for since the last time, and no longer those around where nobody stands or waits any more:
/// only the chunks around what came or went are gone over.
fn follow(world: &mut World, stood: Vec<Chunk>) {
    let bounds = ground(world);
    let mut held_ground = world.resource_mut::<HeldGround>();
    let mut anchors = stood;
    anchors.extend(held_ground.asked.drain(..).map(Chunk::at));
    anchors.sort_unstable();
    anchors.dedup();
    if anchors == held_ground.anchors {
        return;
    }
    let reach = held_ground.reach;
    let farther = Meters(reach.0 + CHUNK_SIDE.0);
    let came = only_in(&anchors, &held_ground.anchors);
    let went = only_in(&held_ground.anchors, &anchors);
    for anchor in came {
        for chunk in within(bounds, anchor, farther) {
            held_ground.keep(chunk);
        }
        for chunk in within(bounds, anchor, reach) {
            held_ground.ask(chunk);
        }
    }
    for anchor in went {
        for chunk in within(bounds, anchor, farther) {
            held_ground.release(chunk);
        }
    }
    held_ground.anchors = anchors;
}

/// Takes the hold under way once it is done, `waiting` for it or not, and has its chunks come
/// to life; then begins the next, of the chunks asked for since.
fn take_up(world: &mut World, waiting: bool) {
    let mut held_ground = world.resource_mut::<HeldGround>();
    let done = if waiting {
        held_ground.holding.take().map(BesideJob::wait)
    } else {
        held_ground.holding.as_ref().and_then(BesideJob::done)
    };
    if let Some(chunks) = done {
        held_ground.holding = None;
        held_ground.taken.clear();
        let content = world.resource::<Content>().clone();
        let area = area::load(&content, world.resource::<WorldArea>().0);
        let mut held_ground = world.resource_mut::<HeldGround>();
        for Hold {
            chunk,
            ground,
            offered,
        } in chunks
        {
            if !held_ground.kept.contains_key(&chunk) {
                continue;
            }
            held_ground.held.insert(chunk, ground);
            held_ground.offered.insert(chunk, offered);
            let woken = held_ground.alive.get(&chunk).copied().unwrap_or(0) as usize;
            if woken < things(area, chunk).len() {
                held_ground.unwoken.insert(chunk);
                held_ground.waking.push_back(chunk);
            }
        }
    }
    let mut held_ground = world.resource_mut::<HeldGround>();
    if held_ground.holding.is_some() {
        return;
    }
    let mut chunks = Vec::new();
    while chunks.len() < HELD_A_HOLD {
        let Some(chunk) = held_ground.fresh.pop_front() else {
            break;
        };
        held_ground.queued.remove(&chunk);
        if held_ground.kept.contains_key(&chunk) && !held_ground.held.contains_key(&chunk) {
            chunks.push(chunk);
        }
    }
    if chunks.is_empty() {
        return;
    }
    held_ground.taken = chunks.iter().copied().collect();
    let anchors = held_ground.anchors.clone();
    let content = world.resource::<Content>().clone();
    let area_id = world.resource::<WorldArea>().0;
    world.resource_mut::<HeldGround>().holding = Some(par::begin_beside(move || {
        let area = area::load(&content, area_id);
        let mut held: Vec<Hold> = chunks
            .par_iter()
            .map(|&chunk| Hold {
                chunk,
                ground: area.hold_ground(chunk.rect()),
                offered: population::ground_of(&content, area_id, chunk),
            })
            .collect();
        held.sort_by_key(|hold| anchors.iter().map(|anchor| anchor.apart(hold.chunk)).min());
        held
    }));
}

/// A chunk a hold worked out: its ground held at hand, and what that ground offers the populations.
struct Hold {
    chunk: Chunk,
    ground: AgedHold,
    offered: LivedOnChunk,
}

/// Brings to life what stands on the chunks held, nearest a character first, and then takes
/// away what stands on those let go, until as much work as `left` is done: what the chunk
/// brought to life, and every npc and every object a script stood that stands there now, as
/// nobody is near to see or meet it.
fn work(world: &mut World, mut left: u32) {
    let content = world.resource::<Content>().clone();
    let area_id = world.resource::<WorldArea>().0;
    let area = area::load(&content, area_id);
    while left > 0 {
        let mut held_ground = world.resource_mut::<HeldGround>();
        let Some(&chunk) = held_ground.waking.front() else {
            break;
        };
        if !held_ground.unwoken.contains(&chunk) {
            held_ground.waking.pop_front();
            continue;
        }
        let things = things(area, chunk);
        let mut woken = held_ground.alive.get(&chunk).copied().unwrap_or(0) as usize;
        while woken < things.len() && left > 0 {
            wake(world, &content, chunk, things[woken]);
            left = left.saturating_sub(things[woken].work());
            woken += 1;
        }
        let mut held_ground = world.resource_mut::<HeldGround>();
        held_ground.alive.insert(chunk, woken as u32);
        if woken == things.len() {
            held_ground.unwoken.remove(&chunk);
            held_ground.waking.pop_front();
        }
    }
    while left > 0 {
        let mut held_ground = world.resource_mut::<HeldGround>();
        let Some(&chunk) = held_ground.leaving.front() else {
            break;
        };
        // Held again since: it comes to life on from where its leaving got to.
        if held_ground.held.contains_key(&chunk) {
            held_ground.leaving.pop_front();
            continue;
        }
        left = left.saturating_sub(1);
        let mut woken = held_ground.alive.get(&chunk).copied().unwrap_or(0) as usize;
        if woken > 0 {
            let things = things(area, chunk);
            while woken > 0 && left > 0 {
                woken -= 1;
                take_away(world, chunk, things[woken]);
                left = left.saturating_sub(things[woken].work());
            }
            world
                .resource_mut::<HeldGround>()
                .alive
                .insert(chunk, woken as u32);
            if woken > 0 {
                break;
            }
        }
        let standing = world.resource::<ChunkIndex>().in_chunk(chunk).to_vec();
        for body in standing {
            if world.get::<Spawned>(body).is_some() {
                spawner::release(world, body);
            } else if world.get::<Inhabits>(body).is_some() {
                population::release(world, body);
            } else if world.get::<Npc>(body).is_some() {
                npc::despawn(world, body);
            } else if world.get::<SpawnedObject>(body).is_some() {
                area::object::remove(world, body);
            } else {
                continue;
            }
            left = left.saturating_sub(STANDING);
        }
        let mut held_ground = world.resource_mut::<HeldGround>();
        held_ground.alive.remove(&chunk);
        held_ground.leaving.pop_front();
    }
}

/// Holds at once everything asked for, and brings all of it to life.
fn hold_at_once(world: &mut World) {
    loop {
        take_up(world, true);
        let held_ground = world.resource::<HeldGround>();
        if held_ground.holding.is_none() && held_ground.fresh.is_empty() {
            break;
        }
    }
    work(world, u32::MAX);
    spawner::fill_owed(world);
    population::fill_owed(world);
}

/// What `chunk` brings to life, in the order it comes to life in: its placements' scripts, its
/// objects and residents, the spawners that reach it and its wildlife.
fn things(area: &Area, chunk: Chunk) -> Vec<Thing> {
    let scripts = area
        .placements_in(chunk)
        .iter()
        .copied()
        .map(Thing::Scripts);
    let modules = area.modules_in(chunk).iter().copied();
    let spawners = area.spawners_reaching(chunk).into_iter();
    scripts
        .chain(modules.map(Thing::Object))
        .chain(spawners.map(|spawner| Thing::Spawner(SpawnerAt(spawner))))
        .chain(area.thick_populations().next().map(|_| Thing::Wildlife))
        .collect()
}

fn wake(world: &mut World, content: &Content, chunk: Chunk, thing: Thing) {
    match thing {
        Thing::Scripts(placement) => area::script::spawn_placed(world, placement),
        Thing::Object(index) => match module(world, content, index) {
            AreaModule::Resident(_) => spawner::hold(world, SpawnerAt(index), chunk),
            _ => area::object::spawn_placed(world, index),
        },
        Thing::Spawner(at) => spawner::hold(world, at, chunk),
        Thing::Wildlife => {
            let offered = world
                .resource_mut::<HeldGround>()
                .offered
                .remove(&chunk)
                .expect("a chunk held keeps what it offers the populations until they live on it");
            population::hold(world, chunk, offered);
        }
    }
}

fn take_away(world: &mut World, chunk: Chunk, thing: Thing) {
    let content = world.resource::<Content>().clone();
    match thing {
        Thing::Scripts(placement) => area::script::remove_placed(world, placement),
        Thing::Object(index) => match module(world, &content, index) {
            AreaModule::Resident(_) => spawner::let_go(world, SpawnerAt(index), chunk),
            _ => area::object::remove_placed(world, index),
        },
        Thing::Spawner(at) => spawner::let_go(world, at, chunk),
        Thing::Wildlife => population::let_go(world, chunk),
    }
}

fn module<'c>(world: &World, content: &'c Content, index: u32) -> &'c AreaModule {
    &area::placed(content, world.resource::<WorldArea>().0)[index as usize].module
}

/// The chunks of `bounds` holding any ground within `reach` of the middle of `anchor`.
fn within(
    bounds: Rect<Meters>,
    anchor: Chunk,
    reach: Meters,
) -> impl Iterator<Item = Chunk> + use<> {
    let around = Rect::new(anchor.rect().center(), Size::zero()).inflate(reach.0, reach.0);
    around
        .intersection(&bounds)
        .into_iter()
        .flat_map(|ground| ChunkSpan::holding(ground).chunks())
}

/// Those of `chunks` that are not among `others`, both sorted.
fn only_in(chunks: &[Chunk], others: &[Chunk]) -> Vec<Chunk> {
    chunks
        .iter()
        .filter(|chunk| others.binary_search(chunk).is_err())
        .copied()
        .collect()
}

/// All the ground of the area the world serves.
fn ground(world: &World) -> Rect<Meters> {
    let content = world.resource::<Content>();
    area::load(content, world.resource::<WorldArea>().0)
        .ground_size()
        .bounds()
}

/// How far around a character ground is held: as far as anything awake stands, and as far again
/// as a walk asked for there is headed or, where that is less, two chunks, so what a tick asks
/// of the ground is worked out before it asks.
fn held_reach(content: &Content) -> Meters {
    let headed = WalkLimits::of(content).destination_radius;
    Meters(sleep::awake_reach(content).0 + headed.0.max(CHUNK_SIDE.0 * 2.0))
}
