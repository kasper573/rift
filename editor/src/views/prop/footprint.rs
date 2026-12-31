//! A prop's outline from above: the ground nobody walks inside, drawn over its model and shaped by
//! its corners, the grown outline walkers keep off beside it.

use std::sync::Arc;

use engine::core::math::{Offset, Pos};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::prop::{Footprint, MAX_POLYGON_POINTS, MIN_POLYGON_POINTS, PropDef};
use engine::systems::area::{AreaModuleKind, Picture};
use ui::egui::{self, Pos2, Sense, Stroke, Ui, Vec2};
use ui::{drag, theme};

use super::super::area::camera::{self, AreaCanvas, CameraFreedom, CameraRoom, OrbitCamera};
use super::super::area::overlays::module_color;
use super::super::area::shapes::draw_footprint;
use super::super::stage;
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::shown::{self, ShownHandle};

/// How close to a handle, in points, the pointer takes it.
const GRIP: f32 = 10.0;

/// A corner of one of a prop's outlines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Corner {
    pub part: usize,
    pub corner: usize,
}

/// A corner being dragged, and the outline as the drag has shaped it so far.
#[derive(Clone)]
pub struct Drag {
    pub corner: Corner,
    pub footprint: Footprint,
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef, size: Vec2) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::CANVAS);
    let picture = super::picture(editor, key)
        .and_then(|stands| stage::shown_or_told(editor, ui, &painter, rect, stands));
    let Some(picture) = picture else {
        return;
    };
    let view_key = format!("prop-top:{key}");
    stage::show_picture(editor, ui, &painter, rect, &view_key);
    let bounds = super::model_bounds(editor, key);
    let keys = stage::has_keys(editor, ui, &response);
    let view = editor.views.prop.views.view_mut(key);
    let room = CameraRoom {
        area: &picture.area,
        height: rect.height(),
        farthest: camera::STAGE_FARTHEST,
        freedom: CameraFreedom::FromAbove,
        keys,
    };
    (editor.views.camera).navigate(ui, &response, &mut view.top, room);
    view.top.top_down();
    let camera = view.top;
    let canvas = AreaCanvas::new(rect, camera, picture.area.clone());
    let at = stage::center();
    let color = module_color(AreaModuleKind::Thing);
    if let Some((min, max)) = bounds {
        let corners = [
            (min.x, min.z),
            (max.x, min.z),
            (max.x, max.z),
            (min.x, max.z),
        ]
        .map(|(x, z)| at + Offset::new(f64::from(x), f64::from(z)));
        ui::paint::dashed_line(
            &painter,
            &canvas.closed(&corners),
            Stroke::new(1.0, theme::MUTED),
            3.0,
            3.0,
        );
    }
    let working = view
        .drag
        .as_ref()
        .map_or_else(|| row.footprint.clone(), |drag| drag.footprint.clone());
    draw_footprint(
        &painter,
        &canvas,
        &working,
        at,
        Degrees(0.0),
        1.0,
        Stroke::new(1.5, color),
    );
    let pointer = response
        .hover_pos()
        .or_else(|| response.interact_pointer_pos());
    let ground = pointer
        .and_then(|pointer| canvas.to_ground(pointer))
        .map(|ground| Pos::origin() + (ground - at));
    if let Some(laid) = &view.drawing {
        let mut line: Vec<Pos<Meters>> = laid.iter().map(|point| at + point.to_vector()).collect();
        line.extend(ground.map(|ground| at + ground.to_vector()));
        let line = canvas.polyline(&line);
        ui::paint::dashed_line(&painter, &line, Stroke::new(1.5, color), 6.0, 4.0);
        for point in laid {
            stage::handle(
                &painter,
                canvas.to_screen(at + point.to_vector()),
                false,
                color,
            );
        }
        draw_new(editor, ui, key, &response, ground);
        ask_for_stage(editor, ui, &view_key, rect, camera, picture);
        return;
    }
    let corners = corners_of(&working);
    let midpoints = midpoints_of(&working);
    let stood = |local: Pos<Meters>| canvas.to_screen(at + local.to_vector());
    let corner_at = |pointer: Pos2| {
        let corners = corners.iter();
        let stood = corners.map(|(corner, local)| (*corner, stood(*local)));
        drag::nearest(stood, pointer, GRIP)
    };
    let hot = pointer.and_then(corner_at);
    let held = view.drag.as_ref().map(|drag| drag.corner);
    for (corner, local) in &corners {
        let lit = hot == Some(*corner) || held == Some(*corner);
        stage::handle(&painter, stood(*local), lit, color);
    }
    let handles = corners.iter().enumerate();
    shown::preview_handles(
        ui.ctx(),
        handles.map(|(index, (corner, local))| ShownHandle {
            moves: format!("Corner {}", index + 1),
            picked: held == Some(*corner),
            at: stood(*local),
        }),
    );
    for (_, midpoint) in &midpoints {
        painter.circle_stroke(stood(*midpoint), 3.5, Stroke::new(1.0, color));
    }
    let pressed = drag::pressed_on(&response, |pointer| {
        let whole = |corner| Drag {
            corner,
            footprint: working.clone(),
        };
        corner_at(pointer).map(whole).or_else(|| {
            let middles = midpoints.iter();
            let stood = middles.map(|&(before, middle)| ((before, middle), stood(middle)));
            let (before, middle) = drag::nearest(stood, pointer, GRIP)?;
            split(&working, before, middle)
        })
    });
    if response.drag_started_by(egui::PointerButton::Primary) {
        view.drag = pressed;
    }
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some(Drag { corner, footprint }) = &mut view.drag
        && let Some(ground) = ground
    {
        footprint.0[corner.part][corner.corner] = ground;
        ui.ctx().request_repaint();
    }
    let mut landed: Option<Footprint> = None;
    if response.drag_stopped()
        && let Some(drag) = view.drag.take()
    {
        landed = Some(drag.footprint);
    }
    let removes = response.secondary_clicked()
        || response.hovered() && ui.input(|input| EditorKey::Delete.pressed(input));
    if removes
        && let Some(Corner { part, corner }) = hot
        && working.0[part].len() > MIN_POLYGON_POINTS
    {
        let mut footprint = working.clone();
        footprint.0[part].remove(corner);
        landed = Some(footprint);
    }
    painter.text(
        rect.left_top() + Vec2::new(8.0, 6.0),
        egui::Align2::LEFT_TOP,
        describe(&working),
        egui::FontId::monospace(11.0),
        theme::TEXT,
    );
    if let Some(footprint) = landed {
        super::shape(editor, key, footprint);
    }
    ask_for_stage(editor, ui, &view_key, rect, camera, picture);
}

fn ask_for_stage(
    editor: &mut Editor,
    ui: &Ui,
    view_key: &str,
    rect: egui::Rect,
    camera: OrbitCamera,
    picture: Arc<Picture>,
) {
    let shot = stage::StageShot::empty(camera, picture);
    stage::request(editor, ui, view_key, rect, shot);
}

/// The corners of a new outline laid so far, each at a click, until Enter or Esc ends it.
fn draw_new(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    response: &egui::Response,
    ground: Option<Pos<Meters>>,
) {
    let view = editor.views.prop.views.view_mut(key);
    let Some(laid) = &mut view.drawing else {
        return;
    };
    if response.clicked()
        && let Some(ground) = ground
        && laid.len() < MAX_POLYGON_POINTS
    {
        laid.push(ground);
    }
    let ends =
        ui.input_mut(|input| EditorKey::Confirm.consume(input) || EditorKey::Cancel.consume(input));
    if !ends {
        return;
    }
    let laid = view.drawing.take().unwrap_or_default();
    if laid.len() >= MIN_POLYGON_POINTS {
        super::shape(editor, key, Footprint(vec![laid]));
    }
}

/// `footprint` with a corner put in at `middle`, after the corner `before`, to be dragged on: none
/// where the outline has as many as it can.
fn split(footprint: &Footprint, before: Corner, middle: Pos<Meters>) -> Option<Drag> {
    let Corner { part, corner } = before;
    let mut footprint = footprint.clone();
    let points = &mut footprint.0[part];
    (points.len() < MAX_POLYGON_POINTS).then(|| points.insert(corner + 1, middle))?;
    let corner = Corner {
        part,
        corner: corner + 1,
    };
    Some(Drag { corner, footprint })
}

fn corners_of(footprint: &Footprint) -> Vec<(Corner, Pos<Meters>)> {
    let parts = footprint.0.iter().enumerate();
    parts
        .flat_map(|(part, points)| {
            let points = points.iter().enumerate();
            points.map(move |(corner, point)| (Corner { part, corner }, *point))
        })
        .collect()
}

/// The middle of every edge, with the corner the edge starts at.
fn midpoints_of(footprint: &Footprint) -> Vec<(Corner, Pos<Meters>)> {
    let parts = footprint.0.iter().enumerate();
    parts
        .flat_map(|(part, points)| {
            (0..points.len()).map(move |corner| {
                let next = points[(corner + 1) % points.len()];
                (Corner { part, corner }, points[corner].lerp(next, 0.5))
            })
        })
        .collect()
}

pub(super) fn describe(footprint: &Footprint) -> String {
    let corners: usize = footprint.0.iter().map(Vec::len).sum();
    match footprint.0.len() {
        0 => "no outline · walkers pass through".to_owned(),
        1 => format!("outline of {corners} corners"),
        count => format!("{count} outlines · {corners} corners"),
    }
}
