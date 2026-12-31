//! What the engine worked out on the stage: a way's lamp post, a strewn pebble, a grown tree, a
//! house's ivy. None is a placed thing, yet a click selects one like any thing, the panel says
//! what it stands there for, and deleting it leaves that one out.

use engine::core::math::{Pos, Rect};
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
use ui::{controls, space, theme};

use super::draw::{self, DrawnChange};
use super::{AreaFrame, AreaSnapshot, mapped, nodes};
use crate::app::Editor;
use crate::doc::HeldNode;

/// A piece a module or the ground worked out, found on the stage, and what did.
#[derive(Clone)]
pub struct Worked {
    pub laid: LaidAutomatic,
    pub by: WorkedBy,
    /// The snapshot it was found on.
    seen: u64,
}

/// What worked a piece out.
#[derive(Clone)]
pub enum WorkedBy {
    /// What is written at a node, or what that brings: a strew a building is dressed with is brought
    /// by its building. Where it comes through a copy, only the saved group at `through` changes it.
    Node {
        node: HeldNode,
        through: Option<String>,
    },
    /// The ground, growing it on the terrain at this path.
    Ground(String),
}

impl WorkedBy {
    /// The `module`th of the picture of `frame`: none where it isn't known of which scene that is.
    fn module(frame: &AreaSnapshot, module: usize) -> Option<WorkedBy> {
        let modules = &frame.picture.placed;
        let placed = modules.get(module)?;
        let through = placed.chain.first();
        Some(WorkedBy::Node {
            node: HeldNode::new(
                &frame.bundle,
                &**modules.origin_of(placed),
                frame.pictured_in?,
            ),
            through: through.map(|(group, _)| group.path(&frame.content).to_owned()),
        })
    }
}

/// Leaves `worked` out where it stands, as one step, and goes to what laid it, whose panel puts it back.
/// What a copy of a saved group brings is left out only in the group.
pub fn leave_out(editor: &mut Editor, snapshot: &AreaSnapshot, worked: &Worked) {
    let label = "Leave out what was worked out here";
    let gone = LeftOut::new(worked.laid.middle(), worked.laid.piece);
    match &worked.by {
        WorkedBy::Ground(_) => {
            let change = DrawnChange::LeaveOut(gone.at());
            draw::apply(editor, &snapshot.bundle, vec![change], label, "");
        }
        WorkedBy::Node {
            node,
            through: None,
        } => {
            let bundle = snapshot.bundle.clone();
            editor.once_placed(node.clone(), move |editor, node| {
                let left = nodes::change_scene(editor, &bundle, |scene| {
                    match scene.module_mut(&node)? {
                        AreaModule::Place(place) => place.left_out.push(gone.at()),
                        module => module.left_out_mut()?.push(gone),
                    }
                    Some(label.to_owned())
                });
                if left {
                    editor.select_nodes(&bundle, vec![node]);
                }
            });
        }
        WorkedBy::Node { .. } => {}
    }
}

/// Lets go of the piece selected where what is worked out now has it no more.
pub(super) fn settle(editor: &mut Editor, view_key: &str, snapshot: &AreaSnapshot) {
    let view = editor.views.area.view(view_key);
    let Some(worked) = view
        .worked
        .as_ref()
        .filter(|worked| worked.seen != snapshot.made)
    else {
        return;
    };
    let near = Rect::new(worked.laid.middle(), Default::default()).inflate(0.5, 0.5);
    let is_known = match &worked.by {
        WorkedBy::Node { .. } => true,
        WorkedBy::Ground(_) => SceneryChunk::within(snapshot.area().size.bounds(), near)
            .iter()
            .all(|chunk| snapshot.area().grown_at_hand(chunk).is_some()),
    };
    if !is_known {
        return;
    }
    let mut stands = worked_within(snapshot, near).into_iter();
    let stands = stands.find(|now| now.laid == worked.laid);
    editor.views.area.view_mut(view_key).worked = stands;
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
            said(editor, frame, &found),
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
    let index = frame.placed_at(node).next()? as usize;
    let off = |laid: &LaidAutomatic| {
        let placed = laid.prop.as_ref()?;
        let height = mapped::model_height(&frame.content, placed.prop);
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
        by: WorkedBy::module(frame, index)?,
        seen: frame.made,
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
        .filter_map(|prop| mapped::model_height(&frame.content, *prop))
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
    let fence = (frame
        .doc
        .within(AreaModuleKind::Wall, ground_about(frame, screen)))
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

/// The ground within a pick's reach of `screen`: all that is seen where the reach goes past the ground.
fn ground_about(frame: &AreaFrame, screen: Pos2) -> Rect<Meters> {
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let grounds: Option<Vec<Pos<Meters>>> = corners
        .map(|(x, y)| (frame.canvas).to_ground(screen + egui::vec2(x, y) * PICK_REACH))
        .into_iter()
        .collect();
    grounds.map_or_else(|| frame.seen_ground(), Rect::from_points)
}

/// Selects `worked` in place of anything placed.
pub(super) fn pick(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot, worked: Worked) {
    frame.select(editor, Vec::new());
    editor.views.area.view_mut(view_key).worked = Some(worked);
}

/// Selects what the click takes where it hits nothing placed: whether anything lies there.
pub(super) fn click(editor: &mut Editor, view_key: &str, frame: &AreaFrame) -> bool {
    match frame.pointer.and_then(|at| beside(frame, at)) {
        Some(Beside::Piece(worked)) => pick(editor, view_key, frame, worked),
        Some(Beside::Fence(node)) => frame.select(editor, vec![node]),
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
    if let Some(cause) = cause(editor, frame, &worked) {
        ui.label(format!("Stands here because of {cause}"));
    }
    let through = match &worked.by {
        WorkedBy::Node { through, .. } => through.as_deref(),
        WorkedBy::Ground(_) => None,
    };
    if let Some(group) = through {
        ui.label(theme::muted(format!("From {}", frame.called(group))));
    }
    space::group(ui);
    ui.horizontal(|ui| {
        if controls::button(ui, "Go to it").clicked() {
            go_to(editor, view_key, frame, &worked);
        }
        let left = ui.add_enabled_ui(through.is_none(), |ui| controls::button(ui, "Leave it out"));
        if left.inner.clicked() {
            delete(editor, view_key, frame);
        }
    });
}

/// Leaves out the piece worked out that is selected, as deleting a thing takes it away: whether one was
/// selected.
pub(super) fn delete(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) -> bool {
    let Some(worked) = editor.views.area.view_mut(view_key).worked.take() else {
        return false;
    };
    leave_out(editor, frame, &worked);
    true
}

/// Turns the scatter at `node` into the things it strews, each a placed thing of its own in a
/// group of the scatter's name, as one step.
pub(super) fn make_separate(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let Some(index) = frame.placed_at(node).next() else {
        return;
    };
    let Some(bounds) = frame.module_bounds(node) else {
        return;
    };
    let things: Vec<SceneNode> = strewn_within(frame, bounds)
        .filter(|(module, _)| *module == index)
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
        return;
    }
    let name = row_name(frame, node);
    let label = format!("Make {} separate things of {name}", things.len());
    let group = SceneNode::group(SceneGroup {
        name: Some(name),
        children: things,
    });
    let bundle = frame.bundle.clone();
    editor.once_placed(frame.held(node), move |editor, node| {
        let folder = nodes::place_of(&node).map_or("", |(folder, _)| folder);
        let mut landed = Vec::new();
        let applied = nodes::change_scene(editor, &bundle, |scene| {
            let (made, _) = nodes::restructure(scene, |tree| {
                tree.remove(std::slice::from_ref(&node));
                tree.append_in(folder, vec![group])
            });
            landed = made.ok()?;
            Some(label)
        });
        if applied {
            editor.select_nodes(&bundle, landed);
        }
    });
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
        let Some(by) = WorkedBy::module(frame, module as usize) else {
            continue;
        };
        found.extend(within.map(|laid| Worked {
            laid: laid.clone(),
            by: by.clone(),
            seen: frame.made,
        }));
    }
    // A prop is told from the next only from near. A reach over more ground than a chunk of
    // scenery is a view that shows none of them apart, and making all it covers would never end
    // on ground as wide as a world.
    if rect.size.width.max(rect.size.height) > 2.0 * SceneryChunk::SIDE.0 {
        return found;
    }
    found.extend(strewn_within(frame, rect).filter_map(|(module, placed)| {
        Some(Worked {
            laid: LaidAutomatic::prop(placed),
            by: WorkedBy::module(frame, module as usize)?,
            seen: frame.made,
        })
    }));
    for chunk in SceneryChunk::within(area.size.bounds(), rect).iter() {
        let grown = area.grown_at_hand(chunk);
        for grown in grown.iter().flat_map(|grown| &grown.props) {
            if !rect.contains(grown.placed.at) {
                continue;
            }
            let Some(terrain) = area.terrains.get(grown.stand.slot) else {
                continue;
            };
            found.push(Worked {
                laid: LaidAutomatic::prop(grown.placed.clone()),
                by: WorkedBy::Ground(terrain.path(&frame.content).to_owned()),
                seen: frame.made,
            });
        }
    }
    found
}

/// What the pointer's label calls `worked`: what it is, and what it stands there because of.
fn said(editor: &Editor, frame: &AreaSnapshot, worked: &Worked) -> String {
    let what = what(frame, worked);
    match cause(editor, frame, worked) {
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
fn cause(editor: &Editor, frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    match &worked.by {
        WorkedBy::Ground(terrain) => Some(frame.called(terrain)),
        WorkedBy::Node { node, .. } => Some(row_name(frame, &frame.place_of(editor, node)?)),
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
    match &worked.by {
        WorkedBy::Ground(terrain) => editor.open_path(terrain),
        WorkedBy::Node { node, .. } => {
            if let Some(node) = frame.place_of(editor, node) {
                editor.views.area.view_mut(view_key).worked = None;
                frame.select(editor, vec![node]);
            }
        }
    }
}
