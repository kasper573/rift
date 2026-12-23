//! A rider's seat: what it lets them do, and how they leave it.

use bevy_ecs::prelude::*;
use serde::{Deserialize, Serialize};

use super::{BarredAct, Travels};
use crate::core::content::Content;
use crate::core::math::Pos;
use crate::core::math::PosSchema;
use crate::core::text::LineText;
use crate::core::units::Meters;
use crate::systems::player::{self, RequestNeeds};
use crate::systems::status::{AspectSource, Attempt, traits};
use schemars::JsonSchema;

/// What a player asks of the mount they ride.
#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum MountRequest {
    /// Leaves their seat: for the spot they picked, or for the ground nearest them.
    StepOff {
        #[schemars(with = "Option<PosSchema>")]
        at: Option<Pos<Meters>>,
    },
}

pub fn requests(world: &mut World) {
    player::player_requests::<MountRequest>(
        world,
        RequestNeeds::Nothing,
        |world, player, request| match request {
            MountRequest::StepOff { at } => super::step_off(world, player, at),
        },
    );
}

/// Lets `actor` do what they attempt: at once when nothing they hold bars it, and refused in the
/// game's words when something does. What only the seat of their mount bars is as the mount has
/// it: they step off first where they can stand, or are refused.
pub fn act(world: &mut World, actor: Entity, attempt: Attempt) -> Result<(), LineText> {
    match barred(world, actor, attempt) {
        Some(refusal) => Err(refusal),
        None => match traits::barring(world, actor, attempt) {
            Some(_) => super::step_off(world, actor, None),
            None => Ok(()),
        },
    }
}

/// What `actor` holds against what they attempt, in the game's words: nothing when no ban stops
/// it, or when only the seat of a mount does that has them step off for it and walks the ground
/// they would stand on. One that flies or floats refuses in its place.
pub fn barred(world: &World, actor: Entity, attempt: Attempt) -> Option<LineText> {
    let steps_off = match traits::barring(world, actor, attempt)? {
        AspectSource::Mount(mount) => {
            let def = super::ridden(world.resource::<Content>(), mount);
            def.barred == BarredAct::StepOff && matches!(def.travels, Travels::Riding)
        }
        AspectSource::Status(_)
        | AspectSource::Item(_)
        | AspectSource::Skill(_)
        | AspectSource::Climb
        | AspectSource::Npc(_) => false,
    };
    if steps_off {
        return None;
    }
    traits::refused(world, actor, attempt)
}

/// Whether `actor` may do what they attempt with no more ado: nothing they hold bars it.
pub fn lets(world: &World, actor: Entity, attempt: Attempt) -> bool {
    traits::barring(world, actor, attempt).is_none()
}
