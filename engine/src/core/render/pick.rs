//! What the pointer is over: the ray through it and the ground it meets, and the hit tests the
//! systems pick actors and things out of the world with.

use bevy::diagnostic::FrameCount;
use bevy::prelude::*;

use super::RenderOrigin;
use super::camera::{self, GroundHeights, PointerReach, ShownStoreys};
use crate::core::math::Pos;
use crate::core::units::{Meters, Storey, StoreyPos};

/// The pointer as it points into the world: its ray and, where that meets what is stood on
/// within the world's [`PointerReach`], the point and the storey it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointed {
    pub ray: Ray3d,
    pub ground: Option<Pos<Meters>>,
    /// The storey `ground` is on: that of the first floor the ray meets in the picture it is
    /// shown, the ground's where it meets none.
    pub storey: Storey,
    /// Where the ray meets what lies open to the sky: over liquid its surface, short of the bed
    /// beneath that `ground` is.
    pub surface: Option<Pos<Meters>>,
    /// The spot the pointer names to stand on: the first the ray meets of `ground` and `surface`,
    /// so a floor or a deck rather than what lies under it, and a liquid's surface rather than
    /// its bed.
    pub spot: Option<StoreyPos>,
}

impl Pointed {
    /// What a pointer whose ray is `ray` points at in the shown area: no ground in a world that
    /// tells no reach for it.
    pub fn along(world: &World, ray: Ray3d) -> Pointed {
        let origin = world.resource::<RenderOrigin>();
        let ground = world
            .get_resource::<GroundHeights>()
            .zip(world.get_resource::<PointerReach>());
        let shown = world
            .get_resource::<ShownStoreys>()
            .copied()
            .unwrap_or_default();
        let stood = ground.and_then(|(ground, reach)| ground.hit(origin, ray, *reach, &shown));
        let surface = ground.and_then(|(ground, reach)| ground.surface_hit(origin, ray, *reach));
        // Both lie along the ray as it comes down, so the one nearer the eye it is met first.
        let eye = origin.ground_pos(ray.origin);
        let spot = match (stood, surface) {
            (Some((at, _)), Some(open)) if open.distance_to(eye) < at.distance_to(eye) => {
                Some(StoreyPos::ground(open))
            }
            (Some((at, storey)), _) => Some(StoreyPos::new(at, storey)),
            (None, open) => open.map(StoreyPos::ground),
        };
        Pointed {
            ray,
            ground: stood.map(|(at, _)| at),
            storey: stood.map_or(Storey::GROUND, |(_, storey)| storey),
            surface,
            spot,
        }
    }
}

/// Where the pointer points, while it is over the world rather than the interface. The ground under
/// it is found once a frame for everyone who asks, while the camera and the pointer stay put.
pub fn pointed(world: &mut World) -> Option<Pointed> {
    let ray = camera::cursor_ray(world)?;
    let frame = world.get_resource::<FrameCount>().map(|frame| frame.0);
    if let Some(found) = world.get_resource::<PointedThisFrame>()
        && Some(found.frame) == frame
        && found.pointed.ray == ray
    {
        return Some(found.pointed);
    }
    let pointed = Pointed::along(world, ray);
    if let Some(frame) = frame {
        world.insert_resource(PointedThisFrame { frame, pointed });
    }
    Some(pointed)
}

/// How far along the ray a capsule `radius` wide and `height` tall standing on `foot` is hit, if
/// it is.
pub fn capsule_hit(ray: Ray3d, foot: Vec3, radius: f32, height: f32) -> Option<f32> {
    let radius = radius.max(0.05);
    let low = foot + Vec3::Y * radius.min(height / 2.0);
    let high = foot + Vec3::Y * (height - radius).max(height / 2.0);
    let (along, apart) = ray_segment(ray, low, high);
    (apart <= radius).then_some(along)
}

/// How far along the ray its nearest point to the segment lies, and how far apart the two are
/// there.
fn ray_segment(ray: Ray3d, a: Vec3, b: Vec3) -> (f32, f32) {
    let d1 = *ray.direction;
    let d2 = b - a;
    let r = ray.origin - a;
    let e = d2.dot(d2);
    let c = d1.dot(r);
    if e < 1e-6 {
        let along = (-c).max(0.0);
        return (along, (ray.origin + d1 * along).distance(a));
    }
    let f = d2.dot(r);
    let bb = d1.dot(d2);
    let denom = e - bb * bb;
    let mut along = if denom.abs() > 1e-6 {
        ((bb * f - c * e) / denom).max(0.0)
    } else {
        0.0
    };
    let mut u = (bb * along + f) / e;
    if u < 0.0 {
        u = 0.0;
        along = (-c).max(0.0);
    } else if u > 1.0 {
        u = 1.0;
        along = (bb - c).max(0.0);
    }
    let on_ray = ray.origin + d1 * along;
    let on_segment = a + d2 * u;
    (along, on_ray.distance(on_segment))
}

/// What the pointer pointed at, the frame it was found in.
#[derive(Resource)]
struct PointedThisFrame {
    frame: u32,
    pointed: Pointed,
}
