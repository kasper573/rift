//! A model's hitbox on a stage: the capsule the game picks and hits the body by, drawn round where
//! the body stands, picked by a click on its outline, sized by its two handles, and set by number.

use std::ops::RangeInclusive;

use engine::core::geometry::Capsule;
use engine::core::math::{Offset, Pos};
use engine::core::units::Meters;
use engine::systems::actor::body::{HITBOX_HEIGHTS, HITBOX_RADII};
use ui::egui::{self, Pos2, Response, Stroke, Ui, Vec2};
use ui::input::NumberField;
use ui::{drag, form, theme};

use super::super::area::camera::AreaCanvas;
use super::super::stage;

/// How near the pointer, in points, takes a handle or the outline.
const REACH: f32 = 8.0;
const DASH: f32 = 6.0;
const GAP: f32 = 4.0;

/// The handle of a stage's hitbox being dragged.
#[derive(Default)]
pub struct HitboxHandles {
    drag: Option<Drag>,
}

impl HitboxHandles {
    /// Whether a handle of the hitbox is being dragged.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Drops the drag under way, for a stage no longer showing the hitbox.
    pub(crate) fn let_go(&mut self) {
        self.drag = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Radius,
    Height,
}

impl Handle {
    /// What it moves, in words.
    pub fn moves(self) -> &'static str {
        match self {
            Handle::Radius => "Hitbox radius",
            Handle::Height => "Hitbox height",
        }
    }
}

/// A handle being dragged, and the capsule as the drag has sized it.
struct Drag {
    handle: Handle,
    hitbox: Capsule,
}

/// What the pointer did to the hitbox this frame: picked it, or sized it once a drag let go.
#[derive(Default)]
pub struct Touched {
    pub picked: bool,
    pub sized: Option<Capsule>,
    /// Where each of its handles stands.
    pub handles: Vec<(Handle, Pos2)>,
}

/// Draws `hitbox` round a body standing on the ground at `at` over `canvas`, as `chosen` or not,
/// and gives what the pointer on `response` did to it.
pub fn overlay(
    ui: &Ui,
    canvas: &AreaCanvas,
    response: &Response,
    at: Pos<Meters>,
    hitbox: Capsule,
    chosen: bool,
    handles: &mut HitboxHandles,
) -> Touched {
    let working = handles.drag.as_ref().map_or(hitbox, |drag| drag.hitbox);
    let painter = ui.painter_at(canvas.screen);
    let ink = if chosen {
        theme::ACCENT
    } else {
        ui::ink::wash(theme::ACCENT, 0.7)
    };
    let stroke = Stroke::new(if chosen { 1.5 } else { 1.0 }, ink);
    let (sin, cos) = f64::from(canvas.camera.yaw.0).sin_cos();
    let right = Offset::<Meters>::new(cos, -sin);
    let mut outline: Vec<[Pos2; 2]> = Vec::new();
    for level in [0.0, working.height.0 / 2.0, working.height.0] {
        let lift = canvas.lifted(at, Meters(level)) - canvas.to_screen(at);
        let ring: Vec<Pos2> = canvas
            .circle(at, working.radius.0)
            .into_iter()
            .map(|point| point + lift)
            .collect();
        outline.extend(
            ring.iter()
                .zip(ring.iter().cycle().skip(1))
                .map(|(a, b)| [*a, *b]),
        );
        painter.extend(egui::Shape::dashed_line(&closed(ring), stroke, DASH, GAP));
    }
    for side in [-1.0, 1.0] {
        let foot = at + right * (working.radius.0 * side);
        let side = [canvas.to_screen(foot), canvas.lifted(foot, working.height)];
        painter.extend(egui::Shape::dashed_line(&side, stroke, DASH, GAP));
        outline.push(side);
    }
    let radius_handle = canvas.to_screen(at + right * working.radius.0);
    let height_handle = canvas.lifted(at, working.height);
    let pointer = response
        .hover_pos()
        .or_else(|| response.interact_pointer_pos());
    let stood = [
        (Handle::Radius, radius_handle),
        (Handle::Height, height_handle),
    ];
    let handle_at = |pointer: Pos2| drag::nearest(stood, pointer, REACH);
    let hot = pointer.and_then(handle_at);
    let held = handles.drag.as_ref().map(|drag| drag.handle);
    for (handle, place) in stood {
        stage::handle(
            &painter,
            place,
            hot == Some(handle) || held == Some(handle),
            ink,
        );
    }
    let mut touched = Touched {
        handles: stood.to_vec(),
        ..Touched::default()
    };
    if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        touched.picked = hot.is_some()
            || outline
                .iter()
                .any(|[a, b]| distance_to_segment(pointer, *a, *b) <= REACH);
    }
    let pressed = drag::pressed_on(response, handle_at);
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(handle) = pressed
    {
        handles.drag = Some(Drag {
            handle,
            hitbox: working,
        });
        touched.picked = true;
    }
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some(drag) = &mut handles.drag
    {
        match drag.handle {
            Handle::Radius => {
                if let Some(pointer) = response.interact_pointer_pos()
                    && let Some(ground) = canvas.to_ground(pointer)
                {
                    drag.hitbox.radius = Meters(within(&HITBOX_RADII, (ground - at).length()));
                }
            }
            Handle::Height => {
                if let Some(height) = response
                    .interact_pointer_pos()
                    .and_then(|pointer| height_under(canvas, at, pointer))
                {
                    drag.hitbox.height = Meters(within(&HITBOX_HEIGHTS, height.0));
                }
            }
        }
        painter.text(
            height_handle + Vec2::new(10.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            across_and_tall(drag.hitbox),
            egui::FontId::monospace(11.0),
            theme::TEXT,
        );
        ui.ctx().request_repaint();
    }
    if response.drag_stopped()
        && let Some(drag) = handles.drag.take()
    {
        let whole = |size: Meters| Meters((size.0 * 100.0).round() / 100.0);
        touched.sized = Some(Capsule {
            radius: whole(drag.hitbox.radius),
            height: whole(drag.hitbox.height),
        });
    }
    touched
}

/// The hitbox's sizes as number fields, giving the capsule as they leave it when one changed.
pub fn fields(ui: &mut Ui, hitbox: Capsule) -> Option<Capsule> {
    let mut edited = hitbox;
    for (label, value, range) in [
        ("radius · m", &mut edited.radius, HITBOX_RADII),
        ("height · m", &mut edited.height, HITBOX_HEIGHTS),
    ] {
        form::kv(ui, label, |ui| {
            NumberField::new(label, &mut value.0).range(range).show(ui);
        });
    }
    form::hint(
        ui,
        "The game picks and hits the body by this capsule. Drag its side handle on the stage for \
         the radius and its top handle for the height.",
    );
    (edited != hitbox).then_some(edited)
}

/// How high over `at` the pointer points on the upright that stands there: none where the camera
/// looks straight down it.
fn height_under(canvas: &AreaCanvas, at: Pos<Meters>, pointer: Pos2) -> Option<Meters> {
    let foot = canvas.world_point(at, canvas.ground().height_at(at));
    let ray = canvas.ray(pointer);
    let facing = canvas.transform().forward().with_y(0.0);
    let along = facing.dot(*ray.direction);
    let height = ray.get_point(facing.dot(foot - ray.origin) / along).y - foot.y;
    (along > f32::EPSILON).then_some(Meters(f64::from(height)))
}

fn closed(mut ring: Vec<Pos2>) -> Vec<Pos2> {
    ring.extend(ring.first().copied());
    ring
}

fn across_and_tall(hitbox: Capsule) -> String {
    format!(
        "{:.2} m across · {:.2} m tall",
        hitbox.radius.0 * 2.0,
        hitbox.height.0
    )
}

fn within(range: &RangeInclusive<f64>, value: f64) -> f64 {
    value.clamp(*range.start(), *range.end())
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() <= f32::EPSILON {
        0.0
    } else {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    };
    (p - (a + ab * t)).length()
}
