//! The ground near characters is all a world holds of its area: the tiles of ground within reach of
//! a character are loaded and their meshes laid as the character comes near, and what the area's scene
//! places on a tile comes to life the first time the tile is reached. A land costs only what its
//! characters have come to, however much of it there is.

use std::collections::{BTreeSet, HashSet};
use std::thread::JoinHandle;

pub use client::ClientRegionPlugin;

use bevy_ecs::prelude::*;

use crate::core::chunk::{CHUNK_SIDE, Chunk};
use crate::core::content::Content;
use crate::core::ground::TileAt;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::systems::area::GroundHold;
use crate::systems::sleep::Sleep;
use crate::systems::{WorldArea, area, habitat, sleep, spawner};

mod client;

/// How far around a character the ground is held, which tiles this world has brought to life, the
/// ground it holds and the hold under way, which has the ground held meanwhile.
#[derive(Resource)]
pub struct Region {
    reach: Meters,
    reached: HashSet<TileAt>,
    held: Option<GroundHold>,
    holding: Option<JoinHandle<GroundHold>>,
    /// The chunks characters stood in when the ground around them was last asked for.
    stood: Vec<Chunk>,
    /// Where something waits to arrive until the ground around it is held.
    asked: Vec<Pos<Meters>>,
    /// The places waited on when the ground was last asked for.
    asked_then: Vec<Pos<Meters>>,
}

impl Region {
    pub fn of(content: &Content) -> Region {
        Region {
            reach: held_reach(sleep::awake_reach(content)),
            reached: HashSet::new(),
            held: None,
            holding: None,
            stood: Vec::new(),
            asked: Vec::new(),
            asked_then: Vec::new(),
        }
    }
}

/// Holds the ground within reach of every character and of every place something waits to arrive
/// at, and lets go of the rest, on a thread of its own so the tick goes on while tiles load and
/// their meshes are laid, and brings to life what stands on tiles reached for the first time once
/// they are held. Players walk far slower than ground is held, and the ground is held as far past
/// them as anything awake stands, so they never reach its edge, and nothing awake stands on ground
/// let go. Runs after the sleep settles, and asks for ground only when a character stands in a
/// new chunk or a place is waited on anew.
pub fn settle(world: &mut World) {
    let finished = world
        .resource::<Region>()
        .holding
        .as_ref()
        .is_some_and(JoinHandle::is_finished);
    if finished {
        finish_holding(world);
    }
    let region = world.resource::<Region>();
    if region.holding.is_some()
        || (region.stood == world.resource::<Sleep>().stood() && region.asked == region.asked_then)
    {
        return;
    }
    let stood = world.resource::<Sleep>().stood().to_vec();
    let asked = {
        let mut region = world.resource_mut::<Region>();
        region.stood = stood.clone();
        region.asked_then = region.asked.clone();
        region.asked.clone()
    };
    let content = world.resource::<Content>().clone();
    let area_id = world.resource::<WorldArea>().0;
    let area = area::load(&content, area_id);
    let reach = world.resource::<Region>().reach;
    let wanted: BTreeSet<TileAt> = stood
        .into_iter()
        .map(|chunk| chunk.rect().center())
        .chain(asked)
        .flat_map(|at| area.tiles_around(at, reach))
        .collect();
    let mut region = world.resource_mut::<Region>();
    if region
        .held
        .as_ref()
        .is_some_and(|held| *held.tiles() == wanted)
    {
        return;
    }
    let previous = region.held.take();
    let area = area::loaded(&content, area_id)
        .expect("the area loaded")
        .clone();
    region.holding = Some(std::thread::spawn(move || {
        area.hold_instead(previous, wanted)
    }));
}

/// Whether the ground within reach of the world's characters, and of every place something waits
/// to arrive at, is held, with no hold under way.
pub fn settled(world: &World) -> bool {
    let region = world.resource::<Region>();
    region.holding.is_none() && region.asked.is_empty()
}

/// Whether the ground within reach of `at` is held, for something to arrive there. Where it
/// isn't, the region holds it besides the rest, on its own thread, and the arrival asks again on
/// a later tick.
pub fn ground_held(world: &mut World, at: Pos<Meters>) -> bool {
    let content = world.resource::<Content>().clone();
    let area = area::load(&content, world.resource::<WorldArea>().0);
    let mut region = world.resource_mut::<Region>();
    let reach = region.reach;
    let held = region.held.as_ref().is_some_and(|held| {
        area.tiles_around(at, reach)
            .all(|tile| held.tiles().contains(&tile))
    });
    if held {
        region.asked.retain(|asked| *asked != at);
    } else if !region.asked.contains(&at) {
        region.asked.push(at);
    }
    held
}

/// Holds at once, besides what is held, the ground around every place something waits to arrive
/// at: what a world stepped by hand, as a test's is, asks for to put an arrival down in the step
/// it arrives in.
pub fn hold_asked_at_once(world: &mut World) {
    let asked = world.resource::<Region>().asked.clone();
    if asked.is_empty() {
        return;
    }
    let content = world.resource::<Content>().clone();
    let area = area::load(&content, world.resource::<WorldArea>().0);
    let reach = world.resource::<Region>().reach;
    hold_more(
        world,
        asked
            .into_iter()
            .flat_map(|at| area.tiles_around(at, reach))
            .collect(),
    );
}

/// Holds every tile of the area and brings all of it to life: what a world small enough to hold
/// whole asks for, as a test's does.
pub fn hold_whole(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let area = area::load(&content, world.resource::<WorldArea>().0);
    let size = area.ground_size();
    hold_more(world, size.tiles_within(size.bounds()).collect());
}

/// Holds `more` at once besides what is held, once the hold under way is done, and brings to
/// life what stands on it.
fn hold_more(world: &mut World, more: BTreeSet<TileAt>) {
    if world.resource::<Region>().holding.is_some() {
        finish_holding(world);
    }
    let content = world.resource::<Content>().clone();
    let area = area::load(&content, world.resource::<WorldArea>().0);
    let previous = world.resource_mut::<Region>().held.take();
    let mut wanted = previous
        .as_ref()
        .map(|held| held.tiles().clone())
        .unwrap_or_default();
    wanted.extend(more.iter().copied());
    let held = area.hold_instead(previous, wanted);
    let tiles = held.tiles().clone();
    world.resource_mut::<Region>().held = Some(held);
    habitat::follow_ground(world, &tiles);
    come_to_life(world, more);
}

/// Takes the hold under way once it is done, waiting for it, and brings to life what stands on
/// the ground it holds.
fn finish_holding(world: &mut World) {
    let held = world
        .resource_mut::<Region>()
        .holding
        .take()
        .expect("the hold under way")
        .join()
        .expect("a hold finishes");
    let tiles = held.tiles().clone();
    world.resource_mut::<Region>().held = Some(held);
    habitat::follow_ground(world, &tiles);
    come_to_life(world, tiles);
}

/// Brings to life what the scene places on each of `held`, those not reached before: its
/// placements' scripts, its objects and its npcs.
fn come_to_life(world: &mut World, held: BTreeSet<TileAt>) {
    let (first, fresh): (bool, Vec<TileAt>) = {
        let mut region = world.resource_mut::<Region>();
        let first = region.reached.is_empty();
        (
            first,
            held.into_iter()
                .filter(|tile| region.reached.insert(*tile))
                .collect(),
        )
    };
    if first && !fresh.is_empty() {
        spawner::fill_everywhere(world);
    }
    for tile in fresh {
        area::script::spawn_placed(world, tile);
        area::object::spawn_in(world, tile);
        spawner::fill(world, tile);
    }
}

/// How far around a character ground is held: as far as anything awake stands, the chunks awake
/// reaching past a character by as far as a client sees and anything there reaches, rounded up to
/// whole chunks.
fn held_reach(awake: Meters) -> Meters {
    Meters(awake.0 + CHUNK_SIDE.0 * 2.0)
}
