//! Where the views tell positions from. The world is measured in `f64` metres, which hold any
//! place of any ground to the millimetre, but the GPU draws in `f32`, which holds a place to the
//! millimetre only within a few kilometres of where it is told from. So everything the views see
//! is placed from an origin near the eye: it stays where it is while the eye roams within
//! [`ORIGIN_REACH`] of it, and once the eye roams farther it moves to the eye, everything placed
//! from it moving with it, so nothing drawn ever lies far from where it is told from. On ground
//! no wider than the reach, it never moves from the ground's corner.

use std::sync::atomic::{AtomicU64, Ordering};

use bevy::prelude::*;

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

/// Told whenever the origin moves, by how far along the ground, east and south: everything
/// placed from it stands that much nearer it, and whatever keeps positions of its own told from
/// the origin lays them anew.
#[derive(Message, Clone, Copy, Debug)]
pub struct OriginMoved(pub Vec2);

static ORIGIN_X: AtomicU64 = AtomicU64::new(0);
static ORIGIN_Y: AtomicU64 = AtomicU64::new(0);
