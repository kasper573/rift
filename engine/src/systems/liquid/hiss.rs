//! The rain hissing off a liquid whose file says it does: where a drop strikes such a liquid
//! under the open sky, the effect the liquid names plays once on its surface.

use bevy::prelude::*;

use crate::core::content::Content;
use crate::core::math::Rng;
use crate::core::render::{CameraRig, GroundHeights, RenderOrigin};
use crate::core::time::{self, UnixMillis};
use crate::core::units::{Seconds, Storey};
use crate::core::vfx::render::SiteExtent;
use crate::core::vfx::{VfxId, VfxInstance, VfxParams, VfxPart, VfxSite};
use crate::systems::area::rain::{RainField, SHELTER_CELL, SHELTER_SIDE, Shelter};
use crate::systems::liquid::RainOn;
use crate::systems::liquid::shown::ShownLiquids;

pub fn plugin(app: &mut App) {
    app.add_systems(Update, hiss);
}

/// A drop's hiss, playing on itself where the drop struck, until `0`.
#[derive(Component)]
struct Hiss(UnixMillis);

/// Every frame, plays the hiss of each drop that strikes a liquid the rain hisses off, over the
/// ground whose shelter from the rain is known, and takes away the hisses that have ended.
fn hiss(world: &mut World, mut rng: Local<Option<Rng>>) {
    let Some(now) = time::shown_now(world) else {
        return;
    };
    let spent: Vec<Entity> = world
        .query::<(Entity, &Hiss)>()
        .iter(world)
        .filter(|(_, hiss)| hiss.0 <= now)
        .map(|(entity, _)| entity)
        .collect();
    for entity in spent {
        world.despawn(entity);
    }
    let rng = rng.get_or_insert_with(Rng::from_entropy);
    for Struck { vfx, point, lasts } in struck(world, rng).unwrap_or_default() {
        let until = now.after(lasts);
        let site = world
            .spawn((
                Transform::from_translation(point),
                SiteExtent {
                    footprint: Vec2::ZERO,
                    height: 0.0,
                },
                Hiss(until),
            ))
            .id();
        world.entity_mut(site).insert(VfxInstance {
            vfx,
            site: VfxSite::Object(site),
            part: VfxPart::default(),
            params: VfxParams::default(),
            dealer: None,
            heading: None,
            started: now,
            until: Some(until),
            storey: Storey::GROUND,
        });
    }
}

/// A drop that struck a liquid the rain hisses off: the effect it plays, where on the liquid's
/// surface, and for how long.
struct Struck {
    vfx: VfxId,
    point: Vec3,
    lasts: Seconds,
}

/// The drops that strike the liquids the rain hisses off this frame, round where the camera
/// looks: none where no area is on view.
fn struck(world: &World, rng: &mut Rng) -> Option<Vec<Struck>> {
    let content = world.get_resource::<Content>()?;
    let liquids = world.get_resource::<ShownLiquids>()?;
    let ground = world.get_resource::<GroundHeights>()?;
    let rig = world.get_resource::<CameraRig>()?;
    let rain = world.resource::<RainField>();
    let shelter = world.resource::<Shelter>();
    let origin = world.resource::<RenderOrigin>();
    if rain.cells.is_empty() {
        return None;
    }
    let passed = world.resource::<Time>().delta_secs();
    let side = SHELTER_SIDE as f32 * SHELTER_CELL.0 as f32;
    let corner = rig.target().xz() - Vec2::splat(side / 2.0);
    let mut struck = Vec::new();
    for (index, on) in liquids.rain().iter().enumerate() {
        let RainOn::Hisses {
            effect,
            every,
            scatter,
        } = *on
        else {
            continue;
        };
        let patches = (side / scatter.0 as f32).powi(2);
        let drops = patches * passed / every.0 + rng.rand_float();
        for _ in 0..drops as usize {
            let at = corner + Vec2::new(rng.rand_float(), rng.rand_float()) * side;
            let on_ground = origin.ground_pos(Vec3::new(at.x, 0.0, at.y));
            if usize::from(liquids.lying(on_ground)) != index
                || rng.rand_float() >= rain.rain_at(on_ground)
            {
                continue;
            }
            let Some(level) =
                (ground.liquid.at_hand()).surface_over(ground.heights.at_hand(), on_ground)
            else {
                continue;
            };
            let point = Vec3::new(at.x, level.0 as f32, at.y);
            if !shelter.covers(origin.world_space(point)) {
                struck.push(Struck {
                    vfx: effect,
                    point,
                    lasts: effect.get(content).ends(),
                });
            }
        }
    }
    Some(struck)
}
