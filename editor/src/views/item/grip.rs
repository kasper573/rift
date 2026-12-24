//! The handles a held item is moved and turned in the hand by: an arrow along each axis of the frame
//! its grip is told in, and a knob on a ring round each.

use bevy::math::{EulerRot, Mat4, Quat, Vec3};
use engine::core::units::{Degrees, Meters};
use engine::systems::actor::skeleton::{LocalOffset, LocalTurn};
use engine::systems::item::Grip;
use ui::egui::{self, Color32, Id, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use ui::{ink, theme};

use crate::shown::ShownHandle;

/// How far from where the item is held the arrows end and the rings run, in points: as far however
/// small the hand stands in the picture.
const ARROW: f32 = 84.0;
const RING: f32 = 50.0;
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
    let origin = Vec3::from(grip.offset.array());
    let Some((center, point)) = view.at(origin).zip(view.metres_a_point(origin)) else {
        return (None, Vec::new());
    };
    let rings = [0, 1, 2].map(|axis| ring_of(grip, axis, RING * point));
    let in_sight = |at: &Pos2| rect.shrink(KNOB / 2.0).contains(*at);
    let knobs = Knobs::of(
        ui,
        |axis, sign| {
            let reach = AXES[axis] * sign * ARROW * point;
            view.at(origin + reach).filter(in_sight)
        },
        |axis, step| view.at(rings[axis](turned(step))).filter(in_sight),
    );
    let mut changed = None;
    let mut shown = Vec::new();
    for axis in 0..AXES.len() {
        let names = [
            ["Move across", "Move along", "Move out"][axis],
            ["Turn over", "Turn round", "Turn aside"][axis],
        ];
        let reach = ARROW * point * knobs.signs[axis];
        if let Some(tip) = view.at(origin + AXES[axis] * reach) {
            // From where the frame starts, since the item and its handles follow the pointer.
            let along = |pointer: Pos2| {
                let line = tip - center;
                origin[axis] + (pointer - center).dot(line) / line.length_sq().max(1.0) * reach
            };
            let stroke = Stroke::new(2.0, INKS[axis]);
            ui.painter_at(rect).line_segment([center, tip], stroke);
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
        let points: Vec<Option<Pos2>> = (0..=RING_POINTS)
            .map(|step| view.at(rings[axis](turned(step))))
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
        let Some(knob) = points[knobs.steps[axis]] else {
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

/// Where along its arrow or its ring each handle is pressed: where it lies farthest from the
/// others, since any of them can point at the eye.
#[derive(Clone, Copy, Default)]
struct Knobs {
    /// Which end of its axis each arrow points to.
    signs: [f32; 3],
    /// Which point of its ring each knob stands at.
    steps: [usize; 3],
}

impl Knobs {
    /// Those `tip` and `ring` place on the picture; as they were for as long as the pointer is
    /// down, so none leaves the hand that drags it.
    fn of(
        ui: &Ui,
        tip: impl Fn(usize, f32) -> Option<Pos2>,
        ring: impl Fn(usize, usize) -> Option<Pos2>,
    ) -> Knobs {
        let id = ui.id().with("grip knobs");
        let held = ui.input(|input| input.pointer.any_down());
        if let Some(known) = ui.data(|data| data.get_temp::<Knobs>(id)).filter(|_| held) {
            return known;
        }
        let nearest = |at: Pos2, others: &[Pos2]| {
            let apart = others.iter().map(|other| other.distance(at));
            apart.fold(f32::INFINITY, f32::min)
        };
        let tips = |signs: [f32; 3]| -> Vec<Pos2> {
            let each = (0..AXES.len()).filter_map(|axis| tip(axis, signs[axis]));
            each.collect()
        };
        let spread = |signs: &[f32; 3]| {
            let tips = tips(*signs);
            if tips.len() < AXES.len() {
                return f32::NEG_INFINITY;
            }
            let each = (0..tips.len()).map(|at| nearest(tips[at], &tips[at + 1..]));
            each.fold(f32::INFINITY, f32::min)
        };
        let end = |bit: usize, among: usize| if among >> bit & 1 == 0 { 1.0 } else { -1.0 };
        let mut signs = [1.0; 3];
        for among in 0..1 << AXES.len() {
            let other = [0, 1, 2].map(|axis| end(axis, among));
            // Only for a clear gain, so the arrows seldom point against their axes.
            if spread(&other) > spread(&signs) + KNOB {
                signs = other;
            }
        }
        let mut placed = tips(signs);
        let steps = [0, 1, 2].map(|axis| {
            let clear = |step: &usize| {
                ring(axis, *step).map_or(f32::NEG_INFINITY, |at| nearest(at, &placed))
            };
            let step = (0..RING_POINTS)
                .max_by(|one, other| clear(one).total_cmp(&clear(other)))
                .unwrap_or_default();
            placed.extend(ring(axis, step));
            step
        });
        let knobs = Knobs { signs, steps };
        ui.data_mut(|data| data.insert_temp(id, knobs));
        knobs
    }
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

    /// How long in the grip's frame what covers a point of the picture at `origin` is.
    fn metres_a_point(&self, origin: Vec3) -> Option<f32> {
        // Along three axes square to one another a length shows as twice its square in all,
        // however they are turned to the eye.
        const STEP: f32 = 0.01;
        let center = self.at(origin)?;
        let mut seen = 0.0;
        for axis in AXES {
            seen += self.at(origin + axis * STEP)?.distance_sq(center);
        }
        (seen > 0.0).then(|| STEP / (seen / 2.0).sqrt())
    }
}

fn turned(step: usize) -> f32 {
    step as f32 * 360.0 / RING_POINTS as f32
}

/// The ring round `axis` of the turns of `grip`, which are made one after another: by degrees.
fn ring_of(grip: &Grip, axis: usize, radius: f32) -> impl Fn(f32) -> Vec3 + use<> {
    let [x, y, _] = grip.turn.array().map(f32::to_radians);
    let before = match axis {
        0 => Quat::IDENTITY,
        1 => Quat::from_rotation_x(x),
        _ => Quat::from_euler(EulerRot::XYZ, x, y, 0.0),
    };
    let origin = Vec3::from(grip.offset.array());
    let round = AXES[axis];
    let first = AXES[(axis + 1) % AXES.len()] * radius;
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
