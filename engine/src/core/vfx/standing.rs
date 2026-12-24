//! The vfx a thing plays of its own accord, on the client that draws it, for as long as it
//! stands there: no server spawns them, and each client plays its own.

use bevy::prelude::*;

use super::{VfxInstance, VfxPlay, VfxSite};
use crate::core::time::shown_now;
use crate::core::units::Storey;

/// The vfx a thing plays over and over for as long as it is drawn: the flame of a lantern, the
/// glow of a crystal. Whoever draws the thing says which, and stands the thing by its transform
/// and its [`SiteExtent`](super::render::SiteExtent).
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct StandingVfx {
    pub plays: Vec<VfxPlay>,
    /// Whether each stands still at the middle of its run rather than playing.
    pub held: bool,
}

impl StandingVfx {
    pub fn playing(plays: Vec<VfxPlay>) -> StandingVfx {
        StandingVfx { plays, held: false }
    }
}

/// A vfx held still at the middle of its run, its lights steady.
#[derive(Component)]
pub(super) struct HeldStill;

/// The vfx a thing was last found to play, each already playing.
#[derive(Component)]
struct StandingPlayed(StandingVfx);

/// A vfx playing of the client's own accord on the thing it stands on.
#[derive(Component)]
pub(super) struct StandsOn(Entity);

impl StandsOn {
    /// What says who sees the vfx at `instance`, and over which ground: the thing it stands on,
    /// or else itself.
    pub(super) fn seen_as(world: &World, instance: Entity) -> Entity {
        world.get::<StandsOn>(instance).map_or(instance, |on| on.0)
    }
}

/// Starts the vfx of every thing that newly stands or plays others than it did, each playing
/// over and over, and ends those of a thing that is gone.
pub(super) fn play(world: &mut World) {
    let Some(now) = shown_now(world) else {
        return;
    };
    let fresh: Vec<(Entity, StandingVfx)> = world
        .query::<(Entity, &StandingVfx, Option<&StandingPlayed>)>()
        .iter(world)
        .filter(|(_, standing, played)| played.is_none_or(|played| played.0 != **standing))
        .map(|(thing, standing, _)| (thing, standing.clone()))
        .collect();
    let restarted: Vec<Entity> = fresh.iter().map(|(thing, _)| *thing).collect();
    let playing: Vec<(Entity, Entity)> = world
        .query::<(Entity, &StandsOn)>()
        .iter(world)
        .map(|(instance, on)| (instance, on.0))
        .collect();
    for (instance, thing) in playing {
        if world.get::<StandingVfx>(thing).is_none() || restarted.contains(&thing) {
            world.despawn(instance);
        }
    }
    for (thing, standing) in fresh {
        for play in &standing.plays {
            let mut instance = world.spawn((
                VfxInstance {
                    vfx: play.effect,
                    site: VfxSite::Object(thing),
                    part: play.part.clone(),
                    params: play.set(),
                    dealer: None,
                    heading: None,
                    started: now,
                    until: None,
                    storey: Storey::GROUND,
                },
                StandsOn(thing),
            ));
            if standing.held {
                instance.insert(HeldStill);
            }
        }
        world.entity_mut(thing).insert(StandingPlayed(standing));
    }
}
