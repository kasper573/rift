//! The handles of what is selected alone: the points of a line, dragged to move them, added
//! by a click on the line and removed with the delete key; an arrow on each side of a patch,
//! dragged to push or pull that side; and inside a building, an arrow on each side of the
//! room under the pointer.

use engine::core::geometry::inside_outline;
use engine::core::math::{Offset, Pos};
use engine::core::units::Meters;
use engine::systems::area::AreaModule;
use engine::systems::build::Lattice;
use engine::systems::liquid::LiquidLaid;
use engine::systems::population::Lives;
use ui::egui::{self, Color32, Pos2, Stroke as EStroke};

use super::select::selected_nodes;
use super::{AreaFrame, enclose, nodes, shapes};
use crate::app::Editor;
use crate::views::snap;

/// What of a selected module a press takes hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// A point of a line.
    Point(usize),
    /// The side of a patch that runs from this corner.
    Side(usize),
    /// The side of a room of a building, from this corner, on a storey.
    RoomSide {
        storey: usize,
        room: usize,
        side: usize,
    },
}

/// How near the pointer a handle is taken, in points of the screen.
const REACH: f32 = 8.0;

/// The points of `module` that are handled, and whether they close into a patch: none for a
/// module that has neither a line nor an outline.
fn points_of(module: &AreaModule) -> Option<(Vec<Pos<Meters>>, bool)> {
    Some(match module {
        AreaModule::Wall(run) => (run.points.clone(), false),
        AreaModule::Way(way) => (way.points.clone(), false),
        AreaModule::Climb(climb) => (vec![climb.foot, climb.top], false),
        AreaModule::Liquid(LiquidLaid::Path { points, .. }) => (points.clone(), false),
        AreaModule::Liquid(LiquidLaid::Dry { outline }) => (outline.clone(), true),
        AreaModule::Floor(floor) => (floor.outline.clone(), true),
        AreaModule::Region(region) => (region.border.clone(), true),
        AreaModule::Strewn(strewn) => (strewn.outline.clone(), true),
        AreaModule::Population(Lives::Patch { outline, .. }) => (outline.clone(), true),
        _ => return None,
    })
}

/// Sets the points of `module` to `points`.
fn set_points(module: &mut AreaModule, points: Vec<Pos<Meters>>) {
    match module {
        AreaModule::Wall(run) => run.points = points,
        AreaModule::Way(way) => way.points = points,
        AreaModule::Climb(climb) => {
            if let [foot, top] = points[..] {
                (climb.foot, climb.top) = (foot, top);
            }
        }
        AreaModule::Liquid(LiquidLaid::Path { points: held, .. })
        | AreaModule::Liquid(LiquidLaid::Dry { outline: held }) => *held = points,
        AreaModule::Floor(floor) => floor.outline = points,
        AreaModule::Region(region) => region.border = points,
        AreaModule::Strewn(strewn) => strewn.outline = points,
        AreaModule::Population(Lives::Patch { outline, .. }) => *outline = points,
        _ => {}
    }
}

/// The module selected alone in the area, with where it is written.
fn alone(editor: &Editor, frame: &AreaFrame) -> Option<(String, AreaModule)> {
    let [node] = selected_nodes(editor, frame).try_into().ok()?;
    let module = frame.module(&node)?.clone();
    Some((node, module))
}

/// The middle of the side of `outline` from its `side`th corner, and the way out of the
/// outline across it.
pub(super) fn side_of(outline: &[Pos<Meters>], side: usize) -> (Pos<Meters>, Offset<Meters>) {
    let (from, to) = (outline[side], outline[(side + 1) % outline.len()]);
    let middle = from + (to - from) * 0.5;
    let along = to - from;
    let length = along.length().max(f64::EPSILON);
    let across = Offset::new(along.y / length, -along.x / length);
    let out = if inside_outline(outline, middle + across * 0.05) {
        -across
    } else {
        across
    };
    (middle, out)
}

/// The room of the building the stage is inside of that lies under `ground` on the storey
/// worked on, with its outline where the building stands.
pub(super) fn room_under(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    ground: Pos<Meters>,
) -> Option<(String, usize, usize, Vec<Pos<Meters>>)> {
    let view = editor.views.area.view(view_key);
    let inside = view.inside.as_deref()?;
    let AreaModule::Building(building) = frame.module(inside)? else {
        return None;
    };
    let storey = view.storey.index();
    let rooms = &building.storeys.get(storey)?.rooms;
    rooms.iter().enumerate().find_map(|(room, held)| {
        let outline: Vec<Pos<Meters>> = held
            .outline
            .iter()
            .map(|corner| building.place(corner.meters()))
            .collect();
        inside_outline(&outline, ground).then(|| (inside.to_owned(), storey, room, outline))
    })
}

/// The handle under the pointer at `screen`, with the module it is of.
pub(super) fn at(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    screen: Pos2,
) -> Option<(String, Handle)> {
    let near = |at: Pos<Meters>| (frame.canvas.to_screen(at) - screen).length() <= REACH;
    if let Some(ground) = frame.canvas.to_ground(screen)
        && let Some((node, storey, room, outline)) = room_under(editor, view_key, frame, ground)
    {
        return (0..outline.len())
            .find(|side| near(side_of(&outline, *side).0))
            .map(|side| (node, Handle::RoomSide { storey, room, side }));
    }
    let (node, module) = alone(editor, frame)?;
    let (points, closed) = points_of(&module)?;
    let handle = if closed {
        (0..points.len())
            .find(|side| near(side_of(&points, *side).0))
            .map(Handle::Side)
    } else {
        points
            .iter()
            .position(|point| near(*point))
            .map(Handle::Point)
    };
    handle.map(|handle| (node, handle))
}

/// The module at `node` as dragging `handle` from `from` to `to` leaves it; why not, when the
/// drag can't be made.
fn dragged(
    module: &AreaModule,
    handle: Handle,
    from: Pos<Meters>,
    to: Pos<Meters>,
    fine: bool,
) -> Result<AreaModule, String> {
    let mut changed = module.clone();
    match handle {
        Handle::Point(index) => {
            let (mut points, _) = points_of(module).ok_or("Nothing here has points")?;
            *points.get_mut(index).ok_or("The point is gone")? = snap(to, fine);
            set_points(&mut changed, points);
        }
        Handle::Side(side) => {
            let (mut points, _) = points_of(module).ok_or("Nothing here has sides")?;
            if side >= points.len() {
                return Err("The side is gone".to_owned());
            }
            let (_, out) = side_of(&points, side);
            let step = if fine { 1.0 / 16.0 } else { 0.5 };
            let by = ((to - from).dot(out) / step).round() * step;
            let next = (side + 1) % points.len();
            points[side] += out * by;
            points[next] += out * by;
            set_points(&mut changed, points);
        }
        Handle::RoomSide { storey, room, side } => {
            let AreaModule::Building(building) = &mut changed else {
                return Err("The building is gone".to_owned());
            };
            let outline: Vec<Pos<Meters>> = building
                .storeys
                .get(storey)
                .and_then(|storey| storey.rooms.get(room))
                .ok_or("The room is gone")?
                .outline
                .iter()
                .map(|corner| building.place(corner.meters()))
                .collect();
            let (_, out) = side_of(&outline, side);
            let by = ((to - from).dot(out) / Lattice::STEP.0).round() as i32;
            if by != 0 {
                building.push_side(storey, room, side, by)?;
            }
        }
    }
    Ok(changed)
}

/// Makes the drag of `handle` of the module at `node`, from `from` to `to`, as one step.
pub(super) fn finish(
    editor: &mut Editor,
    frame: &AreaFrame,
    node: &str,
    handle: Handle,
    from: Pos<Meters>,
    to: Pos<Meters>,
    fine: bool,
) {
    let Some(module) = frame.module(node) else {
        return;
    };
    match dragged(module, handle, from, to, fine) {
        Ok(changed) => {
            let label = format!("Reshape {}", shapes::label(&changed, frame.reader.as_ref()));
            nodes::change_scene(editor, &frame.bundle, |scene| {
                scene.module_mut(node)?.module = changed;
                Some(label)
            });
        }
        Err(why) => editor.toast(why),
    }
}

/// A click on the line selected alone, away from its points: a point added there. Whether the
/// click was taken.
pub(super) fn add_point(
    editor: &mut Editor,
    frame: &AreaFrame,
    ground: Pos<Meters>,
    fine: bool,
) -> bool {
    let Some((node, module)) = alone(editor, frame) else {
        return false;
    };
    let Some((points, false)) = points_of(&module) else {
        return false;
    };
    if matches!(module, AreaModule::Climb(_)) || enclose::distance_to_line(&points, ground) > 0.75 {
        return false;
    }
    let along = enclose::along(&points, ground);
    let mut walked = 0.0;
    let mut after = points.len() - 1;
    for (index, pair) in points.windows(2).enumerate() {
        walked += pair[0].distance_to(pair[1]);
        if along <= walked {
            after = index + 1;
            break;
        }
    }
    let mut points = points;
    points.insert(after, snap(ground, fine));
    let mut changed = module;
    set_points(&mut changed, points);
    nodes::change_scene(editor, &frame.bundle, |scene| {
        scene.module_mut(&node)?.module = changed;
        Some("Add a point".to_owned())
    });
    editor
        .views
        .area
        .view_mut(&super::view_key(&frame.bundle))
        .picked_point = Some(after);
    true
}

/// Takes the point picked of the line selected alone away: whether there was one to take.
pub(super) fn remove_point(editor: &mut Editor, view_key: &str, frame: &AreaFrame) -> bool {
    let Some(picked) = editor.views.area.view_mut(view_key).picked_point.take() else {
        return false;
    };
    let Some((node, module)) = alone(editor, frame) else {
        return false;
    };
    let Some((mut points, false)) = points_of(&module) else {
        return false;
    };
    if picked >= points.len() || matches!(module, AreaModule::Climb(_)) {
        return false;
    }
    if points.len() <= 2 {
        editor.toast("A line keeps two points: delete the line itself to take it away");
        return true;
    }
    points.remove(picked);
    let mut changed = module;
    set_points(&mut changed, points);
    nodes::change_scene(editor, &frame.bundle, |scene| {
        scene.module_mut(&node)?.module = changed;
        Some("Remove a point".to_owned())
    });
    true
}

/// Draws the handles of what is selected alone, the point picked filled, and while one is
/// dragged the shape as the drag would leave it.
pub(super) fn overlay(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    let canvas = &frame.canvas;
    let ink = HANDLE_INK;
    let arrow = |middle: Pos<Meters>, out: Offset<Meters>| {
        let at = canvas.to_screen(middle);
        let tip = canvas.to_screen(middle + out * 0.6);
        let way = (tip - at).normalized();
        let across = egui::vec2(-way.y, way.x);
        painter.add(egui::Shape::convex_polygon(
            vec![at + way * 9.0, at - across * 5.0, at + across * 5.0],
            ink,
            EStroke::new(1.0, Color32::BLACK),
        ));
    };
    let dragging = match &view.drag {
        Some(super::AreaDrag::Handle { node, handle, from }) => frame
            .drag_ground()
            .map(|to| (node.as_str(), *handle, *from, to)),
        _ => None,
    };
    let fine = painter
        .ctx()
        .input(|input| crate::keymap::EditorKey::Unsnapped.held(input));
    if let Some((node, handle, from, to)) = dragging
        && let Some(module) = frame.module(node)
    {
        match dragged(module, handle, from, to, fine) {
            Ok(AreaModule::Building(building)) => {
                if let Handle::RoomSide { storey, .. } = handle {
                    for room in building
                        .storeys
                        .get(storey)
                        .into_iter()
                        .flat_map(|s| &s.rooms)
                    {
                        let mut outline: Vec<Pos2> = room
                            .outline
                            .iter()
                            .map(|corner| canvas.to_screen(building.place(corner.meters())))
                            .collect();
                        outline.extend(outline.first().copied());
                        ui::paint::dashed_line(painter, &outline, EStroke::new(1.5, ink), 6.0, 4.0);
                    }
                }
            }
            Ok(changed) => {
                if let Some((points, closed)) = points_of(&changed) {
                    let mut line = canvas.polyline(&points);
                    if closed {
                        line.extend(line.first().copied());
                    }
                    ui::paint::dashed_line(painter, &line, EStroke::new(1.5, ink), 6.0, 4.0);
                }
            }
            Err(why) => {
                if let Some(pointer) = frame.pointer {
                    frame
                        .labels
                        .chip(pointer + egui::vec2(14.0, -10.0), why, ui::theme::DANGER);
                }
            }
        }
        return;
    }
    if let Some(ground) = frame.pointer_ground
        && let Some((_, _, _, outline)) = room_under(editor, view_key, frame, ground)
    {
        let mut line = canvas.polyline(&outline);
        line.extend(line.first().copied());
        painter.add(egui::Shape::line(line, EStroke::new(1.5, ink)));
        for side in 0..outline.len() {
            let (middle, out) = side_of(&outline, side);
            arrow(middle, out);
        }
        return;
    }
    let Some((_, module)) = alone(editor, frame) else {
        return;
    };
    let Some((points, closed)) = points_of(&module) else {
        return;
    };
    if closed {
        for side in 0..points.len() {
            let (middle, out) = side_of(&points, side);
            arrow(middle, out);
        }
    } else {
        for (index, point) in points.iter().enumerate() {
            let at = canvas.to_screen(*point);
            if view.picked_point == Some(index) {
                painter.circle_filled(at, 5.0, ink);
            } else {
                painter.circle_filled(at, 5.0, Color32::BLACK);
                painter.circle_stroke(at, 5.0, EStroke::new(1.5, ink));
            }
        }
    }
}

/// The colour of the handles of what is selected, and of a room selected.
pub(super) const HANDLE_INK: Color32 = Color32::from_rgb(255, 230, 120);
