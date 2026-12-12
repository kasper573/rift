use bevy::prelude::*;

use crate::core::render::world::decal::GroundDecal;
use crate::core::render::{self, Pointed};
use crate::systems::area::StoreyPos;
use crate::systems::input::claims::{Claimant, ClickClaim, Cursor};
use crate::systems::input::map::{self, InputAction};
use crate::systems::input::marks;
use crate::systems::interface::CursorShape;
use crate::systems::player::session;
use crate::systems::{area, combat, held_ground, movement, notification};

pub struct WalkClaimant;

/// The point last asked for. A held button asks again as soon as the pointer moves, so a walk led
/// by the pointer never reaches its end and waits for the next ask.
#[derive(Resource, Default)]
struct WalkState {
    last: Option<StoreyPos>,
}

impl Claimant for WalkClaimant {
    fn claim(&self, world: &mut World, pointed: Option<&Pointed>) -> Option<ClickClaim> {
        if !session::is_alive(world) {
            return None;
        }
        let me = session::me(world)?;
        let point = movement::pointed_spot(world, me, pointed?)?;
        walks_at(world, me, point).then_some(ClickClaim::Walk {
            at: point.pos,
            storey: point.storey,
        })
    }

    fn drive(&self, world: &mut World, claim: Option<ClickClaim>, start: bool) {
        if !start {
            repeat(world);
            return;
        }
        if let Some(ClickClaim::Walk { at: point, storey }) = claim {
            let point = StoreyPos::new(point, storey);
            match movement::request_walk(world, point) {
                Ok(()) => {
                    marks::walk_to(world, point);
                    stamp(world, point);
                }
                Err(refusal) => notification::local_error(world, refusal),
            }
        }
    }

    fn cursor(&self, world: &mut World, claim: ClickClaim) -> Option<Cursor> {
        let ClickClaim::Walk { at: point, .. } = claim else {
            return None;
        };
        let shape = if area::warp_at(world, point).is_some() {
            CursorShape::Enter
        } else if map::pressed(world, InputAction::Interact) {
            CursorShape::WalkHeld
        } else {
            CursorShape::Walk
        };
        Some(Cursor::fixed(world, shape))
    }

    fn mark(&self, _world: &mut World, claim: ClickClaim) -> Option<GroundDecal> {
        let ClickClaim::Walk { at: point, storey } = claim else {
            return None;
        };
        Some(marks::hover_ring(StoreyPos::new(point, storey)))
    }
}

fn repeat(world: &mut World) {
    let Some(pointed) = render::pointed(world) else {
        return;
    };
    let Some(me) = session::me(world) else {
        return;
    };
    let Some(point) = movement::pointed_spot(world, me, &pointed) else {
        return;
    };
    if combat::enemy_at(world, &pointed).is_some() {
        return;
    }
    let last = world
        .get_resource::<WalkState>()
        .and_then(|state| state.last);
    if !walks_at(world, me, point) || last == Some(point) {
        return;
    }
    if movement::request_walk(world, point).is_ok() {
        stamp(world, point);
    }
}

/// Whether the player's character `me` goes to `point` on what it walks, as far as the ground
/// held round it tells: nowhere on ground still being worked out, which a frame can't wait for.
fn walks_at(world: &World, me: Entity, point: StoreyPos) -> bool {
    held_ground::held_around_me(world, point.pos) && movement::walks_at(world, me, point)
}

fn stamp(world: &mut World, point: StoreyPos) {
    world.get_resource_or_insert_with(WalkState::default).last = Some(point);
}
