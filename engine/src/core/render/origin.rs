//! Where the views tell positions from. The world is measured in `f64` metres, which hold any
//! place of any ground to the millimetre, but the GPU draws in `f32`, which holds a place to the
//! millimetre only within a few kilometres of where it is told from. So everything the views see
//! is placed from an origin near the eye: it stays where it is while the eye roams within
//! [`ORIGIN_REACH`] of it, and once the eye roams farther it moves to the eye, everything placed
//! from it moving with it, so nothing drawn ever lies far from where it is told from. On ground
//! no wider than the reach, it never moves from the ground's corner.
//!
//! As the origin moves, every entity placed from it stands that much nearer it, and whatever
//! keeps places of its own told from the origin hears [`OriginMoved`] and lays them anew. What
//! the GPU holds in numbers (the props, the grass) is told from anchors of its own on the ground,
//! told afresh from the origin every frame, so none of it is written again.

use bevy::ecs::entity::EntityHashSet;
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};

use crate::core::math::Pos;
use crate::core::units::Meters;

/// How far the eye may roam from the origin before the origin moves to it: a position told from
/// it holds to the millimetre or two.
pub const ORIGIN_REACH: Meters = Meters(16384.0);

/// The step a view tells positions in at its coarsest, with its eye as far from the origin as it
/// roams. Of two surfaces lying nearer one another than this, a view can't tell which lies over
/// the other, and draws them through one another.
pub const COARSEST_STEP: Meters = Meters(ORIGIN_REACH.0 * f32::EPSILON as f64);

/// Where a world's views tell positions from: the ground's corner until the eye first roams past
/// [`ORIGIN_REACH`] of it. Each world keeps its own, and the render world draws each frame from
/// the one it was extracted with.
#[derive(Resource, ExtractResource, Clone, Copy, Debug, PartialEq)]
#[extract_app(RenderApp)]
pub struct RenderOrigin(Pos<Meters>);

impl Default for RenderOrigin {
    fn default() -> RenderOrigin {
        RenderOrigin::CORNER
    }
}

impl RenderOrigin {
    /// The origin at the ground's corner, where every world's starts.
    pub const CORNER: RenderOrigin = RenderOrigin(Pos::new(0.0, 0.0));

    /// Where on the ground it lies.
    pub fn at(&self) -> Pos<Meters> {
        self.0
    }

    /// A point of the ground `height` above it, in the world the camera sees: x east, y up, z
    /// south, told from the origin.
    pub fn world_point(&self, at: Pos<Meters>, height: Meters) -> Vec3 {
        Vec3::new(
            (at.x - self.0.x) as f32,
            height.0 as f32,
            (at.y - self.0.y) as f32,
        )
    }

    /// Where a point of the world the camera sees, told from the origin, lies in the area: x
    /// east, y up, z south.
    pub fn world_space(&self, point: Vec3) -> DVec3 {
        DVec3::new(
            f64::from(point.x) + self.0.x,
            f64::from(point.y),
            f64::from(point.z) + self.0.y,
        )
    }

    /// A point in the world's own metres (x east, y up, z south), told from the origin.
    pub fn render_point(&self, at: DVec3) -> Vec3 {
        Vec3::new(
            (at.x - self.0.x) as f32,
            at.y as f32,
            (at.z - self.0.y) as f32,
        )
    }

    /// The place on the ground under a point of the world the camera sees, told from the origin.
    pub fn ground_pos(&self, point: Vec3) -> Pos<Meters> {
        Pos::new(f64::from(point.x) + self.0.x, f64::from(point.z) + self.0.y)
    }

    /// How far into a stretch `period` long, east and south, the origin lies: what a pattern
    /// repeating every `period` over the ground is shifted by, drawn from the origin, to lie where
    /// it lies on the ground. Worked out in the world's own metres, so it holds however far out
    /// the origin is.
    pub fn within(&self, period: Meters) -> Vec2 {
        Vec2::new(
            self.0.x.rem_euclid(period.0) as f32,
            self.0.y.rem_euclid(period.0) as f32,
        )
    }

    /// A ground point, told from the origin.
    pub fn ground_point(&self, at: Pos<Meters>) -> Vec2 {
        Vec2::new((at.x - self.0.x) as f32, (at.y - self.0.y) as f32)
    }

    /// A ray of the world the camera sees, told from the origin, in the world's own metres.
    pub fn ray(&self, ray: Ray3d) -> WorldRay {
        WorldRay {
            origin: self.world_space(ray.origin),
            direction: ray.direction.as_dvec3(),
        }
    }

    /// The origin a view looking at `at` tells positions from, with no other to keep to: the
    /// nearest of a grid of them [`ORIGIN_REACH`] apart, one at the ground's corner. An eye it
    /// moves to lies at most half the reach from it, so the eye roams at least half the reach
    /// back before it moves again, however the eye wanders where two of them meet.
    pub fn around(at: Pos<Meters>) -> RenderOrigin {
        let step = ORIGIN_REACH.0;
        let snapped = |along: f64| (along / step).round() * step;
        RenderOrigin(Pos::new(snapped(at.x), snapped(at.y)))
    }

    /// Moves to the origin [`RenderOrigin::around`] `eye` when `eye` lies past the reach of where
    /// it is: none where it stays.
    pub fn follow(&mut self, eye: Pos<Meters>) -> Option<()> {
        let reach = ORIGIN_REACH.0;
        if (eye.x - self.0.x).abs() <= reach && (eye.y - self.0.y).abs() <= reach {
            return None;
        }
        *self = RenderOrigin::around(eye);
        Some(())
    }
}

/// A ray in the world's own metres: from `origin`, a unit along `direction` each metre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldRay {
    pub origin: DVec3,
    pub direction: DVec3,
}

impl WorldRay {
    /// The place on the ground under the point `along` it.
    pub fn landing(&self, along: f64) -> Pos<Meters> {
        let at = self.origin + self.direction * along;
        Pos::new(at.x, at.z)
    }
}

/// Where something stands in the world, in its own metres: its foot over the ground point `at`,
/// `foot` high, turned and sized as its model is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldPlace {
    pub at: Pos<Meters>,
    pub foot: Meters,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl WorldPlace {
    /// Standing upright, its foot `foot` high over `at`, as its model is.
    pub fn at(at: Pos<Meters>, foot: Meters) -> WorldPlace {
        WorldPlace {
            at,
            foot,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }

    /// The same, `scale` times as big as its model.
    pub fn scaled(self, scale: f32) -> WorldPlace {
        WorldPlace {
            scale: Vec3::splat(scale),
            ..self
        }
    }

    /// The transform it stands with in the world the camera sees, told from `origin`.
    pub fn transform(&self, origin: &RenderOrigin) -> Transform {
        Transform {
            translation: origin.world_point(self.at, self.foot),
            ..self.local()
        }
    }

    /// The transform it stands with, told from its place on the ground.
    pub fn local(&self) -> Transform {
        Transform {
            translation: Vec3::new(0.0, self.foot.0 as f32, 0.0),
            rotation: self.rotation,
            scale: self.scale,
        }
    }

    /// The point of its model over the ground point `ground`, `height` high.
    pub fn into_model(&self, ground: Pos<Meters>, height: Meters) -> Vec3 {
        let offset = Vec3::new(
            (ground.x - self.at.x) as f32,
            (height.0 - self.foot.0) as f32,
            (ground.y - self.at.y) as f32,
        );
        (self.rotation.inverse() * offset) / self.scale
    }

    /// Where the point `local` of its model lies, in the world's own metres.
    pub fn out_of_model(&self, local: Vec3) -> DVec3 {
        let offset = (self.rotation * (local * self.scale)).as_dvec3();
        DVec3::new(self.at.x, self.foot.0, self.at.y) + offset
    }
}

pub struct OriginPlugin;

impl Plugin for OriginPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OriginMoved>()
            .init_resource::<RenderOrigin>()
            .add_plugins(ExtractResourcePlugin::<RenderOrigin>::default())
            .add_systems(
                PostUpdate,
                follow_eye
                    .in_set(OriginSystems)
                    .before(bevy::transform::TransformSystems::Propagate),
            );
    }
}

/// Where the origin follows the eye: once the eye's camera is placed for the frame, before what
/// is placed is worked out for the views.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OriginSystems;

/// The camera whose eye the views' origin follows: the one a player or a designer looks through.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct OriginEye;

/// Moves the origin to the eye once the eye roams past its reach, as the eye's camera stands
/// once it is placed for the frame.
fn follow_eye(world: &mut World) {
    let mut eyes = world.query_filtered::<(&Transform, &Camera), With<OriginEye>>();
    let Some(eye) = eyes
        .iter(world)
        .find(|(_, camera)| camera.is_active)
        .map(|(placed, _)| placed.translation)
    else {
        return;
    };
    let origin = *world.resource::<RenderOrigin>();
    let mut moved = origin;
    if moved.follow(origin.ground_pos(eye)).is_some() {
        move_origin(world, moved);
    }
}

/// Moves the origin `to` where it is told, and everything placed from it with it: every entity
/// hanging under nothing or under an [`OriginFrame`], and every place as last worked out but a
/// frame's, stands that much nearer it, and the views forget what they drew from the old one.
pub fn move_origin(world: &mut World, to: RenderOrigin) {
    let from = *world.resource::<RenderOrigin>();
    if from == to {
        return;
    }
    *world.resource_mut::<RenderOrigin>() = to;
    let moved = Vec2::new((to.0.x - from.0.x) as f32, (to.0.y - from.0.y) as f32);
    let by = Vec3::new(moved.x, 0.0, moved.y);
    let frames: EntityHashSet = world
        .query_filtered::<Entity, With<OriginFrame>>()
        .iter(world)
        .collect();
    let mut placed = world
        .query_filtered::<(&mut Transform, Option<&ChildOf>), (Without<OriginFrame>, Placed)>();
    for (mut transform, parent) in placed.iter_mut(world) {
        if parent.is_none_or(|parent| frames.contains(&parent.parent())) {
            transform.translation -= by;
        }
    }
    let mut globals =
        world.query_filtered::<&mut GlobalTransform, (Without<OriginFrame>, Placed)>();
    for mut global in globals.iter_mut(world) {
        let mut affine = global.affine();
        affine.translation -= Vec3A::from(by);
        *global = GlobalTransform::from(affine);
    }
    super::camera::forget_history(world);
    world.write_message(OriginMoved(moved));
}

/// What hangs under it is placed from the origin, as if it hung under nothing: it stands at the
/// origin for good, and as the origin moves, what hangs right under it moves instead.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct OriginFrame;

/// What the world places from the origin: everything but the flat picture the views are shown on.
type Placed = (Without<Camera2d>, Without<Mesh2d>);

/// Told whenever the origin moves, by how far along the ground, east and south: everything
/// placed from it stands that much nearer it, and whatever keeps positions of its own told from
/// the origin lays them anew.
#[derive(Message, Clone, Copy, Debug)]
pub struct OriginMoved(pub Vec2);
