//! The Automatic overlay: everything the engine worked out on the stage drawn dotted, each piece
//! named by what worked it out, and a click on one to leave it out where it stands.

use engine::core::math::Rect;
use engine::core::units::MeterSize;
use engine::core::units::Meters;
use engine::systems::area::automatic::{AutomaticPiece, LaidAutomatic, LeftOut};
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::{AreaModule, LaidModule};
use ui::egui::{self, Color32, Pos2, RichText, Stroke, Ui};
use ui::menu;

use super::draw::{self, DrawnChange};
use super::{AreaFrame, AreaOverlay, AreaSnapshot};
use crate::app::Editor;
use crate::tabs::file_title;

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
    draw::apply(editor, &snapshot.bundle, vec![change], label)
}

/// What was chosen in the menu of something worked out.
enum Chosen {
    LeaveOut,
    Open,
}

/// Where a click on the stage opened the menu of something worked out, and what it was.
#[derive(Clone)]
pub struct WorkedMenu {
    pub at: Pos2,
    pub worked: Worked,
}

/// Draws what the engine worked out within the frame's view dotted, with what the pointer is
/// over named, and says which is which. A click finds one only while `selecting`.
pub(super) fn overlay(painter: &egui::Painter, frame: &AreaFrame, selecting: bool) {
    let stroke = Stroke::new(1.5, AUTOMATIC_INK);
    for found in worked_within(frame, told_ground(frame)) {
        draw_piece(painter, frame, &found.laid, stroke);
    }
    if let Some(found) = frame.pointer.and_then(|at| under(frame, at)) {
        draw_piece(painter, frame, &found.laid, Stroke::new(2.5, AUTOMATIC_INK));
        if let Some(at) = frame.pointer {
            let said = said(frame, &found);
            frame.labels.chip(
                at + egui::vec2(14.0, -10.0),
                if selecting {
                    format!("{said} · click to leave it out")
                } else {
                    said
                },
                AUTOMATIC_INK,
            );
        }
    }
    frame.labels.chip(
        frame.canvas.screen.left_top() + egui::vec2(12.0, 40.0),
        "Dotted: worked out by the engine · Solid: drawn by you",
        AUTOMATIC_INK,
    );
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

/// Opens the menu of what worked out lies under the click, where the view shows the Automatic
/// overlay: whether one did.
pub(super) fn click(editor: &mut Editor, view_key: &str, frame: &AreaFrame) -> bool {
    let view = editor.views.area.view(view_key);
    if !view.overlays.contains(&AreaOverlay::Automatic) {
        return false;
    }
    let Some(at) = frame.pointer else {
        return false;
    };
    let Some(worked) = under(frame, at) else {
        return false;
    };
    egui::Popup::open_id(&frame.response.ctx, menu_id(view_key));
    editor.views.area.view_mut(view_key).worked_menu = Some(WorkedMenu { at, worked });
    true
}

/// The menu a click on something worked out opened: leave it out here, or open the file that worked
/// it out.
pub(super) fn show_menu(ui: &mut Ui, editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let id = menu_id(view_key);
    if !egui::Popup::is_id_open(ui.ctx(), id) {
        return;
    }
    let Some(WorkedMenu { at, worked }) = editor.views.area.view(view_key).worked_menu.clone()
    else {
        return;
    };
    let through = through_copy(frame, &worked);
    let gone = without(frame, &worked);
    let file = file_of(frame, &worked);
    let mut chosen = None;
    egui::Popup::new(
        id,
        ui.ctx().clone(),
        egui::PopupAnchor::Position(at),
        ui.layer_id(),
    )
    .open_memory(None)
    .show(|ui| {
        ui.set_min_width(220.0);
        ui.label(RichText::new(said(frame, &worked)).strong());
        if let Some(group) = &through {
            ui.label(
                RichText::new(format!(
                    "It comes from {group}: change it on the group's page"
                ))
                .weak(),
            );
        }
        if gone.is_some() && menu::entry(ui, "Leave it out here").clicked() {
            chosen = Some(Chosen::LeaveOut);
            ui.close();
        }
        if let Some(file) = &file
            && menu::entry(ui, format!("Open {}", file_title(file))).clicked()
        {
            chosen = Some(Chosen::Open);
            ui.close();
        }
    });
    match chosen {
        Some(Chosen::LeaveOut) => {
            leave_out(editor, frame, &worked);
        }
        Some(Chosen::Open) => {
            if let Some(file) = file {
                editor.open_path(&file);
            }
        }
        None => {}
    }
}

/// The ground near enough the eye for pieces worked out a metre apart to be told apart, their
/// rings side by side: what the overlay draws pieces on, however far the view reaches.
fn told_ground(frame: &AreaFrame) -> Rect<Meters> {
    let view = frame.canvas.view();
    let ring = f64::from(2.0 * PROP_RING);
    let reach = view.lens().shown_within(Meters(TOLD_APART / ring)).0;
    let eye = frame.canvas.origin().ground_pos(view.eye());
    let drawn = frame.drawn_ground();
    Rect::new(eye, Default::default())
        .inflate(reach, reach)
        .intersection(&drawn)
        .unwrap_or_else(|| Rect::new(drawn.origin, Default::default()))
}

/// How far apart pieces worked out lie that the overlay tells apart.
const TOLD_APART: f64 = 1.0;

/// How the overlay draws what the engine worked out.
pub const AUTOMATIC_INK: Color32 = Color32::from_rgb(236, 236, 226);

/// How near the pointer, in points, something worked out lies for a click to find it.
const PICK_REACH: f32 = 8.0;

/// How round a prop worked out is drawn, in points.
const PROP_RING: f32 = 7.0;

fn menu_id(view_key: &str) -> egui::Id {
    egui::Id::new((view_key, "worked out"))
}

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
    let mut found: Vec<Worked> = (area.automatic.iter())
        .filter(|(_, laid)| laid.line.iter().any(|at| rect.contains(*at)))
        .map(|(module, laid)| Worked {
            laid: laid.clone(),
            by: WorkedBy::Module(*module as usize),
        })
        .collect();
    found.extend(
        (area.strewn_by_module_within(rect).into_iter()).map(|(module, placed)| Worked {
            laid: LaidAutomatic::prop(placed),
            by: WorkedBy::Module(module as usize),
        }),
    );
    for chunk in SceneryChunk::within(area.size.bounds(), rect).iter() {
        for grown in area.grown_in(chunk).iter() {
            if !rect.contains(grown.placed.at) {
                continue;
            }
            let terrain = area.stands.grown()[grown.stand].slot;
            found.push(Worked {
                laid: LaidAutomatic::prop(grown.placed.clone()),
                by: WorkedBy::Ground(terrain),
            });
        }
    }
    found
}

/// What the menu and the pointer's label call `worked`: what it is, and what worked it out.
fn said(frame: &AreaSnapshot, worked: &Worked) -> String {
    let content = &frame.content;
    let named = |path: &str| file_title(path).to_owned();
    let Worked { laid, by } = worked;
    let what = match (&laid.prop, laid.piece) {
        (Some(placed), _) => file_title(placed.prop.path(content)).to_owned(),
        (None, AutomaticPiece::Wall) => "Wall along the low side".to_owned(),
        (None, AutomaticPiece::Steps) => "Steps up the rise".to_owned(),
        (None, _) => "A piece".to_owned(),
    };
    let from = match *by {
        WorkedBy::Ground(terrain) => frame
            .area()
            .terrains
            .get(terrain)
            .map(|terrain| format!("grown by {}", file_title(terrain.path(content)))),
        WorkedBy::Module(module) => {
            let placed = frame.picture.placed.get(module);
            placed.and_then(|placed| match &placed.module {
                LaidModule::Way(way) => Some(format!("from {}", named(way.way.path(content)))),
                LaidModule::Floor(floor) => {
                    Some(format!("from {}", named(floor.floor.path(content))))
                }
                LaidModule::Wall(run) => Some(format!("from {}", named(run.wall.path(content)))),
                LaidModule::Strewn(_) => match (placed.dressing, module.checked_sub(1)) {
                    (Some(_), Some(before)) => match &frame.picture.placed[before].module {
                        LaidModule::Building(building) => {
                            let kind = named(building.building.path(content));
                            Some(format!("dressing of {kind}"))
                        }
                        _ => None,
                    },
                    _ => Some("scattered".to_owned()),
                },
                _ => None,
            })
        }
    };
    match from {
        Some(from) => format!("{what} · {from}"),
        None => what,
    }
}

/// The module that worked `worked` out, with the pointer of the node that is or brings it: a
/// strew a building is dressed with is brought by its building.
fn source(frame: &AreaSnapshot, worked: &Worked) -> Option<(usize, String)> {
    let WorkedBy::Module(module) = &worked.by else {
        return None;
    };
    let placed = frame.picture.placed.get(*module)?;
    Some((*module, placed.origin.clone()))
}

/// The name of the saved group `worked` comes from, where it comes through a copy: what only that
/// group changes.
fn through_copy(frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    let (module, _) = source(frame, worked)?;
    let placed = &frame.picture.placed[module];
    let (group, _) = placed.chain.first()?;
    Some(file_title(group.path(&frame.content)).to_owned())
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

/// The file that worked `worked` out, to open: the kind of the module, or the terrain that grows
/// it.
fn file_of(frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    let content = &frame.content;
    let path = match worked.by {
        WorkedBy::Ground(terrain) => frame.area().terrains.get(terrain)?.path(content),
        WorkedBy::Module(module) => {
            let placed = frame.picture.placed.get(module)?;
            match &placed.module {
                LaidModule::Way(way) => way.way.path(content),
                LaidModule::Floor(floor) => floor.floor.path(content),
                LaidModule::Wall(run) => run.wall.path(content),
                _ => return None,
            }
        }
    };
    Some(path.to_owned())
}
