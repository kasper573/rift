//! What a liquid does to whoever stands in it. Each tick the server reads the liquid under every
//! body from the body's own position: no message carries a liquid, a depth or a speed.

use bevy_ecs::prelude::*;
use bevy_time::Time;
use rayon::prelude::*;

use crate::core::content::Content;
use crate::core::math::Offset;
use crate::core::par;
use crate::core::tick::{Cached, Planner};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, Seconds};
use crate::systems::area::{self, AreaTag};
use crate::systems::movement::{self, Position};
use crate::systems::npc::Npc;
use crate::systems::player::PlayedBy;
use crate::systems::status::{self, StatusEffectId};

/// Gives every body what the liquid it stands in gives it: the status effects it carries, each
/// held on the body for as long as it stands deep enough and a while after, and the push of its
/// flow. A creature is treated as a player is.
#[derive(Default)]
pub struct Immerse {
    bodies: Cached<(Entity, &'static Position, &'static AreaTag), Bodies>,
    soaked: Vec<Soaked>,
}

/// Players and npcs: whatever a liquid may lie around.
type Bodies = Or<(With<PlayedBy>, With<Npc>)>;

/// What a liquid gives a body this tick.
struct Soaked {
    body: Entity,
    carries: Vec<(StatusEffectId, Seconds)>,
    /// How far its flow carries the body this tick.
    push: Option<Offset<Meters>>,
}

impl Planner for Immerse {
    fn prepare(&mut self, world: &mut World) {
        self.bodies.ready(world);
    }

    fn plan(&mut self, world: &World) {
        let content = world.resource::<Content>();
        let passed = Seconds(world.resource::<Time>().delta_secs());
        let bodies: Vec<(Entity, StoreyPos, &area::Area)> = self
            .bodies
            .query(world)
            .iter()
            .map(|(body, at, tag)| (body, at.stands(), area::load(content, tag.area)))
            .filter(|(_, _, area)| area.liquids_act())
            .collect();
        self.soaked = bodies
            .par_iter()
            .with_min_len(par::grain(world, bodies.len()))
            .filter_map(|&(body, at, area)| {
                if !movement::afoot(world, body) {
                    return None;
                }
                let lying = area::AreaReads::in_world(world, area).immersed_on(content, at)?;
                let at = at.pos;
                let liquid = lying.liquid.get(content);
                let carries: Vec<(StatusEffectId, Seconds)> = liquid
                    .gives
                    .iter()
                    .filter(|immersion| lying.depth > immersion.deeper_than)
                    .map(|immersion| (immersion.status, immersion.lasts))
                    .collect();
                let push = area::AreaReads::in_world(world, area)
                    .carries_at(content, at)
                    .map(|carries| carries * f64::from(passed.0));
                (!carries.is_empty() || push.is_some()).then_some(Soaked {
                    body,
                    carries,
                    push,
                })
            })
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for soaked in self.soaked.drain(..) {
            for (effect, lasts) in soaked.carries {
                status::renew(world, soaked.body, effect, lasts);
            }
            // The push lands on where the tick's walk left the body, so it adds to the walk
            // rather than undoing it.
            if let Some(to) = soaked
                .push
                .and_then(|push| movement::displace::carried(world, soaked.body, push))
                && let Some(mut position) = world.get_mut::<Position>(soaked.body)
            {
                position.pos = to;
            }
        }
    }
}
