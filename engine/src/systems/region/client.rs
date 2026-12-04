//! On a client, where bodies walk on the ground around the player's own character is kept worked
//! out: what the client predicts walks on, and what it checks a click against.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use bevy::tasks::futures::check_ready;
use bevy::tasks::{IoTaskPool, Task};
use bevy_app::{App, Plugin, PreUpdate};
use bevy_ecs::prelude::*;

use super::{held_reach, within};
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
    /// The chunks held, and the area they are of as it was loaded then.
    held: Option<(Weak<Area>, BTreeSet<Chunk>)>,
    task: Option<Task<(Weak<Area>, BTreeSet<Chunk>)>>,
}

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
    let wanted: BTreeSet<Chunk> =
        within(area.ground_size().bounds(), Chunk::at(at), holding.reach).collect();
    let of_area =
        |held: &(Weak<Area>, BTreeSet<Chunk>)| std::ptr::eq(held.0.as_ptr(), Arc::as_ptr(&area));
    let held = holding.held.take().filter(of_area);
    if held.as_ref().is_some_and(|(_, held)| *held == wanted) {
        holding.held = held;
        return;
    }
    let fresh: Vec<Chunk> = match &held {
        Some((_, held)) => wanted.difference(held).copied().collect(),
        None => wanted.iter().copied().collect(),
    };
    holding.task = Some(IoTaskPool::get().spawn(async move {
        for chunk in fresh {
            area.warm_walks(chunk.rect());
        }
        (Arc::downgrade(&area), wanted)
    }));
}
