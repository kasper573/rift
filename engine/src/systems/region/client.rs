//! On a client, where bodies walk on the ground around the player's own character is kept worked
//! out, however long the player stands still: what the client predicts walks on, and what it
//! checks a click against.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bevy_app::{App, Plugin, PreUpdate};
use bevy_ecs::prelude::*;

use super::{held_reach, within};
use crate::core::aged::AgedHold;
use crate::core::chunk::Chunk;
use crate::core::content::Content;
use crate::core::units::Meters;
use crate::systems::area;
use crate::systems::area::Area;
use crate::systems::movement::Position;
use crate::systems::player::session::my_character;

/// A hold reads ground and works out where bodies walk on it, so it runs on a task of its own,
/// one at a time, and the frames go on meanwhile.
pub struct ClientRegionPlugin;

impl Plugin for ClientRegionPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, follow);
    }
}

#[derive(Resource)]
struct Holding {
    reach: Meters,
    /// The chunks held, each with its ground, and the area they are of as it was loaded then.
    held: Option<HeldAround>,
    task: Option<Task<HeldAround>>,
}

type HeldAround = (Weak<Area>, BTreeMap<Chunk, AgedHold>);

fn follow(world: &mut World) {
    let Some(content) = world.get_resource::<Content>().cloned() else {
        return;
    };
    let Some((me, at)) = my_character(world).and_then(|me| {
        let at = me.get::<Position>()?.pos;
        Some((me.id(), at))
    }) else {
        return;
    };
    let Some(area_id) = world.get::<area::AreaTag>(me).map(|tag| tag.area) else {
        return;
    };
    let Some(area) = area::loaded(&content, area_id).cloned() else {
        return;
    };
    if !world.contains_resource::<Holding>() {
        world.insert_resource(Holding {
            reach: held_reach(&content),
            held: None,
            task: None,
        });
    }
    let mut holding = world.resource_mut::<Holding>();
    if let Some(task) = holding.task.as_mut() {
        let Some(held) = check_ready(task) else {
            return;
        };
        holding.task = None;
        holding.held = Some(held);
    }
    let wanted: Vec<Chunk> =
        within(area.ground_size().bounds(), Chunk::at(at), holding.reach).collect();
    let of_area = |held: &HeldAround| std::ptr::eq(held.0.as_ptr(), Arc::as_ptr(&area));
    let mut held = holding
        .held
        .take()
        .filter(of_area)
        .map_or_else(BTreeMap::new, |(_, held)| held);
    if held.len() == wanted.len() && wanted.iter().all(|chunk| held.contains_key(chunk)) {
        holding.held = Some((Arc::downgrade(&area), held));
        return;
    }
    holding.task = Some(IoTaskPool::get().spawn(async move {
        let around = wanted
            .into_iter()
            .map(|chunk| {
                let ground = held
                    .remove(&chunk)
                    .unwrap_or_else(|| area.hold_ground(chunk.rect()));
                (chunk, ground)
            })
            .collect();
        (Arc::downgrade(&area), around)
    }));
}
