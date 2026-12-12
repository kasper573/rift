//! The Region tool: borders drawn point by point, each point snapping to the borders of the
//! regions near it so neighbours share the line between them, and the points of the borders
//! drawn moved, added and taken away where every region that shares them follows.

use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::scene::{ModuleNode, SceneNode};
use engine::systems::area::{self, AreaDef, AreaModule, AreaModuleKind};
use engine::systems::region::{MapIndicator, RegionDef, RegionKey};
use ui::egui::{self, Pos2, Stroke, Ui};

use super::AreaFrame;
use super::nodes;
use crate::app::Editor;
use crate::keymap::EditorKey;

/// How near on the screen the pointer must come to a point or an edge of a border to take it.
const REACH: f32 = 9.0;
/// How near two points of borders lie to be one point that both share.
const SHARED: f64 = 1e-6;
/// How near on the screen the pointer must come to a point of a border to show it as a handle.
const HANDLES_SHOWN: f32 = 80.0;
const INK: egui::Color32 = egui::Color32::from_rgb(0, 220, 240);

/// What the Region tool holds between frames: the points of a border being drawn, and the point
/// of the borders drawn being dragged.
#[derive(Clone, Debug, Default)]
pub struct RegionDrawing {
    points: Vec<Pos<Meters>>,
    dragging: Option<Pos<Meters>>,
}

pub fn input(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let borders = borders(frame);
    let pointer = frame.response.hover_pos();
    let near_point = pointer.and_then(|pointer| nearest_point(frame, &borders, pointer));
    let near_edge = pointer.and_then(|pointer| nearest_edge(frame, &borders, pointer));
    let response = frame.response;
    let drawing = editor.views.area.view(view_key).region.clone();
    if response.drag_started()
        && drawing.points.is_empty()
        && let Some(point) = near_point
    {
        editor.views.area.view_mut(view_key).region.dragging = Some(point);
    }
    if response.drag_stopped()
        && let Some(from) = drawing.dragging
    {
        editor.views.area.view_mut(view_key).region.dragging = None;
        if let Some(ground) = frame.drag_ground() {
            let to = snapped(frame, &borders, ground, Some(from));
            move_point(editor, frame, from, to);
        }
        return;
    }
    if response.clicked()
        && let Some(ground) = frame.pointer_ground
    {
        match (near_edge, near_point, drawing.points.is_empty()) {
            (Some((a, b, on)), None, true) => add_point(editor, frame, a, b, on),
            _ => {
                let at = snapped(frame, &borders, ground, None);
                editor.views.area.view_mut(view_key).region.points.push(at);
            }
        }
    }
    let (confirm, cancel, delete) = ui.input(|input| {
        (
            EditorKey::Confirm.pressed(input),
            EditorKey::Cancel.pressed(input),
            EditorKey::Delete.pressed(input),
        )
    });
    if (confirm || response.double_clicked()) && drawing.points.len() >= 3 {
        editor.views.area.view_mut(view_key).region = RegionDrawing::default();
        close(editor, frame, drawing.points);
    } else if cancel {
        editor.views.area.view_mut(view_key).region = RegionDrawing::default();
    } else if delete
        && drawing.points.is_empty()
        && let Some(point) = near_point
    {
        remove_point(editor, frame, point);
    }
}

/// The borders drawn as lines, the points of them near the pointer as handles to take, the
/// points of the one being drawn, and the point the pointer would take.
pub fn draw(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let drawing = &editor.views.area.view(view_key).region;
    let borders = borders(frame);
    let pointer = frame.response.hover_pos();
    for (_, border) in &borders {
        painter.add(egui::Shape::closed_line(
            frame.canvas.polyline(border),
            Stroke::new(2.0, INK),
        ));
        let Some(pointer) = pointer else {
            continue;
        };
        for point in border {
            let at = frame.canvas.to_screen(*point);
            if at.distance(pointer) <= HANDLES_SHOWN {
                painter.circle_filled(at, 3.0, INK);
            }
        }
    }
    if let Some(point) = pointer.and_then(|pointer| nearest_point(frame, &borders, pointer)) {
        let at = frame.canvas.to_screen(point);
        painter.circle_stroke(at, REACH, Stroke::new(2.0, INK));
    }
    if !drawing.points.is_empty() {
        let mut line: Vec<Pos2> = drawing
            .points
            .iter()
            .map(|point| frame.canvas.to_screen(*point))
            .collect();
        if let Some(pointer) = pointer {
            line.push(pointer);
        }
        painter.add(egui::Shape::line(line, Stroke::new(2.0, INK)));
    }
}

/// Every region's pointer in the scene and its border.
fn borders(frame: &AreaFrame) -> Vec<(String, Vec<Pos<Meters>>)> {
    frame
        .doc
        .of_kind(AreaModuleKind::Region)
        .filter_map(|module| match &module.node.module {
            AreaModule::Region(region) => Some((module.pointer.to_owned(), region.border.clone())),
            _ => None,
        })
        .collect()
}

fn nearest_point(
    frame: &AreaFrame,
    borders: &[(String, Vec<Pos<Meters>>)],
    pointer: Pos2,
) -> Option<Pos<Meters>> {
    borders
        .iter()
        .flat_map(|(_, border)| border.iter().copied())
        .map(|point| (point, frame.canvas.to_screen(point).distance(pointer)))
        .filter(|(_, apart)| *apart <= REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(point, _)| point)
}

/// The edge of a border nearest the pointer, by its two ends, and the spot on it nearest.
fn nearest_edge(
    frame: &AreaFrame,
    borders: &[(String, Vec<Pos<Meters>>)],
    pointer: Pos2,
) -> Option<(Pos<Meters>, Pos<Meters>, Pos<Meters>)> {
    borders
        .iter()
        .flat_map(|(_, border)| {
            (0..border.len()).map(move |index| (border[index], border[(index + 1) % border.len()]))
        })
        .filter_map(|(a, b)| {
            let (sa, sb) = (frame.canvas.to_screen(a), frame.canvas.to_screen(b));
            let along = sb - sa;
            let length = along.length_sq();
            if length == 0.0 {
                return None;
            }
            let t = ((pointer - sa).dot(along) / length).clamp(0.0, 1.0);
            let apart = (sa + along * t).distance(pointer);
            (apart <= REACH).then(|| (a, b, a + (b - a) * f64::from(t), apart))
        })
        .min_by(|x, y| x.3.total_cmp(&y.3))
        .map(|(a, b, on, _)| (a, b, on))
}

/// `ground` taken onto the point or the edge of a border it lies near, other than `moving`.
fn snapped(
    frame: &AreaFrame,
    borders: &[(String, Vec<Pos<Meters>>)],
    ground: Pos<Meters>,
    moving: Option<Pos<Meters>>,
) -> Pos<Meters> {
    let pointer = frame.canvas.to_screen(ground);
    let others: Vec<(String, Vec<Pos<Meters>>)> = borders
        .iter()
        .map(|(pointer, border)| {
            let kept = border
                .iter()
                .copied()
                .filter(|point| moving.is_none_or(|moving| !same(*point, moving)))
                .collect();
            (pointer.clone(), kept)
        })
        .collect();
    nearest_point(frame, &others, pointer)
        .or_else(|| nearest_edge(frame, &others, pointer).map(|(_, _, on)| on))
        .unwrap_or(ground)
}

fn same(a: Pos<Meters>, b: Pos<Meters>) -> bool {
    (a - b).length() < SHARED
}

/// Closes `points` into a new region, within the deepest region its first point lies in.
fn close(editor: &mut Editor, frame: &AreaFrame, points: Vec<Pos<Meters>>) {
    let taken: Vec<RegionKey> = frame
        .doc
        .of_kind(AreaModuleKind::Region)
        .filter_map(|module| match &module.node.module {
            AreaModule::Region(region) => Some(region.key.clone()),
            _ => None,
        })
        .collect();
    let number = (1..)
        .find(|number| !taken.contains(&RegionKey(format!("region-{number}"))))
        .expect("a number no region's key takes");
    let within = frame
        .content
        .by_path::<AreaDef>(&frame.bundle)
        .and_then(|id| area::loaded(&frame.content, id))
        .and_then(|loaded| {
            let deepest = loaded.regions.deepest(points[0])?;
            Some(loaded.regions.key(deepest).clone())
        });
    let region = RegionDef {
        key: RegionKey(format!("region-{number}")),
        name: format!("Region {number}"),
        within,
        border: points,
        map_indicator: MapIndicator::Border,
    };
    nodes::add(
        editor,
        &frame.bundle,
        vec![SceneNode::Module(ModuleNode::new(AreaModule::Region(
            region,
        )))],
        "Draw a region",
    );
}

/// Moves the border point at `from` to `to` in every region whose border holds it.
fn move_point(editor: &mut Editor, frame: &AreaFrame, from: Pos<Meters>, to: Pos<Meters>) {
    change_borders(editor, frame, "Move a border point", |border| {
        let mut changed = false;
        for point in border.iter_mut().filter(|point| same(**point, from)) {
            *point = to;
            changed = true;
        }
        changed
    });
}

/// Adds `on` between `a` and `b` in every region whose border runs from one to the other.
fn add_point(
    editor: &mut Editor,
    frame: &AreaFrame,
    a: Pos<Meters>,
    b: Pos<Meters>,
    on: Pos<Meters>,
) {
    change_borders(editor, frame, "Add a border point", |border| {
        let count = border.len();
        let at = (0..count).find(|&index| {
            let (here, next) = (border[index], border[(index + 1) % count]);
            (same(here, a) && same(next, b)) || (same(here, b) && same(next, a))
        });
        match at {
            Some(index) => {
                border.insert(index + 1, on);
                true
            }
            None => false,
        }
    });
}

/// Takes the border point at `point` out of every region whose border holds it and keeps a ring
/// after.
fn remove_point(editor: &mut Editor, frame: &AreaFrame, point: Pos<Meters>) {
    change_borders(editor, frame, "Remove a border point", |border| {
        let before = border.len();
        if before <= 3 {
            return false;
        }
        border.retain(|at| !same(*at, point));
        border.len() != before
    });
}

fn change_borders(
    editor: &mut Editor,
    frame: &AreaFrame,
    label: &str,
    change: impl Fn(&mut Vec<Pos<Meters>>) -> bool,
) {
    let pointers: Vec<String> = borders(frame)
        .into_iter()
        .map(|(pointer, _)| pointer)
        .collect();
    nodes::change_scene(editor, &frame.bundle, |scene| {
        let mut changed = false;
        for pointer in &pointers {
            if let Some(AreaModule::Region(region)) =
                scene.module_mut(pointer).map(|node| &mut node.module)
            {
                changed |= change(&mut region.border);
            }
        }
        changed.then(|| label.to_owned())
    });
}
