//! The handles a held item is moved and turned in the hand by: an arrow along each axis of the frame
//! its grip is told in, and a knob on a ring round each.

use bevy::math::{EulerRot, Mat4, Quat, Vec3};
use engine::core::units::{Degrees, Meters};
use engine::systems::actor::skeleton::{LocalOffset, LocalTurn};
use engine::systems::item::Grip;
use ui::egui::{self, Color32, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use ui::{ink, theme};

use crate::shown::ShownHandle;

const ARROW: f32 = 0.22;
const RING: f32 = 0.16;
/// How big the part of a handle is that is pressed.
const KNOB: f32 = 14.0;
/// How many points a ring is drawn through.
const RING_POINTS: usize = 48;
const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const INKS: [Color32; 3] = [theme::DANGER, theme::OK, ink::TYRIAN];

/// A handle as it was taken hold of: the grip then, and where along the handle the pointer was.
#[derive(Clone, Copy)]
struct Hold {
    grip: Grip,
    at: f32,
}

/// Draws the handles of `grip` over the picture in `rect`, `through` taking a point of the frame
/// the grip is told in to it: the grip as they are dragged to, and where each is.
pub(super) fn handles(
    ui: &mut Ui,
    rect: Rect,
    through: Mat4,
    grip: &Grip,
) -> (Option<Grip>, Vec<ShownHandle>) {
    let view = Seen { rect, through };
    let mut changed = None;
    let mut shown = Vec::new();
    let origin = Vec3::from(grip.offset.array());
    for axis in 0..AXES.len() {
        let names = [
            ["Move across", "Move along", "Move out"][axis],
            ["Turn over", "Turn round", "Turn aside"][axis],
        ];
        let from = view.at(origin);
        let tip = view.at(origin + AXES[axis] * ARROW);
        if let (Some(from), Some(tip)) = (from, tip) {
            let along = |pointer: Pos2| {
                let line = tip - from;
                (pointer - from).dot(line) / line.length_sq().max(1.0) * ARROW
            };
            let stroke = Stroke::new(2.0, INKS[axis]);
            ui.painter_at(rect).line_segment([from, tip], stroke);
            let pulled = dragged(ui, (names[0], INKS[axis]), tip, grip, along);
            shown.push(told(names[0], tip, pulled.is_some()));
            if let Some((held, now)) = pulled {
                let mut offset = held.grip.offset;
                let moved = f64::from(now - held.at) + offset.0[axis].0;
                offset.0[axis] = Meters((moved * 1000.0).round() / 1000.0);
                changed = Some(Grip {
                    offset: LocalOffset(offset.0),
                    ..held.grip
                });
            }
        }
        let ring = ring_of(grip, axis);
        let points: Vec<Option<Pos2>> = (0..=RING_POINTS)
            .map(|step| view.at(ring(turned(step))))
            .collect();
        for pair in points.windows(2) {
            if let [Some(one), Some(other)] = pair {
                let stroke = Stroke::new(1.0, INKS[axis].gamma_multiply(0.6));
                ui.painter_at(rect).line_segment([*one, *other], stroke);
            }
        }
        let nearest = |pointer: Pos2| {
            let far = |step: &usize| {
                points[*step].map_or(f32::INFINITY, |point| point.distance_sq(pointer))
            };
            let steps = 0..RING_POINTS;
            turned(
                steps
                    .min_by(|one, other| far(one).total_cmp(&far(other)))
                    .unwrap_or_default(),
            )
        };
        let Some(knob) = points[RING_POINTS / 8] else {
            continue;
        };
        let pulled = dragged(ui, (names[1], INKS[axis]), knob, grip, nearest);
        shown.push(told(names[1], knob, pulled.is_some()));
        if let Some((held, now)) = pulled {
            let mut turn = held.grip.turn;
            let whole = (turn.0[axis].0 + now - held.at).round();
            turn.0[axis] = Degrees((whole + 180.0).rem_euclid(360.0) - 180.0);
            changed = Some(Grip {
                turn: LocalTurn(turn.0),
                ..held.grip
            });
        }
    }
    (changed.filter(|changed| changed != grip), shown)
}

fn told(name: &str, at: Pos2, picked: bool) -> ShownHandle {
    ShownHandle {
        moves: name.to_owned(),
        picked,
        at,
    }
}

/// The picture and what takes a point of the grip's frame to it.
struct Seen {
    rect: Rect,
    through: Mat4,
}

impl Seen {
    fn at(&self, point: Vec3) -> Option<Pos2> {
        let clip = self.through * point.extend(1.0);
        (clip.w > 0.0).then(|| {
            let across = Vec2::new(clip.x / clip.w + 1.0, 1.0 - clip.y / clip.w) / 2.0;
            self.rect.min + across * self.rect.size()
        })
    }
}

fn turned(step: usize) -> f32 {
    step as f32 * 360.0 / RING_POINTS as f32
}

/// The ring round `axis` of the turns of `grip`, which are made one after another: by degrees.
fn ring_of(grip: &Grip, axis: usize) -> impl Fn(f32) -> Vec3 {
    let [x, y, _] = grip.turn.array().map(f32::to_radians);
    let before = match axis {
        0 => Quat::IDENTITY,
        1 => Quat::from_rotation_x(x),
        _ => Quat::from_euler(EulerRot::XYZ, x, y, 0.0),
    };
    let origin = Vec3::from(grip.offset.array());
    let round = AXES[axis];
    let first = AXES[(axis + 1) % AXES.len()] * RING;
    move |degrees| {
        let turn = Quat::from_axis_angle(round, degrees.to_radians());
        origin + before * (turn * first)
    }
}

/// The knob of the handle `name` at `at`: while it is dragged, how it was taken hold of and where
/// along the handle, as `along` tells it, the pointer is.
fn dragged(
    ui: &mut Ui,
    (name, ink): (&str, Color32),
    at: Pos2,
    grip: &Grip,
    along: impl Fn(Pos2) -> f32,
) -> Option<(Hold, f32)> {
    let id: Id = ui.id().with(("grip handle", name));
    let knob = Rect::from_center_size(at, Vec2::splat(KNOB));
    let response = ui
        .interact(knob, id, Sense::drag())
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text(name);
    let lit = response.hovered() || response.dragged();
    let radius = if lit { KNOB / 2.0 } else { KNOB / 3.0 };
    ui.painter().circle_filled(at, radius, ink);
    let pointer = response.interact_pointer_pos()?;
    if response.drag_started() {
        let hold = Hold {
            grip: *grip,
            at: along(pointer),
        };
        ui.data_mut(|data| data.insert_temp(id, hold));
    }
    let hold = ui.data(|data| data.get_temp::<Hold>(id))?;
    response.dragged().then(|| (hold, along(pointer)))
}
