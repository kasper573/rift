//! The handles of what is selected alone: a dot on each point of a line and each corner of an
//! outline, dragged to move it and removed with the delete key; a + in the middle of the
//! stretch pointed at, which adds a point there; an arrow on each side of an outline, dragged
//! to push or pull that side; and inside a building, an arrow on each side of the room under
//! the pointer.

use engine::core::geometry::inside_outline;
use engine::core::math::{Offset, Pos};
use engine::core::units::Meters;
use engine::systems::area::AreaModule;
use engine::systems::build::Lattice;
use ui::egui::{self, Color32, Pos2, Stroke as EStroke};

use super::select::selected_nodes;
use super::{AreaFrame, AreaSnapshot, draw, enclose, nodes, shapes};
use crate::app::Editor;
use crate::doc::{HeldNode, HeldPlace};
use crate::shown::ShownHandle;
use crate::views::snap;

/// What of a selected module a press takes hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// A point of a line, or a corner of an outline.
    Point(usize),
    /// The side of an outline that runs from this corner.
    Side(usize),
    /// The middle of the stretch from this point to the next, where a point is added.
    Add(usize),
    /// The side of a room of a building, from this corner, on a storey.
    RoomSide {
        storey: usize,
        room: usize,
        side: usize,
    },
}

/// How near the pointer a handle is taken, in points of the screen.
const REACH: f32 = 8.0;
/// How near the pointer picks a door, a window or stairs set in a storey.
const FITTING_REACH: f32 = 14.0;

/// How far outside its side an arrow stands, in points of the screen, clear of the + on it.
const ARROW_OFF: f32 = 16.0;

/// How many points of one shape are handled at once: past that, the nearest the pointer only.
const MOST_HANDLED: usize = 32;

/// The points of `module` that are handled, and whether they close into a patch: none for a
/// module that has neither a line nor one outline, `piece` being the one meant of several.
fn points_of(module: &AreaModule, piece: Option<usize>) -> Option<(Vec<Pos<Meters>>, bool)> {
    Some(match module {
        AreaModule::Wall(run) => (run.points.clone(), false),
        AreaModule::Way(way) => (way.points.clone(), false),
        AreaModule::Floor(floor) => (floor.outline.clone(), true),
        AreaModule::Life(life) if !life.outline.is_empty() => (life.outline.clone(), true),
        AreaModule::Place(place) => match place.outlines.as_slice() {
            [only] => (only.clone(), true),
            several => (several.get(piece?)?.clone(), true),
        },
        _ => return None,
    })
}

/// Sets the points [`points_of`] gives of `module` to `points`.
fn set_points(module: &mut AreaModule, piece: Option<usize>, points: Vec<Pos<Meters>>) {
    match module {
        AreaModule::Wall(run) => run.points = points,
        AreaModule::Way(way) => way.points = points,
        AreaModule::Floor(floor) => floor.outline = points,
        AreaModule::Life(life) => life.outline = points,
        AreaModule::Place(place) => match place.outlines.as_mut_slice() {
            [only] => *only = points,
            several => {
                if let Some(outline) = piece.and_then(|piece| several.get_mut(piece)) {
                    *outline = points;
                }
            }
        },
        _ => {}
    }
}

/// Whether `module` is only steps, which run straight from one point to another.
fn is_steps(frame: &AreaSnapshot, module: &AreaModule) -> bool {
    let AreaModule::Way(way) = module else {
        return false;
    };
    draw::loaded(&frame.content, &frame.reader, way.way).is_some_and(|def| def.is_steps())
}

/// The module selected alone in the area, with where it is written.
fn alone(editor: &Editor, frame: &AreaSnapshot) -> Option<(String, AreaModule)> {
    let selected = selected_nodes(editor, frame);
    let [node] = &*selected else {
        return None;
    };
    Some((node.clone(), frame.module(node)?.clone()))
}

/// Lets go of the point picked where the shape selected alone has it no more.
pub(super) fn settle(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot) {
    if editor.views.area.view(view_key).picked_point.is_none() {
        return;
    }
    let points = alone(editor, snapshot)
        .and_then(|(_, module)| points_of(&module, editor.selection.piece()))
        .map_or(0, |(points, _)| points.len());
    let view = editor.views.area.view_mut(view_key);
    view.picked_point.take_if(|picked| !picked.stays(points));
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
    frame: &AreaFrame,
    ground: Pos<Meters>,
) -> Option<(String, usize, usize, Vec<Pos<Meters>>)> {
    let inside = frame.inside(editor)?;
    let AreaModule::Building(building) = frame.module(&inside.building)? else {
        return None;
    };
    let storey = inside.storey.index();
    let rooms = enclose::outlines(building, inside.storey);
    rooms.into_iter().enumerate().find_map(|(room, outline)| {
        inside_outline(&outline, ground).then(|| (inside.building.clone(), storey, room, outline))
    })
}

/// What is set in a storey of a building besides its rooms, by its place in the storey's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fitting<Place = usize> {
    Opening(Place),
    Stairs(Place),
    Partition(Place),
}

impl<Place> Fitting<Place> {
    fn map<To>(self, to: impl FnOnce(Place) -> To) -> Fitting<To> {
        match self {
            Fitting::Opening(at) => Fitting::Opening(to(at)),
            Fitting::Stairs(at) => Fitting::Stairs(to(at)),
            Fitting::Partition(at) => Fitting::Partition(to(at)),
        }
    }
}

impl Fitting<HeldPlace> {
    pub(super) fn places(self) -> Fitting {
        self.map(HeldPlace::place)
    }
}

impl Fitting {
    /// It, to hold on to.
    pub(super) fn held(self) -> Fitting<HeldPlace> {
        self.map(HeldPlace::new)
    }

    /// Where it shows on the stage: the points it is set at, where `building` stands.
    pub(super) fn points(
        self,
        building: &engine::systems::build::Building,
        storey: usize,
    ) -> Vec<Pos<Meters>> {
        let Some(storey) = building.storeys.get(storey) else {
            return Vec::new();
        };
        let set_at: Vec<Lattice> = match self {
            Fitting::Opening(at) => storey.openings.get(at).map(|opening| vec![opening.at]),
            Fitting::Stairs(at) => storey.stairs.get(at).map(|stairs| vec![stairs.at]),
            Fitting::Partition(at) => {
                (storey.partitions.get(at)).map(|wall| vec![wall.from, wall.to])
            }
        }
        .unwrap_or_default();
        (set_at.into_iter())
            .map(|at| building.place(at.meters()))
            .collect()
    }
}

/// The door, window, stairs or partition wall under the pointer at `screen`, of the storey worked
/// on of the building the stage is inside of, with the building's row.
pub(super) fn fitting_under(
    editor: &Editor,
    frame: &AreaFrame,
    screen: Pos2,
) -> Option<(String, Fitting)> {
    let inside = frame.inside(editor)?;
    let AreaModule::Building(building) = frame.module(&inside.building)? else {
        return None;
    };
    let storey = inside.storey.index();
    let held = building.storeys.get(storey)?;
    let fittings = (0..held.openings.len())
        .map(Fitting::Opening)
        .chain((0..held.stairs.len()).map(Fitting::Stairs))
        .chain((0..held.partitions.len()).map(Fitting::Partition));
    let reached = |fitting: &Fitting| {
        let points: Vec<Pos2> = (fitting.points(building, storey).into_iter())
            .map(|at| frame.canvas.to_screen(at))
            .collect();
        match points.as_slice() {
            [at] => (*at - screen).length() <= FITTING_REACH,
            [from, to] => from_stretch(screen, *from, *to) <= REACH,
            _ => false,
        }
    };
    let fitting = fittings.into_iter().find(reached)?;
    Some((inside.building.clone(), fitting))
}

/// How far `point` lies from the stretch between `from` and `to`.
fn from_stretch(point: Pos2, from: Pos2, to: Pos2) -> f32 {
    let along = to - from;
    let share = match along.length_sq() {
        length if length > 0.0 => ((point - from).dot(along) / length).clamp(0.0, 1.0),
        _ => 0.0,
    };
    (from + along * share - point).length()
}

/// The handle under the pointer at `screen`, with the module it is of.
pub(super) fn at(editor: &Editor, frame: &AreaFrame, screen: Pos2) -> Option<(String, Handle)> {
    let near = |at: Pos<Meters>| (frame.canvas.to_screen(at) - screen).length() <= REACH;
    if let Some(ground) = frame.canvas.to_ground(screen)
        && let Some((node, storey, room, outline)) = room_under(editor, frame, ground)
    {
        return (0..outline.len())
            .find(|side| near(side_of(&outline, *side).0))
            .map(|side| (node, Handle::RoomSide { storey, room, side }));
    }
    let (node, module) = alone(editor, frame)?;
    let (points, closed) = points_of(&module, editor.selection.piece())?;
    let steps = is_steps(frame, &module);
    (handled(frame, &points, closed, steps).into_iter())
        .find(|(_, at)| (*at - screen).length() <= REACH)
        .map(|(handle, _)| (node, handle))
}

/// The handles of the shape through `points`, each where it shows: its points first, then the
/// sides of an outline, then where a point is added on the stretch the pointer is nearest.
/// Steps run straight from one end to the other and take no point between.
fn handled(
    frame: &AreaFrame,
    points: &[Pos<Meters>],
    closed: bool,
    steps: bool,
) -> Vec<(Handle, Pos2)> {
    let canvas = &frame.canvas;
    let near = |at: Pos2| {
        frame
            .pointer
            .map_or(0.0, |pointer| (at - pointer).length_sq())
    };
    let mut corners: Vec<(Handle, Pos2)> = (points.iter().enumerate())
        .map(|(index, point)| (Handle::Point(index), canvas.to_screen(*point)))
        .collect();
    if corners.len() > MOST_HANDLED {
        corners.sort_by(|a, b| near(a.1).total_cmp(&near(b.1)));
        corners.truncate(MOST_HANDLED);
    }
    let shown: Vec<usize> = (corners.iter())
        .filter_map(|(handle, _)| match handle {
            Handle::Point(index) => Some(*index),
            _ => None,
        })
        .collect();
    let mut handles = corners;
    if closed {
        handles.extend(shown.iter().map(|&side| {
            let (middle, out) = side_of(points, side);
            let at = canvas.to_screen(middle);
            let way = (canvas.to_screen(middle + out * 0.6) - at).normalized();
            (Handle::Side(side), at + way * ARROW_OFF)
        }));
    }
    if steps {
        return handles;
    }
    let stretches = if closed {
        points.len()
    } else {
        points.len().saturating_sub(1)
    };
    let middle_of = |from: usize| {
        let (a, b) = (points[from], points[(from + 1) % points.len()]);
        canvas.to_screen(a + (b - a) * 0.5)
    };
    let pointed = (0..stretches)
        .map(|from| (from, middle_of(from)))
        .min_by(|a, b| near(a.1).total_cmp(&near(b.1)));
    handles.extend(pointed.map(|(from, at)| (Handle::Add(from), at)));
    handles
}

/// The handles of what is selected, each by what it is and where it shows, with the name tag
/// of each thing selected: what a probe is told.
pub(super) fn shown(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Vec<ShownHandle> {
    let unpicked = |moves: String, at: Pos2| ShownHandle {
        moves,
        picked: false,
        at,
    };
    let tags = &editor.views.area.view(view_key).tags;
    let mut shown: Vec<ShownHandle> = (name_tags(editor, frame).into_iter())
        .map(|(node, name, at)| {
            let drawn = tags.iter().find(|tag| tag.node == frame.held(&node));
            unpicked(
                format!("name {name}"),
                drawn.map_or(at, |tag| tag.rect.center()),
            )
        })
        .collect();
    if let Some(ground) = frame.pointer_ground
        && let Some((_, _, _, outline)) = room_under(editor, frame, ground)
    {
        shown.extend((0..outline.len()).map(|side| {
            let at = frame.canvas.to_screen(side_of(&outline, side).0);
            unpicked(format!("room side {}", side + 1), at)
        }));
        return shown;
    }
    let Some((_, module)) = alone(editor, frame) else {
        return shown;
    };
    let Some((points, closed)) = points_of(&module, editor.selection.piece()) else {
        return shown;
    };
    let point = if closed { "corner" } else { "point" };
    let steps = is_steps(frame, &module);
    let picked_point = editor
        .views
        .area
        .view(view_key)
        .picked_point
        .map(HeldPlace::place);
    shown.extend(
        (handled(frame, &points, closed, steps).into_iter()).map(|(handle, at)| {
            let moves = match handle {
                Handle::Point(index) => format!("{point} {}", index + 1),
                Handle::Side(side) => format!("side {}", side + 1),
                Handle::Add(after) => format!("add {}", after + 1),
                Handle::RoomSide { side, .. } => format!("room side {}", side + 1),
            };
            ShownHandle {
                moves,
                picked: matches!(handle, Handle::Point(index) if picked_point == Some(index)),
                at,
            }
        }),
    );
    shown
}

/// How many things selected at once bear a name tag: more would hide what they stand on.
const MOST_TAGGED: usize = 16;

/// Whether each of `selected` things bears its name tag.
pub(super) fn tags(selected: usize) -> bool {
    selected <= MOST_TAGGED
}

/// The thing whose name stands at `screen` on the stage.
pub(super) fn named_at(
    editor: &Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    screen: Pos2,
) -> Option<String> {
    let mut tags = editor.views.area.view(view_key).tags.iter();
    let tag = tags.find(|tag| tag.rect.contains(screen))?;
    frame.place_of(editor, &tag.node)
}

/// The name tag of each thing selected, the thing first, where it stands over its box on the
/// screen.
fn name_tags(editor: &Editor, frame: &AreaFrame) -> Vec<(String, String, Pos2)> {
    let selected = selected_nodes(editor, frame);
    if !tags(selected.len()) {
        return Vec::new();
    }
    (selected.iter())
        .filter_map(|node| {
            let name = frame.node_label(frame.scene_node(node)?);
            let bounds = frame.module_bounds(node)?;
            let top =
                (frame.canvas.outline(bounds).into_iter()).min_by(|a, b| a.y.total_cmp(&b.y))?;
            Some((node.clone(), name, top + egui::vec2(0.0, -14.0)))
        })
        .collect()
}

/// Picks the next point of the shape selected alone, or the one before it: what the delete
/// key then takes away, and the readout types the place of.
pub(super) fn step(editor: &mut Editor, view_key: &str, frame: &AreaFrame, forward: bool) {
    let Some((_, module)) = alone(editor, frame) else {
        return;
    };
    let Some((points, _)) = points_of(&module, editor.selection.piece()) else {
        return;
    };
    let count = points.len();
    if count == 0 {
        return;
    }
    let view = editor.views.area.view_mut(view_key);
    let picked = match (view.picked_point.map(HeldPlace::place), forward) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(picked), true) => (picked + 1) % count,
        (Some(picked), false) => (picked + count - 1) % count,
    };
    view.picked_point = Some(HeldPlace::new(picked));
}

/// The module at `node` as dragging `handle` from `from` to `to` leaves it; why not, when the
/// drag can't be made.
fn dragged(
    (module, piece): (&AreaModule, Option<usize>),
    handle: Handle,
    from: Pos<Meters>,
    to: Pos<Meters>,
    fine: bool,
) -> Result<AreaModule, String> {
    let mut changed = module.clone();
    match handle {
        Handle::Point(index) => {
            let (mut points, _) = points_of(module, piece).ok_or("Nothing here has points")?;
            *points.get_mut(index).ok_or("The point is gone")? = snap(to, fine);
            set_points(&mut changed, piece, points);
        }
        Handle::Add(after) => {
            let (mut points, _) = points_of(module, piece).ok_or("Nothing here has points")?;
            if after >= points.len() {
                return Err("The stretch is gone".to_owned());
            }
            points.insert(after + 1, snap(to, fine));
            set_points(&mut changed, piece, points);
        }
        Handle::Side(side) => {
            let (mut points, _) = points_of(module, piece).ok_or("Nothing here has sides")?;
            if side >= points.len() {
                return Err("The side is gone".to_owned());
            }
            let (_, out) = side_of(&points, side);
            let step = if fine { 1.0 / 16.0 } else { 0.5 };
            let by = ((to - from).dot(out) / step).round() * step;
            let next = (side + 1) % points.len();
            points[side] += out * by;
            points[next] += out * by;
            set_points(&mut changed, piece, points);
        }
        Handle::RoomSide { storey, room, side } => {
            let AreaModule::Building(building) = &mut changed else {
                return Err("The building is gone".to_owned());
            };
            let outline: Vec<Pos<Meters>> = (building.rooms(storey).get(room))
                .ok_or("The room is gone")?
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

/// Makes the drag of `handle` of the module `node`, from `from` to `to`, as one step.
pub(super) fn finish(
    editor: &mut Editor,
    frame: &AreaFrame,
    node: &HeldNode,
    handle: Handle,
    from: Pos<Meters>,
    to: Pos<Meters>,
    fine: bool,
) {
    let (piece, frame) = (editor.selection.piece(), AreaSnapshot::clone(frame));
    editor.once_placed_as_it_was(node.clone(), move |editor, node| {
        let mut refused = None;
        nodes::change_scene(editor, &frame.bundle, |scene| {
            let module = scene.module_mut(&node)?;
            match dragged((module, piece), handle, from, to, fine) {
                Ok(changed) => *module = changed,
                Err(why) => {
                    refused = Some(why);
                    return None;
                }
            }
            Some(format!("Reshape {}", frame.label(module)))
        });
        if let Some(why) = refused {
            editor.warn(why);
        }
    });
}

/// Adds a point in the middle of the stretch after the `after`th point of the shape at `node`,
/// and picks it.
pub(super) fn add_at(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    node: &str,
    after: usize,
) {
    let (piece, bundle) = (editor.selection.piece(), frame.bundle.clone());
    let view_key = view_key.to_owned();
    editor.once_placed_as_it_was(frame.held(node), move |editor, node| {
        let added = nodes::change_scene(editor, &bundle, |scene| {
            let module = scene.module_mut(&node)?;
            let (mut points, _) = points_of(module, piece)?;
            let from = *points.get(after)?;
            let to = points[(after + 1) % points.len()];
            points.insert(after + 1, snap(from + (to - from) * 0.5, false));
            set_points(module, piece, points);
            Some("Add a corner".to_owned())
        });
        if added {
            let view = editor.views.area.view_mut(&view_key);
            view.picked_point = Some(HeldPlace::new(after + 1));
        }
    });
}

/// Takes the point picked of the shape selected alone away: whether there was one to take. An
/// outline keeps three corners and a line two.
pub(super) fn remove_point(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) -> bool {
    let Some(picked) = editor.views.area.view_mut(view_key).picked_point.take() else {
        return false;
    };
    let Some((node, module)) = alone(editor, frame) else {
        return false;
    };
    let piece = editor.selection.piece();
    let Some((points, closed)) = points_of(&module, piece) else {
        return false;
    };
    let picked = picked.place();
    if picked >= points.len() || is_steps(frame, &module) {
        return false;
    }
    let least = if closed { 3 } else { 2 };
    if points.len() <= least {
        let what = shapes::kind_label(&module, frame.reader.as_ref(), frame.names.as_ref());
        editor.warn(format!("Delete {what} itself to take it away"));
        return true;
    }
    let bundle = frame.bundle.clone();
    editor.once_placed_as_it_was(frame.held(&node), move |editor, node| {
        nodes::change_scene(editor, &bundle, |scene| {
            let module = scene.module_mut(&node)?;
            let (mut points, _) = points_of(module, piece)?;
            if picked >= points.len() || points.len() <= least {
                return None;
            }
            points.remove(picked);
            set_points(module, piece, points);
            Some("Remove a corner".to_owned())
        });
    });
    true
}

/// Takes the piece picked of the place selected alone away: whether there was one to take. The
/// place stays selected, as all of what is left.
pub(super) fn remove_piece(editor: &mut Editor, frame: &AreaSnapshot) -> bool {
    let Some(piece) = editor.selection.piece() else {
        return false;
    };
    let Some((node, AreaModule::Place(place))) = alone(editor, frame) else {
        return false;
    };
    if place.outlines.len() < 2 || piece >= place.outlines.len() {
        return false;
    }
    let shown = frame.clone();
    editor.once_placed_as_it_was(frame.held(&node), move |editor, node| {
        nodes::change_scene(editor, &shown.bundle, |scene| {
            let module = scene.module_mut(&node)?;
            let AreaModule::Place(place) = module else {
                return None;
            };
            if place.outlines.len() < 2 || piece >= place.outlines.len() {
                return None;
            }
            place.outlines.remove(piece);
            Some(format!("Delete a piece of {}", shown.label(module)))
        });
    });
    true
}

/// Draws the handles of what is selected alone, the point picked filled, and while one is
/// dragged the shape as the drag would leave it.
pub(super) fn overlay(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    let canvas = &frame.canvas;
    let ink = HANDLE_INK;
    let arrow_at = |middle: Pos<Meters>, out: Offset<Meters>, off: f32| {
        let on_side = canvas.to_screen(middle);
        let tip = canvas.to_screen(middle + out * 0.6);
        let way = (tip - on_side).normalized();
        let at = on_side + way * off;
        let across = egui::vec2(-way.y, way.x);
        painter.add(egui::Shape::convex_polygon(
            vec![at + way * 9.0, at - across * 5.0, at + across * 5.0],
            ink,
            EStroke::new(1.0, Color32::BLACK),
        ));
    };
    let arrow = |middle: Pos<Meters>, out: Offset<Meters>| arrow_at(middle, out, ARROW_OFF);
    let dragging = match &view.drag {
        Some(super::AreaDrag::Handle { node, handle, from }) => (frame.drag_ground())
            .zip(frame.place_of(editor, node))
            .map(|(to, node)| (node, *handle, *from, to)),
        _ => None,
    };
    let fine = painter
        .ctx()
        .input(|input| crate::keymap::EditorKey::Unsnapped.held(input));
    if let Some((node, handle, from, to)) = dragging
        && let Some(module) = frame.module(&node)
    {
        let piece = editor.selection.piece();
        match dragged((module, piece), handle, from, to, fine) {
            Ok(AreaModule::Building(building)) => {
                if let Handle::RoomSide { storey, .. } = handle {
                    for room in building.rooms(storey) {
                        let mut outline: Vec<Pos2> = room
                            .iter()
                            .map(|corner| canvas.to_screen(building.place(corner.meters())))
                            .collect();
                        outline.extend(outline.first().copied());
                        ui::paint::dashed_line(painter, &outline, EStroke::new(1.5, ink), 6.0, 4.0);
                    }
                }
            }
            Ok(changed) => {
                if let Some((points, closed)) = points_of(&changed, piece) {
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
        && let Some((_, _, _, outline)) = room_under(editor, frame, ground)
    {
        let mut line = canvas.polyline(&outline);
        line.extend(line.first().copied());
        painter.add(egui::Shape::line(line, EStroke::new(1.5, ink)));
        for side in 0..outline.len() {
            let (middle, out) = side_of(&outline, side);
            arrow_at(middle, out, 0.0);
        }
        return;
    }
    for (node, name, at) in name_tags(editor, frame) {
        frame.labels.tag(at, name, ink, node);
    }
    let Some((_, module)) = alone(editor, frame) else {
        return;
    };
    let Some((points, closed)) = points_of(&module, editor.selection.piece()) else {
        return;
    };
    let steps = is_steps(frame, &module);
    for (handle, at) in handled(frame, &points, closed, steps) {
        match handle {
            Handle::Point(index) if view.picked_point.is_some_and(|at| at.place() == index) => {
                painter.circle_filled(at, 5.0, ink);
                painter.circle_stroke(at, 8.0, EStroke::new(1.5, ink));
            }
            Handle::Point(_) => {
                painter.circle_filled(at, 5.0, Color32::BLACK);
                painter.circle_stroke(at, 5.0, EStroke::new(1.5, ink));
            }
            Handle::Side(side) => {
                let (middle, out) = side_of(&points, side);
                arrow(middle, out);
            }
            Handle::Add(_) => {
                painter.circle_filled(at, 7.0, Color32::BLACK);
                painter.circle_stroke(at, 7.0, EStroke::new(1.0, ink));
                let (across, up) = (egui::vec2(4.0, 0.0), egui::vec2(0.0, 4.0));
                painter.line_segment([at - across, at + across], EStroke::new(1.5, ink));
                painter.line_segment([at - up, at + up], EStroke::new(1.5, ink));
            }
            Handle::RoomSide { .. } => {}
        }
    }
}

/// The colour of the handles of what is selected, and of a room selected.
pub(super) const HANDLE_INK: Color32 = Color32::from_rgb(255, 230, 120);
