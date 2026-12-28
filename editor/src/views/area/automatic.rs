//! What the engine worked out on the stage: a way's lamp post, a strewn pebble, a grown tree, a
//! house's ivy. None is a placed thing, yet a click selects one like any thing, the panel says
//! what it stands there for, and deleting it leaves that one out.

use engine::core::math::Rect;
use engine::core::units::MeterSize;
use engine::core::units::Meters;
use engine::systems::area::automatic::{AutomaticPiece, LaidAutomatic, LeftOut};
use engine::systems::area::place::AreaPlace;
use engine::systems::area::prop::PropPlacement;
use engine::systems::area::scene::{SceneGroup, SceneNode};
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::thing::Thing;
use engine::systems::area::{AreaModule, AreaModuleKind, StoodWork};
use ui::egui::{self, Color32, Pos2, Stroke, Ui};
use ui::{controls, theme};

use super::draw::{self, DrawnChange};
use super::{AreaFrame, AreaSnapshot, nodes, scene_map};
use crate::app::Editor;

/// A piece a module or the ground worked out, found on the stage, and what did.
#[derive(Clone)]
pub struct Worked {
    pub laid: LaidAutomatic,
    pub by: WorkedBy,
}

/// What worked a piece out.
#[derive(Clone, Copy)]
pub enum WorkedBy {
    /// A module, by its place among the modules of the frame's picture.
    Module(usize),
    /// The ground, growing it on the terrain at this place among the area's.
    Ground(usize),
}

/// Leaves `worked` out where it stands, as one step: whether the game took it. What a copy of a
/// saved group brings is left out only in the group.
pub fn leave_out(editor: &mut Editor, snapshot: &AreaSnapshot, worked: &Worked) -> bool {
    let Some(change) = without(snapshot, worked) else {
        return false;
    };
    let label = "Leave out what was worked out here";
    draw::apply(editor, &snapshot.bundle, vec![change], label, "")
}

/// Draws the piece worked out that is selected dotted, and while nothing is in hand the one
/// under the pointer with what it is.
pub(super) fn overlay(painter: &egui::Painter, editor: &Editor, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    if let Some(selected) = &view.worked {
        draw_piece(
            painter,
            frame,
            &selected.laid,
            Stroke::new(2.5, AUTOMATIC_INK),
        );
    }
    if view.draws() {
        return;
    }
    if let Some(at) = frame.pointer
        && let Some(found) = match frame.hit_pointer() {
            Some(node) => prop_under(frame, &node, at),
            None => match beside(frame, at) {
                Some(Beside::Piece(found)) => Some(found),
                _ => None,
            },
        }
    {
        draw_piece(painter, frame, &found.laid, Stroke::new(1.5, AUTOMATIC_INK));
        (frame.labels).chip(
            at + egui::vec2(14.0, -10.0),
            said(frame, &found),
            AUTOMATIC_INK,
        );
    }
}

/// What worked out lies under `screen` on the frame's stage, nearest it: none where nothing
/// does.
pub(super) fn under(frame: &AreaFrame, screen: Pos2) -> Option<Worked> {
    let ground = frame.canvas.to_ground(screen)?;
    let reach = f64::from((PICK_REACH + PROP_RING) / frame.canvas.scale().max(f32::EPSILON));
    let near = Rect::new(ground, Default::default()).inflate(reach, reach);
    worked_within(frame, near)
        .into_iter()
        .filter_map(|found| {
            let off = off_by(&frame.canvas.polyline(&found.laid.line), screen);
            (off <= PICK_REACH).then_some((off, found))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, found)| found)
}

/// The prop that what is written at `node` stands which shows at `screen`: a post of a fence or a
/// lamp of a road where it stands clear of the next one, since so close together that they can't
/// be told apart the line itself is what a click takes, and of those strewn over a place the
/// nearest.
pub(super) fn prop_under(frame: &AreaFrame, node: &str, screen: Pos2) -> Option<Worked> {
    let index = (frame.picture.placed.iter()).position(|placed| *placed.origin == *node)?;
    let off = |laid: &LaidAutomatic| {
        let placed = laid.prop.as_ref()?;
        let height = scene_map::model_height(&frame.content, placed.prop);
        let height = height.unwrap_or(Meters(0.0));
        let top = Meters(placed.rise.0 + height.0 * f64::from(placed.scale));
        let stands = [placed.rise, top].map(|up| frame.canvas.lifted(placed.at, up));
        Some((off_by(&stands, screen) - PROP_RING).max(0.0))
    };
    let laid = match frame.module(node)? {
        AreaModule::Wall(_) | AreaModule::Way(_) => {
            let area = frame.area();
            let works = area.parts.brought::<StoodWork>(area.key_of(index as u32)?);
            let mut near = (works.iter().flat_map(|stood| &stood.work.automatic))
                .filter_map(|laid| Some((off(laid)?, laid)))
                .filter(|(off, _)| *off <= PICK_REACH);
            let (off, laid) = near.next()?;
            (off <= 0.0 && near.next().is_none()).then(|| laid.clone())
        }
        AreaModule::Place(place) => {
            let (off, laid) = (strewn_near(frame, place, screen)?.into_iter())
                .filter(|(module, _)| *module as usize == index)
                .filter_map(|(_, placed)| {
                    let laid = LaidAutomatic::prop(placed);
                    Some((off(&laid)?, laid))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))?;
            (off <= 0.0 || frame.shows_prop_of(node, screen)).then_some(laid)
        }
        _ => None,
    }?;
    Some(Worked {
        laid,
        by: WorkedBy::Module(index),
    })
}

/// The props strewn so near what shows at `screen` that one of the size `place` strews could show
/// there, each with the module that strews it.
fn strewn_near(
    frame: &AreaFrame,
    place: &AreaPlace,
    screen: Pos2,
) -> Option<Vec<(u32, PropPlacement)>> {
    let scatter = place.scatter.as_ref()?;
    let ground = frame.canvas.to_ground(screen)?;
    let tallest = (scatter.props.iter())
        .filter_map(|prop| scene_map::model_height(&frame.content, *prop))
        .map(|height| height.0)
        .fold(0.0, f64::max);
    let ring = f64::from(PROP_RING / frame.canvas.scale().max(f32::EPSILON));
    let leans = 1.0 / f64::from(frame.canvas.camera.pitch.0).tan();
    let reach = tallest * f64::from(scatter.size.max) * leans + ring;
    let near = Rect::new(ground, Default::default()).inflate(reach, reach);
    Some(strewn_within(frame, near).collect())
}

/// The props the patches of the picture strew within `rect`, each with the module that strews it.
fn strewn_within(
    frame: &AreaSnapshot,
    rect: Rect<Meters>,
) -> impl Iterator<Item = (u32, PropPlacement)> {
    let area = frame.area();
    let strewn = area.strewn_within(rect);
    strewn.filter_map(|(by, placed)| Some((area.place_of(by)?, placed.clone())))
}

/// What a click where nothing placed is hit takes.
enum Beside {
    Piece(Worked),
    /// The fence written there.
    Fence(String),
}

/// What lies at `screen` where nothing placed is hit: a fence, thinner than a pointer is sure, from
/// within reach of its line, or the post of it pointed at, else what is worked out nearest.
fn beside(frame: &AreaFrame, screen: Pos2) -> Option<Beside> {
    let fence = (frame.doc.of_kind(AreaModuleKind::Wall))
        .filter(|module| frame.pickable(module.pointer))
        .filter_map(|module| match module.module {
            AreaModule::Wall(run) => {
                let off = off_by(&frame.canvas.polyline(&run.points), screen);
                (off <= PICK_REACH).then_some((off, module.pointer))
            }
            _ => None,
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, node)) = fence else {
        return under(frame, screen).map(Beside::Piece);
    };
    Some(match prop_under(frame, node, screen) {
        Some(post) => Beside::Piece(post),
        None => Beside::Fence(node.to_owned()),
    })
}

/// Selects `worked` in place of anything placed.
pub(super) fn pick(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot, worked: Worked) {
    nodes::select(editor, &frame.bundle, Vec::new());
    editor.views.area.view_mut(view_key).worked = Some(worked);
}

/// Selects what the click takes where it hits nothing placed: whether anything lies there.
pub(super) fn click(editor: &mut Editor, view_key: &str, frame: &AreaFrame) -> bool {
    match frame.pointer.and_then(|at| beside(frame, at)) {
        Some(Beside::Piece(worked)) => pick(editor, view_key, frame, worked),
        Some(Beside::Fence(node)) => nodes::select(editor, &frame.bundle, vec![node]),
        None => return false,
    }
    true
}

/// The panel of the piece worked out that is selected: what it is, what it stands there
/// because of, and how to go to that or leave the piece out.
pub(super) fn panel(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaSnapshot) {
    let Some(worked) = editor.views.area.view(view_key).worked.clone() else {
        return;
    };
    ui.label(theme::strong(what(frame, &worked)));
    if let Some(cause) = cause(frame, &worked) {
        ui.label(format!("Stands here because of {cause}"));
    }
    if let Some(group) = through_copy(frame, &worked) {
        ui.label(theme::muted(format!("From {group}")));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if controls::button(ui, "Go to it").clicked() {
            go_to(editor, view_key, frame, &worked);
        }
        let gone = without(frame, &worked).is_some();
        let left = ui.add_enabled_ui(gone, |ui| controls::button(ui, "Leave it out"));
        if left.inner.clicked() {
            delete(editor, view_key, frame);
        }
    });
}

/// Leaves out the piece worked out that is selected, as deleting a thing takes it away, and goes
/// to what laid it, whose panel puts it back: whether one was selected.
pub(super) fn delete(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) -> bool {
    let Some(worked) = editor.views.area.view_mut(view_key).worked.take() else {
        return false;
    };
    if leave_out(editor, frame, &worked)
        && let Some((_, node)) = source(frame, &worked)
    {
        nodes::select(editor, &frame.bundle, vec![node]);
    }
    true
}

/// Turns the scatter at `node` into the things it strews, each a placed thing of its own in a
/// group of the scatter's name, as one step.
pub(super) fn make_separate(editor: &mut Editor, frame: &AreaSnapshot, node: &str) -> bool {
    let Some(index) = (frame.picture.placed.iter()).position(|placed| *placed.origin == *node)
    else {
        return false;
    };
    let Some(bounds) = frame.module_bounds(node) else {
        return false;
    };
    let things: Vec<SceneNode> = strewn_within(frame, bounds)
        .filter(|(module, _)| *module as usize == index)
        .map(|(_, placed)| {
            SceneNode::module(AreaModule::Thing(Thing {
                turn: placed.yaw,
                scale: placed.scale,
                lift: placed.rise,
                ..Thing::of(placed.prop, placed.at)
            }))
        })
        .collect();
    if things.is_empty() {
        editor.warn("It strews nothing here");
        return false;
    }
    let name = row_name(frame, node);
    let label = format!("Make {} separate things of {name}", things.len());
    let group = SceneNode::Group(SceneGroup {
        name: Some(name),
        children: things,
    });
    draw::apply(
        editor,
        &frame.bundle,
        vec![
            DrawnChange::Remove(node.to_owned()),
            DrawnChange::AddNodes(vec![group]),
        ],
        &label,
        nodes::place_of(node).map_or("", |(folder, _)| folder),
    )
}

/// How the overlay draws what the engine worked out.
pub const AUTOMATIC_INK: Color32 = Color32::from_rgb(236, 236, 226);

/// How near the pointer, in points, something worked out lies for a click to find it.
const PICK_REACH: f32 = 8.0;

/// How round a prop worked out is drawn, in points.
const PROP_RING: f32 = 7.0;

fn draw_piece(painter: &egui::Painter, frame: &AreaFrame, laid: &LaidAutomatic, stroke: Stroke) {
    let line = frame.canvas.polyline(&laid.line);
    match line.as_slice() {
        [only] => ui::paint::dotted_ring(painter, *only, PROP_RING, stroke),
        _ => ui::paint::dotted_line(painter, &line, stroke),
    }
}

/// How far `screen` lies from the line through `points`, or the spot where it is one, in
/// points; a spot counts as far as its ring's edge.
fn off_by(points: &[Pos2], screen: Pos2) -> f32 {
    match points {
        [] => f32::INFINITY,
        [only] => (only.distance(screen) - PROP_RING).max(0.0),
        _ => points
            .windows(2)
            .map(|pair| {
                let (from, to) = (pair[0], pair[1]);
                let way = to - from;
                let along =
                    ((screen - from).dot(way) / way.length_sq().max(f32::EPSILON)).clamp(0.0, 1.0);
                (from + way * along).distance(screen)
            })
            .fold(f32::INFINITY, f32::min),
    }
}

/// Everything the engine worked out lying within `rect` of the snapshot's picture: what the
/// scene's modules laid, the props its strewn patches strew, and those the ground grows.
pub fn worked_within(frame: &AreaSnapshot, rect: Rect<Meters>) -> Vec<Worked> {
    let area = frame.area();
    let mut found = Vec::new();
    for (by, stood) in area.parts.near::<StoodWork>(rect) {
        let automatic = stood.work.automatic.iter();
        let mut within = automatic
            .filter(|laid| laid.line.iter().any(|at| rect.contains(*at)))
            .peekable();
        if within.peek().is_none() {
            continue;
        }
        let Some(module) = area.place_of(by.node) else {
            continue;
        };
        found.extend(within.map(|laid| Worked {
            laid: laid.clone(),
            by: WorkedBy::Module(module as usize),
        }));
    }
    // A prop is told from the next only from near. A reach over more ground than a chunk of
    // scenery is a view that shows none of them apart, and making all it covers would never end
    // on ground as wide as a world.
    if rect.size.width.max(rect.size.height) > 2.0 * SceneryChunk::SIDE.0 {
        return found;
    }
    found.extend(strewn_within(frame, rect).map(|(module, placed)| Worked {
        laid: LaidAutomatic::prop(placed),
        by: WorkedBy::Module(module as usize),
    }));
    for chunk in SceneryChunk::within(area.size.bounds(), rect).iter() {
        let grown = area.grown_at_hand(chunk);
        for grown in grown.iter().flat_map(|grown| &grown.props) {
            if !rect.contains(grown.placed.at) {
                continue;
            }
            let terrain = area.stands().grown()[grown.stand].slot;
            found.push(Worked {
                laid: LaidAutomatic::prop(grown.placed.clone()),
                by: WorkedBy::Ground(terrain),
            });
        }
    }
    found
}

/// What the pointer's label calls `worked`: what it is, and what it stands there because of.
fn said(frame: &AreaSnapshot, worked: &Worked) -> String {
    let what = what(frame, worked);
    match cause(frame, worked) {
        Some(cause) => format!("{what} · because of {cause}"),
        None => what,
    }
}

fn what(frame: &AreaSnapshot, worked: &Worked) -> String {
    match (&worked.laid.prop, worked.laid.piece) {
        (Some(placed), _) => frame.called(placed.prop.path(&frame.content)),
        (None, AutomaticPiece::Wall) => "Wall along the low side".to_owned(),
        (None, AutomaticPiece::Steps) => "Steps up the rise".to_owned(),
        (None, _) => "A piece".to_owned(),
    }
}

/// What `worked` stands there because of, as its row of the scene or its terrain is named.
fn cause(frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    match worked.by {
        WorkedBy::Ground(terrain) => {
            let terrain = frame.area().terrains.get(terrain)?;
            Some(frame.called(terrain.path(&frame.content)))
        }
        WorkedBy::Module(_) => {
            let (_, node) = source(frame, worked)?;
            Some(row_name(frame, &node))
        }
    }
}

fn row_name(frame: &AreaSnapshot, node: &str) -> String {
    (frame.scene_node(node))
        .map(|node| frame.node_label(node))
        .unwrap_or_default()
}

/// Goes to what `worked` stands there because of: selects the thing that laid it, or opens the
/// page of the terrain that grows it.
fn go_to(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot, worked: &Worked) {
    match worked.by {
        WorkedBy::Ground(terrain) => {
            if let Some(terrain) = frame.area().terrains.get(terrain) {
                let path = terrain.path(&frame.content).to_owned();
                editor.open_path(&path);
            }
        }
        WorkedBy::Module(_) => {
            if let Some((_, node)) = source(frame, worked) {
                editor.views.area.view_mut(view_key).worked = None;
                nodes::select(editor, &frame.bundle, vec![node]);
            }
        }
    }
}

/// The module that worked `worked` out, with the pointer of the node that is or brings it: a
/// strew a building is dressed with is brought by its building.
fn source(frame: &AreaSnapshot, worked: &Worked) -> Option<(usize, String)> {
    let WorkedBy::Module(module) = &worked.by else {
        return None;
    };
    let placed = frame.picture.placed.get(*module)?;
    Some((*module, placed.origin.to_string()))
}

/// The name of the saved group `worked` comes from, where it comes through a copy: what only that
/// group changes.
fn through_copy(frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    let (module, _) = source(frame, worked)?;
    let placed = &frame.picture.placed[module];
    let (group, _) = placed.chain.first()?;
    Some(frame.called(group.path(&frame.content)))
}

/// What leaves `worked` out: the ground without it, or the node that laid it with that said. None
/// for something a copy of a saved group brings.
fn without(frame: &AreaSnapshot, worked: &Worked) -> Option<DrawnChange> {
    let Worked { laid, by } = worked;
    let gone = LeftOut::new(laid.middle(), laid.piece);
    if let WorkedBy::Ground(_) = by {
        return Some(DrawnChange::LeaveOut(gone.at()));
    }
    through_copy(frame, worked).is_none().then_some(())?;
    let (_, node) = source(frame, worked)?;
    let mut module = frame.module(&node)?.clone();
    match &mut module {
        AreaModule::Place(place) => place.left_out.push(gone.at()),
        module => module.left_out_mut()?.push(gone),
    }
    Some(DrawnChange::Set(node, module))
}
