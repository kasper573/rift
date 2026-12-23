//! The handles of a body's hands and of its seat on a stage: each a point and axes on its joint. A
//! click on one picks it; the picked one is moved with G and turned with R, kept to one of its axes
//! with X, Y or Z, kept by a click and undone by Esc.

use bevy::math::{EulerRot, Mat4, Quat, Vec3};
use engine::core::units::{Degrees, Meters};
use engine::systems::actor::body::{BodyDef, Point};
use engine::systems::actor::render;
use engine::systems::actor::skeleton::{Hand, LocalOffset, LocalTurn};
use ui::egui::{self, Pos2, Stroke, Ui, Vec2};
use ui::theme;

use super::staged::Staged;
use crate::app::Editor;
use crate::keymap::EditorKey;

/// What of a body a handle places.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HandleOf {
    /// The hand at this place in the list.
    Hand(usize),
    Seat,
}

/// A point of a body as a stage shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Handle {
    pub of: HandleOf,
    pub at: Point,
    pub mirrored: bool,
}

/// The handles of `body`: its hands, then its seat.
pub fn of_body(body: &BodyDef) -> Vec<Handle> {
    let hands = body.hands.iter().enumerate().map(|(index, hand)| Handle {
        of: HandleOf::Hand(index),
        at: hand.at.clone(),
        mirrored: hand.mirrored,
    });
    let seat = body.ridden.iter().map(|ridden| Handle {
        of: HandleOf::Seat,
        at: ridden.seat.clone(),
        mirrored: false,
    });
    hands.chain(seat).collect()
}

/// How `handle` stands in the frame of its joint.
pub fn frame_of(handle: &Handle) -> Mat4 {
    render::grip_frame(&hand_at(&handle.at, handle.mirrored))
}

fn hand_at(at: &Point, mirrored: bool) -> Hand {
    Hand {
        name: String::new(),
        joint: at.joint.clone(),
        offset: at.offset,
        turn: at.turn,
        mirrored,
        strap: None,
        clasp: None,
        chest: None,
    }
}

/// The handle being moved or turned on a stage, held here until it is kept so the file is
/// written once rather than on every frame of the move.
#[derive(Default)]
pub struct Grips {
    grab: Option<Grab>,
}

impl Grips {
    /// Has the one of `handles` being moved or turned as it stands so far.
    pub fn work_on(&self, handles: &mut [Handle]) {
        let Some(grab) = &self.grab else {
            return;
        };
        if let Some(handle) = handles
            .iter_mut()
            .find(|handle| handle.of == grab.handle.of)
        {
            *handle = grab.edited.clone();
        }
    }
}

/// A handle being moved or turned: how, kept to which of its axes, it and the pointer as they were
/// when it began, and it as the pointer has moved it since.
#[derive(Clone, Debug)]
struct Grab {
    turning: bool,
    axis: Option<usize>,
    from: Option<Pos2>,
    handle: Handle,
    edited: Handle,
}

/// What the pointer did to the handles this frame: picked one, or took the click to keep a move or
/// turn, and the one it kept.
#[derive(Default)]
pub struct Touched {
    /// Where the point of each handle shows.
    pub origins: Vec<(HandleOf, Pos2)>,
    pub picked: Option<HandleOf>,
    pub claims_click: bool,
    pub kept: Option<Handle>,
}

/// How near the pointer, in points, takes a handle.
const REACH: f32 = 8.0;
/// How far a pointer's point turns a handle.
const TURN_PER_POINT: f32 = 0.5;
/// How long the drawn axes of a handle are, in metres.
const AXIS_LENGTH: f32 = 0.15;

/// Draws `handles` over `staged`, the `chosen` one moved or turned as the keys and pointer ask, and
/// gives what the pointer did to them.
pub(super) fn overlay(
    editor: &mut Editor,
    ui: &Ui,
    key: &str,
    staged: &Staged,
    handles: &[Handle],
    chosen: Option<HandleOf>,
) -> Touched {
    let mut touched = Touched::default();
    let grips = &mut editor.views.body.views.view_mut(key).grips;
    if (grips.grab.as_ref()).is_some_and(|grab| Some(grab.handle.of) != chosen) {
        grips.grab = None;
    }
    let mut origins = Vec::new();
    for handle in handles {
        let Some(joint) = staged.joint(handle.at.joint.as_str()) else {
            continue;
        };
        if Some(handle.of) == chosen {
            let origin = grab(editor, ui, key, staged, joint, handle, &mut touched);
            origins.push((handle.of, origin));
        } else {
            let origin = draw_frame(ui, staged, joint, handle, None, false);
            origins.push((handle.of, origin));
        }
    }
    if staged.response.clicked()
        && !touched.claims_click
        && let Some(pointer) = staged.response.interact_pointer_pos()
    {
        let near = origins
            .iter()
            .map(|(of, origin)| (*of, origin.distance(pointer)))
            .filter(|(_, distance)| *distance <= REACH);
        let nearest = near.min_by(|a, b| a.1.total_cmp(&b.1));
        touched.picked = nearest.map(|(of, _)| of);
    }
    touched.origins = origins;
    touched
}

/// The chosen handle drawn on its joint, moved or turned with the pointer once G or R begins it;
/// gives where its point shows.
fn grab(
    editor: &mut Editor,
    ui: &Ui,
    key: &str,
    staged: &Staged,
    joint: Mat4,
    handle: &Handle,
    touched: &mut Touched,
) -> Pos2 {
    let typing = ui.ctx().text_edit_focused();
    let (moving, turning, axis) = if typing {
        (false, false, None)
    } else {
        ui.input_mut(|i| {
            let axis = [EditorKey::AxisX, EditorKey::AxisY, EditorKey::AxisZ]
                .iter()
                .position(|key| key.consume(i));
            (
                EditorKey::GripMove.consume(i),
                EditorKey::GripTurn.consume(i),
                axis,
            )
        })
    };
    let pointer = staged
        .response
        .hover_pos()
        .or(ui.input(|i| i.pointer.latest_pos()));
    let grips = &mut editor.views.body.views.view_mut(key).grips;
    if moving || turning {
        grips.grab = Some(Grab {
            turning,
            axis: None,
            from: pointer,
            handle: handle.clone(),
            edited: handle.clone(),
        });
    }
    if let (Some(axis), Some(grab)) = (axis, grips.grab.as_mut()) {
        grab.axis = (grab.axis != Some(axis)).then_some(axis);
    }
    let Some(grab) = grips.grab.clone() else {
        return draw_frame(ui, staged, joint, handle, None, true);
    };
    let (cancel, keep) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Escape) || i.pointer.secondary_clicked(),
            i.pointer.primary_clicked() || i.key_pressed(egui::Key::Enter),
        )
    });
    let moved = match (pointer, grab.from) {
        (Some(at), Some(from)) => at - from,
        _ => Vec2::ZERO,
    };
    let mut edited = grab.handle.clone();
    if grab.turning {
        edited.at.turn = turned(staged, joint, &grab, moved);
    } else {
        edited.at.offset = shifted(staged, joint, &grab, moved);
    }
    let origin = draw_frame(ui, staged, joint, &edited, grab.axis, true);
    let grips = &mut editor.views.body.views.view_mut(key).grips;
    if cancel {
        grips.grab = None;
        return origin;
    }
    if keep {
        grips.grab = None;
        touched.kept = Some(edited);
        touched.claims_click = true;
    } else if let Some(grab) = &mut grips.grab {
        grab.edited = edited;
    }
    ui.ctx().request_repaint();
    origin
}

/// `handle` on its joint standing `joint`: its point, and its axes x red, y green, z blue, the one
/// kept to drawn longer, bold when `chosen`. Gives where its point shows.
fn draw_frame(
    ui: &Ui,
    staged: &Staged,
    joint: Mat4,
    handle: &Handle,
    axis: Option<usize>,
    chosen: bool,
) -> Pos2 {
    let frame = joint * frame_of(handle);
    let at = frame.w_axis.truncate();
    let painter = ui.painter_at(staged.rect);
    let origin = staged.project(at);
    let colours = [
        egui::Color32::from_rgb(230, 70, 70),
        egui::Color32::from_rgb(80, 200, 90),
        egui::Color32::from_rgb(80, 130, 240),
    ];
    let (width, alpha) = if chosen { (2.0, 1.0) } else { (1.0, 0.5) };
    for (index, colour) in colours.into_iter().enumerate() {
        let length = if axis == Some(index) { 4.0 } else { 1.0 } * AXIS_LENGTH;
        let direction = frame.col(index).truncate().normalize_or_zero();
        let end = staged.project(at + direction * length);
        painter.line_segment(
            [origin, end],
            Stroke::new(width, ui::ink::wash(colour, alpha)),
        );
    }
    if chosen {
        painter.circle_filled(origin, 4.0, theme::ACCENT);
    } else {
        painter.circle_stroke(origin, 3.5, Stroke::new(1.5, theme::ACCENT));
    }
    origin
}

/// The handle's offset once the pointer has moved `moved` since the grab began: along its kept axis,
/// or across the screen's plane, in the joint's own units.
fn shifted(staged: &Staged, joint: Mat4, grab: &Grab, moved: Vec2) -> LocalOffset {
    let start = Vec3::from(grab.handle.at.offset.array());
    let at = (joint * frame_of(&grab.handle)).w_axis.truncate();
    let origin = staged.project(at);
    let along = |axis: usize| {
        let step = joint.col(axis).truncate() * 0.1;
        (staged.project(at + step) - origin) / 0.1
    };
    let axes: Vec<usize> = match grab.axis {
        Some(axis) => vec![axis],
        None => vec![0, 1, 2],
    };
    let screen: Vec<Vec2> = axes.iter().map(|&axis| along(axis)).collect();
    let local = least_move(&screen, moved);
    let mut offset = start;
    for (index, &axis) in axes.iter().enumerate() {
        offset[axis] += local[index];
    }
    LocalOffset(offset.to_array().map(|metres| Meters(f64::from(metres))))
}

/// The smallest move along the axes whose screen moves per metre are `screen` that moves the screen
/// by `moved`.
fn least_move(screen: &[Vec2], moved: Vec2) -> Vec<f32> {
    let gram = screen.iter().fold([[0.0f32; 2]; 2], |mut gram, axis| {
        gram[0][0] += axis.x * axis.x;
        gram[0][1] += axis.x * axis.y;
        gram[1][0] += axis.y * axis.x;
        gram[1][1] += axis.y * axis.y;
        gram
    });
    let det = gram[0][0] * gram[1][1] - gram[0][1] * gram[1][0];
    let solved = if det.abs() > 1.0e-6 {
        Vec2::new(
            (gram[1][1] * moved.x - gram[0][1] * moved.y) / det,
            (-gram[1][0] * moved.x + gram[0][0] * moved.y) / det,
        )
    } else {
        let length = gram[0][0] + gram[1][1];
        if length < 1.0e-6 {
            return vec![0.0; screen.len()];
        }
        moved / length
    };
    screen.iter().map(|axis| axis.dot(solved)).collect()
}

/// The handle's turn once the pointer has moved `moved` since the grab began: about its kept axis, or
/// about the one facing the camera most.
fn turned(staged: &Staged, joint: Mat4, grab: &Grab, moved: Vec2) -> LocalTurn {
    let at = (joint * frame_of(&grab.handle)).w_axis.truncate();
    let origin = staged.project(at);
    let axis = grab.axis.unwrap_or_else(|| {
        (0..3)
            .min_by(|&a, &b| {
                let on_screen = |axis: usize| {
                    (staged.project(at + joint.col(axis).truncate().normalize_or_zero() * 0.1)
                        - origin)
                        .length()
                };
                on_screen(a).total_cmp(&on_screen(b))
            })
            .unwrap_or(1)
    });
    let angle = (moved.x - moved.y) * TURN_PER_POINT;
    let [x, y, z] = grab.handle.at.turn.array().map(f32::to_radians);
    let start = Quat::from_euler(EulerRot::XYZ, x, y, z);
    let about = [Vec3::X, Vec3::Y, Vec3::Z][axis];
    let (x, y, z) =
        (start * Quat::from_axis_angle(about, angle.to_radians())).to_euler(EulerRot::XYZ);
    LocalTurn([x, y, z].map(|radians| Degrees((radians.to_degrees() * 10.0).round() / 10.0)))
}
