//! A prop's outline from above: the ground nobody walks inside, drawn over its model and shaped by
//! its corners, the grown outline walkers keep off beside it.

use std::sync::Arc;

use engine::core::math::{Offset, Pos};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::prop::{Footprint, MAX_POLYGON_POINTS, MIN_POLYGON_POINTS, PropDef};
use engine::systems::area::{AreaModuleKind, Picture};
use ui::egui::{self, Sense, Stroke, Ui, Vec2};
use ui::theme;

use super::super::area::camera::{self, AreaCanvas, OrbitCamera};
use super::super::area::overlays::module_color;
use super::super::area::shapes::draw_footprint;
use super::super::stage;
use crate::app::Editor;
use crate::keymap::EditorKey;

/// How close to a handle, in points, the pointer takes it.
const GRIP: f32 = 10.0;

/// A corner of one of a prop's outlines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Corner {
    pub part: usize,
    pub corner: usize,
}

/// A corner being dragged, and the outline as the drag has shaped it so far.
pub struct Drag {
    pub corner: Corner,
    pub footprint: Footprint,
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &PropDef, size: Vec2) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::CANVAS);
    let Some(picture) = super::picture(editor, key) else {
        return;
    };
    let view_key = format!("prop-top:{key}");
    stage::show_picture(editor, ui, &painter, rect, &view_key);
    let bounds = super::model_bounds(editor, key);
    let view = editor.views.prop.views.view_mut(key);
    camera::navigate(
        ui,
        &response,
        &mut view.top,
        rect.height(),
        camera::STAGE_FARTHEST,
    );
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
    let near = |local: Pos<Meters>| {
        pointer.is_some_and(|pointer| {
            canvas.to_screen(at + local.to_vector()).distance(pointer) <= GRIP
        })
    };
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
    let hot = corners.iter().position(|(_, local)| near(*local));
    let held = view.drag.as_ref().map(|drag| drag.corner);
    for (index, (corner, local)) in corners.iter().enumerate() {
        let lit = hot == Some(index) || held == Some(*corner);
        stage::handle(
            &painter,
            canvas.to_screen(at + local.to_vector()),
            lit,
            color,
        );
    }
    let midpoints = midpoints_of(&working);
    for (_, midpoint) in &midpoints {
        painter.circle_stroke(
            canvas.to_screen(at + midpoint.to_vector()),
            3.5,
            Stroke::new(1.0, color),
        );
    }
    if response.drag_started_by(egui::PointerButton::Primary) {
        if let Some(index) = hot {
            view.drag = Some(Drag {
                corner: corners[index].0,
                footprint: working.clone(),
            });
        } else if let Some(&(Corner { part, corner }, midpoint)) =
            midpoints.iter().find(|(_, midpoint)| near(*midpoint))
            && working.0[part].len() < MAX_POLYGON_POINTS
        {
            let mut footprint = working.clone();
            footprint.0[part].insert(corner + 1, midpoint);
            view.drag = Some(Drag {
                corner: Corner {
                    part,
                    corner: corner + 1,
                },
                footprint,
            });
        }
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
    if removes && let Some(index) = hot {
        let Corner { part, corner } = corners[index].0;
        if working.0[part].len() > MIN_POLYGON_POINTS {
            let mut footprint = working.clone();
            footprint.0[part].remove(corner);
            landed = Some(footprint);
        }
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
    let shot = stage::StageShot {
        camera,
        picture,
        cast: Vec::new(),
        effect: None,
        prop: None,
        lit: stage::StageLight::default(),
    };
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
