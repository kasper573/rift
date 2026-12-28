//! On a client, where bodies walk on the ground around the player's own character is kept worked
//! out, however long the player stands still: what the client predicts walks on, and what it
//! checks a click against.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use bevy_app::{App, Plugin, PreUpdate};
use bevy_ecs::prelude::*;

use super::{held_reach, within};
use crate::core::aged::AgedHold;
use crate::core::chunk::Chunk;
use crate::core::content::Content;
use crate::core::jobs::Handoff;
use crate::core::math::Pos;
use crate::core::units::Meters;
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask, off_frame};
use crate::systems::area;
use crate::systems::area::Area;
use crate::systems::movement::Position;
use crate::systems::player::session::my_character;

/// The ground round the player's character held, for its moves to be foreseen on.
pub static HOLDING: WorkKind = WorkKind::new("Holding the ground nearby", WorkStep::Standing);

/// A hold reads ground and works out where bodies walk on it, so it runs on a task of its own,
/// one at a time, and the frames go on meanwhile.
pub struct ClientHeldGroundPlugin;

impl Plugin for ClientHeldGroundPlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        app.add_systems(PreUpdate, hold_ground_around_me);
    }
}

/// Whether the ground at `at`, in the area the player's own character is in, is held: what a
/// frame asks before it asks anything of the ground there, as ground not held is worked out for
/// whoever asks, and a frame can't wait for that.
pub fn held_around_me(world: &World, at: Pos<Meters>) -> bool {
    let (Some(holding), Some((area, _))) = (world.get_resource::<Holding>(), my_ground(world))
    else {
        return false;
    };
    let chunk = Chunk::at(at);
    let of_area = |of: &Weak<Area>| std::ptr::eq(of.as_ptr(), Arc::as_ptr(&area));
    let held = holding.held.as_ref();
    let carried = holding.making.as_ref().map(|(carried, _)| carried);
    held.is_some_and(|(of, held)| of_area(of) && held.contains_key(&chunk))
        || carried.is_some_and(|(of, carried)| of_area(of) && carried.contains(&chunk))
}

#[derive(Resource)]
struct Holding {
    reach: Meters,
    /// The chunks held, each with its ground, and the area they are of as it was loaded then.
    held: Option<HeldAround>,
    /// The hold being made, and the chunks it carries over from the one before, held all along.
    making: Option<(CarriedOver, WorkTask<HeldAround>)>,
}

type HeldAround = (Weak<Area>, BTreeMap<Chunk, AgedHold>);
type CarriedOver = (Weak<Area>, Vec<Chunk>);

/// Holds the ground around the player's own character, anew whenever it comes to stand on
/// another chunk or in another area.
pub fn hold_ground_around_me(world: &mut World) {
    let work = world.resource::<Work>().clone();
    let Some((area, at)) = my_ground(world) else {
        return;
    };
    if !world.contains_resource::<Holding>() {
        let reach = held_reach(world.resource::<Content>());
        world.insert_resource(Holding {
            reach,
            held: None,
            making: None,
        });
    }
    let handoff = Handoff::of(world);
    let mut holding = world.resource_mut::<Holding>();
    if let Some((carried, making)) = holding.making.take() {
        match handoff.take(making) {
            Ok(held) => holding.held = Some(held),
            Err(making) => {
                holding.making = Some((carried, making));
                return;
            }
        }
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
    let carried = wanted
        .iter()
        .copied()
        .filter(|chunk| held.contains_key(chunk))
        .collect();
    let of = Arc::downgrade(&area);
    let held = off_frame(move |off| {
        let around = wanted
            .into_iter()
            .map(|chunk| {
                let ground = held
                    .remove(&chunk)
                    .unwrap_or_else(|| area.hold_ground(chunk.rect(), off));
                (chunk, ground)
            })
            .collect();
        (Arc::downgrade(&area), around)
    });
    let making = work.spawn_io(&HOLDING, held);
    holding.making = Some(((of, carried), making));
}

/// The area the player's own character is in, as it is loaded, and where the character stands.
fn my_ground(world: &World) -> Option<(Arc<Area>, Pos<Meters>)> {
    let content = world.get_resource::<Content>()?;
    let me = my_character(world)?;
    let at = me.get::<Position>()?.pos;
    let area = me.get::<area::AreaTag>()?.area;
    Some((area::loaded(content, area)?.clone(), at))
}
