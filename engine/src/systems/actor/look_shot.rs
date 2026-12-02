//! The shot a look is made or changed in, wherever that is: close on the body that wears it, in
//! the middle of the room the windows on screen leave free, so a new character's look and a look
//! changed in the world are seen alike.

use bevy::prelude::*;
use ui::egui;

use super::Appearance;
use super::look::LookFraming;
use super::model::ActorModel;
use super::portrait;
use crate::core::content::Content;
use crate::core::render::world::body::Body;
use crate::core::render::{CameraRig, Shot, facing_rotation, free_room};
use crate::core::units::Radians;

/// The body a look is shot on.
pub struct LookSubject<'a> {
    /// The body drawn, once it stands.
    pub body: Option<Entity>,
    pub feet: Vec3,
    /// The camera stands straight in front of a body facing this way.
    pub seen_from: Radians,
    pub appearance: &'a Appearance,
    pub framing: LookFraming,
}

/// The shot of `subject` through a window of `size` that `covered` stands over: what it frames
/// fills the height of the largest room the covered rects leave free as its framing asks, in the
/// middle of that room. It frames the whole body, or the face as it is posed now, or as its
/// portrait frames it until it is drawn.
pub fn look_shot(world: &World, subject: LookSubject, size: Vec2, covered: &[egui::Rect]) -> Shot {
    let content = world.resource::<Content>();
    let fov = world.resource::<CameraRig>().framing().fov;
    let lens = 2.0 * (fov.radians().0 / 2.0).tan();
    let face = match subject.framing {
        LookFraming::Face => face(world, &subject),
        LookFraming::Body => None,
    };
    let (middle, span, fill) = face.unwrap_or_else(|| {
        let tall = subject.appearance.hitbox(content).0.height.0 as f32;
        (subject.feet + Vec3::Y * tall * BODY_AIM, tall, BODY_FILL)
    });
    let whole = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.x, size.y));
    let free = Some(free_room(size, covered))
        .filter(|room| room.is_positive())
        .unwrap_or(whole);
    let away = span * size.y / (fill * free.height() * lens);
    let per_point = away * lens / size.y;
    let toward = facing_rotation(subject.seen_from) * Vec3::Z;
    let right = Vec3::Y.cross(toward).normalize_or_zero();
    let off = free.center() - whole.center();
    let target = middle - right * off.x * per_point + Vec3::Y * off.y * per_point;
    let rise = match face {
        Some(_) => 0.0,
        None => span * (BODY_EYE - BODY_AIM),
    };
    Shot {
        eye: target + toward * away + Vec3::Y * rise,
        target,
    }
}

/// The middle of the subject's face, how much it spans and how much of the room it fills: as it
/// is posed now once it is drawn, at rest as its portrait frames it until then. None when the
/// body shows no face.
fn face(world: &World, subject: &LookSubject) -> Option<(Vec3, f32, f32)> {
    let content = world.resource::<Content>();
    let meshes = portrait::face_meshes(content, subject.appearance);
    let corners: Vec<Vec3> = subject
        .body
        .and_then(|body| world.get::<Body>(body))
        .map(|drawn| drawn.drawn_boxes_of(world, &meshes))
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    if !corners.is_empty() {
        let low = corners.iter().fold(Vec3::MAX, |low, at| low.min(*at));
        let high = corners.iter().fold(Vec3::MIN, |high, at| high.max(*at));
        return Some(((low + high) / 2.0, (high - low).max_element(), FACE_FILL));
    }
    let rest = portrait::frame_of(content, subject.appearance, LookFraming::Face)?;
    let model = ActorModel::get(content, subject.appearance.model);
    let scale = model.scale() * subject.appearance.size.0;
    Some((
        subject.feet + Vec3::Y * rest.center.y * scale,
        rest.side * scale,
        FACE_FILL,
    ))
}

/// How much of the free room's height a body fills.
const BODY_FILL: f32 = 0.63;
/// How high on a body the shot of it looks, and how high its eye stands, of the body's height.
const BODY_AIM: f32 = 0.5;
const BODY_EYE: f32 = 0.7;
/// How much of the free room's height a face fills.
const FACE_FILL: f32 = 0.4;
