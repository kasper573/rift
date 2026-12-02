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

use std::sync::atomic::{AtomicU64, Ordering};

use bevy::prelude::*;
use bevy::render::{ExtractSchedule, RenderApp};

use crate::core::math::Pos;
use crate::core::units::Meters;

/// How far the eye may roam from the origin before the origin moves to it: a position told from
/// it holds to the millimetre or two.
pub const ORIGIN_REACH: Meters = Meters(16384.0);

/// Where the views tell positions from now.
pub fn render_origin() -> Pos<Meters> {
    Pos::new(
        f64::from_bits(ORIGIN_X.load(Ordering::Relaxed)),
        f64::from_bits(ORIGIN_Y.load(Ordering::Relaxed)),
    )
}

/// Moves the origin to `eye`, to a whole step of [`ORIGIN_REACH`], when `eye` lies past the reach
/// of where it is: by how far it moved, none where it stays.
pub fn follow(eye: Pos<Meters>) -> Option<Vec2> {
    let origin = render_origin();
    let reach = ORIGIN_REACH.0;
    if (eye.x - origin.x).abs() <= reach && (eye.y - origin.y).abs() <= reach {
        return None;
    }
    let to = Pos::<Meters>::new(
        (eye.x / reach).round() * reach,
        (eye.y / reach).round() * reach,
    );
    ORIGIN_X.store(to.x.to_bits(), Ordering::Relaxed);
    ORIGIN_Y.store(to.y.to_bits(), Ordering::Relaxed);
    Some(Vec2::new(
        (to.x - origin.x) as f32,
        (to.y - origin.y) as f32,
    ))
}

/// Puts the origin back at the ground's corner, as a ground is first shown: by how far it moved.
pub fn reset() -> Vec2 {
    let origin = render_origin();
    ORIGIN_X.store(0f64.to_bits(), Ordering::Relaxed);
    ORIGIN_Y.store(0f64.to_bits(), Ordering::Relaxed);
    Vec2::new(-origin.x as f32, -origin.y as f32)
}

/// Where the views told positions from in the frame the render world draws, as it was when the
/// frame was extracted.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawnOrigin(pub Pos<Meters>);

pub struct OriginPlugin;

impl Plugin for OriginPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OriginMoved>()
            .add_systems(First, follow_eye);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .init_resource::<DrawnOrigin>()
                .add_systems(ExtractSchedule, extract_origin);
        }
    }
}

/// The camera whose eye the views' origin follows: the one a player or a designer looks through.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct OriginEye;

/// Moves the origin to the eye once the eye roams past its reach, and everything placed from it
/// with it: every entity the world places from the origin, and its place as last worked out,
/// stands that much nearer it, and the views forget what they drew from the old one.
fn follow_eye(world: &mut World) {
    let mut eyes = world.query_filtered::<(&GlobalTransform, &Camera), With<OriginEye>>();
    let Some(eye) = eyes
        .iter(world)
        .find(|(_, camera)| camera.is_active)
        .map(|(placed, _)| placed.translation())
    else {
        return;
    };
    let origin = render_origin();
    let at = Pos::new(f64::from(eye.x) + origin.x, f64::from(eye.z) + origin.y);
    let Some(moved) = follow(at) else {
        return;
    };
    let by = Vec3::new(moved.x, 0.0, moved.y);
    let mut roots = world.query_filtered::<&mut Transform, (Without<ChildOf>, Placed)>();
    for mut transform in roots.iter_mut(world) {
        transform.translation -= by;
    }
    let mut globals = world.query_filtered::<&mut GlobalTransform, Placed>();
    for mut global in globals.iter_mut(world) {
        let mut affine = global.affine();
        affine.translation -= Vec3A::from(by);
        *global = GlobalTransform::from(affine);
    }
    super::camera::forget_history(world);
    world.write_message(OriginMoved(moved));
}

/// What the world places from the origin: everything but the flat picture the views are shown on.
type Placed = (Without<Camera2d>, Without<Mesh2d>);

fn extract_origin(mut drawn: ResMut<DrawnOrigin>) {
    drawn.0 = render_origin();
}

/// Told whenever the origin moves, by how far along the ground, east and south: everything
/// placed from it stands that much nearer it, and whatever keeps positions of its own told from
/// the origin lays them anew.
#[derive(Message, Clone, Copy, Debug)]
pub struct OriginMoved(pub Vec2);

static ORIGIN_X: AtomicU64 = AtomicU64::new(0);
static ORIGIN_Y: AtomicU64 = AtomicU64::new(0);
