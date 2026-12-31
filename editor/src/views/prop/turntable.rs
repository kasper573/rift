//! The turntable: the prop on its stage through the game's renderer, turning on its own until
//! the pointer takes the camera.

use std::collections::BTreeSet;

use bevy::math::Vec3;
use engine::core::math::{Offset, Pos};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::AreaModuleKind;
use engine::systems::area::prop::{EffectPoint, PropDef};
use ui::egui::{Align2, FontId, PointerButton, Pos2, Stroke, Ui, Vec2};
use ui::{drag, theme};

use super::super::area::overlays::module_color;
use super::super::area::shapes::draw_footprint;
use super::super::stage::{self, Turntable};
use crate::app::Editor;
use crate::import::model::{Face, Model};
use crate::keymap::EditorKey;
use crate::shown::{self, ShownHandle, ShownPreview};
use crate::views::options;

/// How close to a handle, in points, the pointer takes it.
const GRIP: f32 = 10.0;
/// How far from the side of a prop the person beside it stands.
const ARMS_REACH: Meters = Meters(0.7);

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef, size: Vec2) {
    let Some(pictured) = editor
        .project
        .as_ref()
        .and_then(|project| project.content.as_ref())
        .and_then(|content| super::pictured(content, key))
    else {
        return;
    };
    super::ensure_view(editor, key);
    let beside_it = editor
        .loaded()
        .filter(|_| editor.views.toggles.person)
        .map(|content| {
            let side = super::model_bounds(editor, key).map_or(0.0, |(_, max)| f64::from(max.x));
            (content, Meters(side.max(0.0) + ARMS_REACH.0))
        });
    let reach = super::reach_of(editor, key);
    let beside = (beside_it.as_ref()).map_or(0.0, |(content, aside)| {
        stage::beside_a_person(content, *aside)
    });
    let mut state = std::mem::take(&mut editor.views.prop.views.view_mut(key).stage);
    state.seen_from(stage::framing(reach.max(beside)));
    let turntable = stage::turntable(
        editor,
        ui,
        &format!("prop:{key}"),
        size,
        &mut state,
        pictured,
    );
    let view = editor.views.prop.views.view_mut(key);
    view.stage = state;
    let Some(turntable) = turntable else {
        return;
    };
    let footprint = view
        .drag
        .as_ref()
        .map_or_else(|| row.footprint.clone(), |drag| drag.footprint.clone());
    let over = turntable.over(ui);
    draw_footprint(
        over.painter(),
        &turntable.canvas,
        &footprint,
        stage::center(),
        Degrees(0.0),
        1.0,
        Stroke::new(1.5, module_color(AreaModuleKind::Thing)),
    );
    let mut preview = ShownPreview {
        rect: turntable.rect,
        plays: None,
        handles: Vec::new(),
        pieces: Vec::new(),
        run: None,
    };
    if editor.views.prop.views.view(key).glowing {
        if shown::probed(ui.ctx()) {
            preview.pieces = pieces_in_sight(editor, key, &turntable);
        }
        pick_piece(editor, &over, key, &turntable);
    } else {
        preview.handles = place_effects(editor, &over, key, row, &turntable);
    }
    shown::preview(ui.ctx(), preview);
    let person = beside_it.map(|(content, aside)| stage::person(&content, aside));
    let cast = person.into_iter().collect();
    let lit = options::light(editor, turntable.canvas.area());
    turntable.stand(editor, ui, cast, lit);
}

/// The points its effects play at, each a handle to drag on the model, by what each effect is
/// called: an effect made for a point the model has plays there, and has none.
fn place_effects(
    editor: &mut Editor,
    ui: &Ui,
    key: &str,
    row: &PropDef,
    turntable: &Turntable,
) -> Vec<ShownHandle> {
    let of_model = super::geometry(editor, key).map(|geometry| geometry.model.points());
    let Some(content) = (editor.project.as_ref()).and_then(|project| project.content.clone())
    else {
        return Vec::new();
    };
    let held = editor.views.prop.views.view(key).effect_point;
    let placed: Vec<(usize, String, EffectPoint)> = (row.effects.iter().enumerate())
        .filter_map(|(index, effect)| {
            let vfx = effect.play.effect.get(&content);
            let found = vfx.socket.as_ref().zip(of_model.as_ref());
            if effect.at.is_none() && found.is_some_and(|(name, points)| points.contains_key(name))
            {
                return None;
            }
            let dragged = held.filter(|(of, _)| *of == index).map(|(_, point)| point);
            let foot = EffectPoint {
                x: Meters(0.0),
                y: Meters(0.0),
                height: Meters(0.0),
            };
            let at = dragged.or(effect.at).unwrap_or(foot);
            let name = crate::names::title_of_file(effect.play.effect.path(&content));
            Some((index, name, at))
        })
        .collect();
    let response = &turntable.response;
    let painter = ui.painter_at(turntable.rect);
    let point_at = |pointer: Pos2| {
        let points = placed.iter();
        let stood = points.map(|(index, _, point)| ((*index, *point), stood_at(turntable, point)));
        drag::nearest(stood, pointer, GRIP)
    };
    let hot = response.hover_pos().and_then(point_at);
    for (index, name, point) in &placed {
        let lit =
            hot.is_some_and(|(of, _)| of == *index) || held.is_some_and(|(of, _)| of == *index);
        let at = stood_at(turntable, point);
        stage::handle(&painter, at, lit, theme::ACCENT);
        if lit {
            painter.text(
                at + Vec2::new(10.0, 0.0),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(12.0),
                theme::TEXT,
            );
        }
    }
    let pressed = drag::pressed_on(response, point_at);
    if response.drag_started_by(PointerButton::Primary) {
        editor.views.prop.views.view_mut(key).effect_point = pressed;
    }
    if response.dragged_by(PointerButton::Primary)
        && let Some((index, point)) = held
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let moved = beside_camera(turntable, &point, pointer);
        editor.views.prop.views.view_mut(key).effect_point = Some((index, moved));
        ui.ctx().request_repaint();
    }
    if response.drag_stopped()
        && let Some((index, point)) = editor.views.prop.views.view_mut(key).effect_point.take()
    {
        super::play_at(editor, key, index, point);
    }
    placed
        .into_iter()
        .map(|(index, moves, point)| ShownHandle {
            moves,
            picked: held.is_some_and(|(of, _)| of == index),
            at: stood_at(turntable, &point),
        })
        .collect()
}

fn world_of(turntable: &Turntable, point: &EffectPoint) -> Vec3 {
    let at = stage::center() + Offset::new(point.x.0, point.y.0);
    turntable.canvas.world_point(at, point.height)
}

fn stood_at(turntable: &Turntable, point: &EffectPoint) -> Pos2 {
    turntable.canvas.point(world_of(turntable, point))
}

/// `point` moved under `pointer`, as far from the camera as it was.
fn beside_camera(turntable: &Turntable, point: &EffectPoint, pointer: Pos2) -> EffectPoint {
    let from = world_of(turntable, point);
    let ray = turntable.canvas.ray(pointer);
    let facing = turntable.canvas.transform().forward();
    let along = facing.dot(*ray.direction);
    if along <= f32::EPSILON {
        return *point;
    }
    let to = ray.get_point(facing.dot(from - ray.origin) / along);
    let moved = to - from;
    let centimetres = |metres: f64| Meters((metres * 100.0).round() / 100.0);
    EffectPoint {
        x: centimetres(point.x.0 + f64::from(moved.x)),
        y: centimetres(point.y.0 + f64::from(moved.z)),
        height: centimetres(point.height.0 + f64::from(moved.y)),
    }
}

/// Where a click picks each piece of the model that shows.
fn pieces_in_sight(editor: &mut Editor, key: &str, turntable: &Turntable) -> Vec<Pos2> {
    let Some(geometry) = super::geometry(editor, key) else {
        return Vec::new();
    };
    let mut told = BTreeSet::new();
    let mut pieces = Vec::new();
    let drawn = drawn_faces(&geometry.model, turntable);
    for (_, corners, _) in &drawn {
        let middle = corners
            .iter()
            .fold(Vec2::ZERO, |sum, at| sum + at.to_vec2())
            / 3.0;
        let middle = middle.to_pos2();
        if let Some(face) = nearest(&drawn, middle)
            && !told.contains(&face)
        {
            told.extend(geometry.model.piece_of(face));
            pieces.push(middle);
        }
    }
    pieces
}

/// Outlines the piece of the model under the pointer, and has a click on it change whether it
/// glows, until Esc.
fn pick_piece(editor: &mut Editor, ui: &Ui, key: &str, turntable: &Turntable) {
    if ui.input_mut(|input| EditorKey::Cancel.consume(input)) {
        editor.views.prop.views.view_mut(key).glowing = false;
        return;
    }
    let Some(geometry) = super::geometry(editor, key) else {
        return;
    };
    let Some(pointer) = turntable.response.hover_pos() else {
        return;
    };
    let Some(under) = nearest(&drawn_faces(&geometry.model, turntable), pointer) else {
        return;
    };
    let piece = geometry.model.piece_of(under);
    let painter = ui.painter_at(turntable.rect);
    let faces = geometry.model.faces().into_iter();
    for face in faces.filter(|face| piece.contains(&face.face)) {
        let corners = on_screen(turntable, face.corners).map(|(corner, _)| corner);
        painter.add(ui::egui::Shape::convex_polygon(
            corners.to_vec(),
            theme::ACCENT.gamma_multiply(0.35),
            Stroke::NONE,
        ));
    }
    if turntable.response.clicked() {
        super::glow(editor, key, under);
    }
}

/// A triangle of a model, where its corners are drawn and how far it is from the camera.
type DrawnFace = (Face, [Pos2; 3], f32);

fn drawn_faces(model: &Model, turntable: &Turntable) -> Vec<DrawnFace> {
    let faces = model.faces().into_iter().map(|face| {
        let corners = on_screen(turntable, face.corners);
        let away = corners.iter().map(|(_, away)| away).sum::<f32>();
        (face.face, corners.map(|(corner, _)| corner), away)
    });
    faces.collect()
}

/// The triangle nearest the camera that is drawn at `point`.
fn nearest(drawn: &[DrawnFace], point: Pos2) -> Option<Face> {
    drawn
        .iter()
        .filter(|(_, corners, _)| holds(*corners, point))
        .min_by(|(_, _, a), (_, _, b)| a.total_cmp(b))
        .map(|(face, _, _)| *face)
}

/// Where each of `corners`, points of the model, is drawn, and how far it is from the camera.
fn on_screen(turntable: &Turntable, corners: [Vec3; 3]) -> [(Pos2, f32); 3] {
    let canvas = &turntable.canvas;
    corners.map(|corner| {
        let at: Pos<Meters> =
            stage::center() + Offset::new(f64::from(corner.x), f64::from(corner.z));
        let world = canvas.world_point(at, Meters(f64::from(corner.y)));
        let away = canvas.transform().translation.distance(world);
        (canvas.point(world), away)
    })
}

fn holds([a, b, c]: [Pos2; 3], point: Pos2) -> bool {
    let side = |from: Pos2, to: Pos2| {
        (to.x - from.x) * (point.y - from.y) - (to.y - from.y) * (point.x - from.x)
    };
    let sides = [side(a, b), side(b, c), side(c, a)];
    sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
}
