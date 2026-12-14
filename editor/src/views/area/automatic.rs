//! The Automatic overlay: everything the engine worked out on the stage drawn dotted, each piece
//! named by what worked it out, and a click on one to take it over as an ordinary node or to
//! leave it out where it stands.

use engine::core::content::{ContentScope, rescoped};
use engine::core::math::Rect;
use engine::core::units::MeterSize;
use engine::core::units::Meters;
use engine::systems::area::automatic::{AutomaticPiece, LaidAutomatic, Skip};
use engine::systems::area::prop::StrewOf;
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::{AreaModule, Strewn};
use engine::systems::build::{Alongside, Climb, WallRun};
use engine::systems::region::RegionDef;
use engine::systems::region::naming::NAMED_FOLDER;
use engine::systems::way::Way;
use ui::egui::{self, Color32, Pos2, RichText, Stroke, Ui};
use ui::menu;

use super::draw::{self, DrawnChange};
use super::nodes::{self, label_of};
use super::{AreaFrame, AreaOverlay, AreaSnapshot};
use crate::app::Editor;
use crate::tabs::file_title;

/// Something the engine worked out, found on the stage.
#[derive(Clone)]
pub enum Worked {
    /// A piece a module or the ground worked out, and what did.
    Piece { laid: LaidAutomatic, by: WorkedBy },
    /// A region named from the land, by the pointer of its node.
    Named(String),
}

/// What worked a piece out.
#[derive(Clone, Copy)]
pub enum WorkedBy {
    /// A module, by its place among the modules of the frame's picture.
    Module(usize),
    /// The ground, growing it on the terrain at this place among the area's.
    Ground(usize),
}

/// How a designer takes over something the engine worked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeOver {
    /// It becomes an ordinary node of the scene, and what worked it out stops working it out
    /// there.
    Detach,
    /// It is left out where it stands.
    RemoveHere,
}

/// Everything the engine worked out lying within `rect` of the snapshot's picture: the pieces
/// its modules and its ground worked out, then the regions named from its land.
pub fn worked_within(snapshot: &AreaSnapshot, rect: Rect<Meters>) -> Vec<Worked> {
    let mut found = pieces_within(snapshot, rect);
    found.extend(
        named_within(snapshot, rect)
            .into_iter()
            .map(|(node, _)| Worked::Named(node)),
    );
    found
}

/// Takes `worked` over as `how` says, as one step: whether the game took it. Something a
/// blueprint brings is taken over only in the blueprint, and a region named from the land that
/// has no key is left out only by taking it over.
pub fn take_over(
    editor: &mut Editor,
    snapshot: &AreaSnapshot,
    worked: &Worked,
    how: TakeOver,
) -> bool {
    let changes = match how {
        TakeOver::Detach => detached(snapshot, worked),
        TakeOver::RemoveHere => removed(snapshot, worked),
    };
    let Some(changes) = changes else {
        return false;
    };
    let label = match how {
        TakeOver::Detach => "Detach what was worked out",
        TakeOver::RemoveHere => "Remove what was worked out here",
    };
    draw::apply(editor, &snapshot.bundle, changes, label)
}

/// Where a click on the stage opened the menu of something worked out, and what it was.
#[derive(Clone)]
pub struct WorkedMenu {
    pub at: Pos2,
    pub worked: Worked,
}

/// Draws what the engine worked out within the frame's view dotted, with what the pointer is
/// over named, and says which is which. A click takes one over only while `selecting`.
pub(super) fn overlay(painter: &egui::Painter, frame: &AreaFrame, selecting: bool) {
    let seen = frame.drawn_ground();
    let stroke = Stroke::new(1.5, AUTOMATIC_INK);
    for found in pieces_within(frame, told_ground(frame)) {
        let Worked::Piece { laid, .. } = &found else {
            continue;
        };
        draw_piece(painter, frame, laid, stroke);
    }
    for (_, region) in named_within(frame, seen) {
        let mut border = frame.canvas.polyline(&region.border);
        border.extend(border.first().copied());
        ui::paint::dotted_line(painter, &border, stroke);
    }
    if let Some(found) = frame.pointer.and_then(|at| under(frame, at)) {
        if let Worked::Piece { laid, .. } = &found {
            draw_piece(painter, frame, laid, Stroke::new(2.5, AUTOMATIC_INK));
        }
        if let Some(at) = frame.pointer {
            let said = said(frame, &found);
            frame.labels.chip(
                at + egui::vec2(14.0, -10.0),
                if selecting {
                    format!("{said} · click to take it over")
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
    let piece = pieces_within(frame, near)
        .into_iter()
        .filter_map(|found| {
            let Worked::Piece { laid, .. } = &found else {
                return None;
            };
            let off = off_by(&frame.canvas.polyline(&laid.line), screen);
            (off <= PICK_REACH).then_some((off, found))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, found)| found);
    piece.or_else(|| {
        named_within(frame, near)
            .into_iter()
            .filter_map(|(node, region)| {
                let mut border = frame.canvas.polyline(&region.border);
                border.extend(border.first().copied());
                let off = off_by(&border, screen);
                (off <= PICK_REACH).then_some((off, node))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, node)| Worked::Named(node))
    })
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

/// The menu a click on something worked out opened: take it over, leave it out here, or open
/// the file that worked it out.
pub(super) fn show_menu(ui: &mut Ui, editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let id = menu_id(view_key);
    if !egui::Popup::is_id_open(ui.ctx(), id) {
        return;
    }
    let Some(WorkedMenu { at, worked }) = editor.views.area.view(view_key).worked_menu.clone()
    else {
        return;
    };
    let through = through_blueprint(frame, &worked);
    let can = |how: TakeOver| match how {
        TakeOver::Detach => detached(frame, &worked).is_some(),
        TakeOver::RemoveHere => removed(frame, &worked).is_some(),
    };
    let (detach, remove) = (can(TakeOver::Detach), can(TakeOver::RemoveHere));
    let file = file_of(frame, &worked);
    let mut chosen: Option<Option<TakeOver>> = None;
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
        if let Some(blueprint) = &through {
            ui.label(
                RichText::new(format!(
                    "It comes through {blueprint}: edit the blueprint in place to change it"
                ))
                .weak(),
            );
        }
        if detach && menu::entry(ui, "Detach").clicked() {
            chosen = Some(Some(TakeOver::Detach));
            ui.close();
        }
        if remove && menu::entry(ui, "Remove here").clicked() {
            chosen = Some(Some(TakeOver::RemoveHere));
            ui.close();
        }
        if let Some(file) = &file
            && menu::entry(ui, format!("Open {}", file_title(file))).clicked()
        {
            chosen = Some(None);
            ui.close();
        }
    });
    match chosen {
        Some(Some(how)) => {
            take_over(editor, frame, &worked, how);
        }
        Some(None) => {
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

/// Every piece worked out lying within `rect`: what the scene's modules laid, the props its
/// strewn patches strew, and those the ground grows.
fn pieces_within(frame: &AreaSnapshot, rect: Rect<Meters>) -> Vec<Worked> {
    let area = frame.area();
    let mut found: Vec<Worked> = (area.automatic.iter())
        .filter(|(_, laid)| laid.line.iter().any(|at| rect.contains(*at)))
        .map(|(module, laid)| Worked::Piece {
            laid: laid.clone(),
            by: WorkedBy::Module(*module as usize),
        })
        .collect();
    found.extend(
        (area.strewn_by_module_within(rect).into_iter()).map(|(module, placed)| Worked::Piece {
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
            found.push(Worked::Piece {
                laid: LaidAutomatic {
                    piece: AutomaticPiece::Stand,
                    ..LaidAutomatic::prop(grown.placed.clone())
                },
                by: WorkedBy::Ground(terrain),
            });
        }
    }
    found
}

/// The regions named from the land whose borders reach into `rect`, each by the pointer of its
/// node.
fn named_within(frame: &AreaSnapshot, rect: Rect<Meters>) -> Vec<(String, &RegionDef)> {
    let Some(folder) = named_folder(frame) else {
        return Vec::new();
    };
    let inside = format!("{folder}/children/");
    frame
        .picture
        .placed
        .iter()
        .filter(|placed| placed.chain.is_empty() && placed.origin.starts_with(&inside))
        .filter_map(|placed| match &placed.module {
            AreaModule::Region(region)
                if Rect::from_points(region.border.iter().copied()).intersects(&rect) =>
            {
                Some((placed.origin.clone(), region))
            }
            _ => None,
        })
        .collect()
}

/// The pointer of the folder the regions named from the land are drawn into.
fn named_folder(frame: &AreaSnapshot) -> Option<String> {
    frame
        .nodes()
        .iter()
        .position(|node| nodes::is_folder(node) && label_of(node) == Some(NAMED_FOLDER))
        .map(|index| format!("/{index}"))
}

/// What the menu and the pointer's label call `worked`: what it is, and what worked it out.
fn said(frame: &AreaSnapshot, worked: &Worked) -> String {
    let content = &frame.content;
    let (laid, by) = match worked {
        Worked::Named(node) => {
            let name = match frame.module(node) {
                Some(AreaModule::Region(RegionDef {
                    name: Some(name), ..
                })) => name.as_str(),
                _ => "A region",
            };
            return format!("{name} · named from the land");
        }
        Worked::Piece { laid, by } => (laid, by),
    };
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
                AreaModule::Way(way) => Some(format!("from {}", way.way.get(content).name)),
                AreaModule::Floor(floor) => Some(format!("from {}", floor.floor.get(content).name)),
                AreaModule::Wall(run) => Some(format!("from {}", run.wall.get(content).name)),
                AreaModule::Strewn(strewn) => match (placed.dressing, module.checked_sub(1)) {
                    (Some(_), Some(before)) => match &frame.picture.placed[before].module {
                        AreaModule::Building(building) => {
                            Some(format!("dressing of {}", building.style.get(content).name))
                        }
                        _ => None,
                    },
                    _ => match &strewn.strew {
                        StrewOf::File(strew) => {
                            Some(format!("strewn by {}", strew.get(content).name))
                        }
                        StrewOf::Mix(_) => Some("strewn".to_owned()),
                    },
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
    let Worked::Piece {
        by: WorkedBy::Module(module),
        ..
    } = worked
    else {
        return None;
    };
    let placed = frame.picture.placed.get(*module)?;
    Some((*module, placed.origin.clone()))
}

/// The name of the blueprint `worked` comes through, where it does: what only that blueprint
/// changes.
fn through_blueprint(frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    let (module, _) = source(frame, worked)?;
    let placed = &frame.picture.placed[module];
    let (blueprint, _) = placed.chain.first()?;
    Some(file_title(blueprint.path(&frame.content)).to_owned())
}

/// The skip that leaves `laid` out, and the node it is written in with that node's module as it
/// stands with the skip: none for something a blueprint brings, or the ground grows.
fn skipped(frame: &AreaSnapshot, worked: &Worked) -> Option<DrawnChange> {
    let Worked::Piece { laid, by } = worked else {
        return None;
    };
    let skip = Skip {
        at: laid.middle(),
        piece: laid.piece,
    };
    if let WorkedBy::Ground(_) = by {
        return Some(DrawnChange::LeaveOut(skip));
    }
    through_blueprint(frame, worked).is_none().then_some(())?;
    let (_, node) = source(frame, worked)?;
    let mut module = frame.module(&node)?.clone();
    module.skips_mut()?.push(skip);
    Some(DrawnChange::Set(node, module))
}

/// What leaving `worked` out where it stands changes: none where it can't be.
fn removed(frame: &AreaSnapshot, worked: &Worked) -> Option<Vec<DrawnChange>> {
    match worked {
        Worked::Named(node) => {
            let Some(AreaModule::Region(region)) = frame.module(node) else {
                return None;
            };
            let key = region.key.clone()?;
            Some(vec![
                DrawnChange::Remove(node.clone()),
                DrawnChange::Unname(key),
            ])
        }
        Worked::Piece { .. } => Some(vec![skipped(frame, worked)?]),
    }
}

/// What taking `worked` over as an ordinary node changes: the node it becomes beside what
/// leaves it out. None where it can't be.
fn detached(frame: &AreaSnapshot, worked: &Worked) -> Option<Vec<DrawnChange>> {
    let Worked::Piece { laid, .. } = worked else {
        let Worked::Named(node) = worked else {
            return None;
        };
        let region = frame.module(node)?.clone();
        return Some(vec![
            DrawnChange::Remove(node.clone()),
            DrawnChange::Add(region),
        ]);
    };
    let content = &frame.content;
    let module = match laid.piece {
        AutomaticPiece::Prop | AutomaticPiece::Stand => AreaModule::Prop(laid.prop.clone()?),
        AutomaticPiece::Wall => {
            let (module, _) = source(frame, worked)?;
            let AreaModule::Floor(floor) = &frame.picture.placed[module].module else {
                return None;
            };
            let edge = floor.floor.get(content).edge.as_ref()?;
            let wall = edge.wall.or_else(|| {
                edge.along.iter().find_map(|along| match along {
                    Alongside::Wall { wall } => Some(*wall),
                    Alongside::Props { .. } => None,
                })
            })?;
            AreaModule::Wall(WallRun {
                wall,
                points: laid.line.clone(),
                skips: Vec::new(),
            })
        }
        AutomaticPiece::Steps => {
            let (module, _) = source(frame, worked)?;
            let AreaModule::Way(Way { way, .. }) = &frame.picture.placed[module].module else {
                return None;
            };
            let (foot, top) = (*laid.line.first()?, *laid.line.last()?);
            AreaModule::Climb(Climb {
                climb: way.get(content).steps?,
                foot,
                top,
                from: Default::default(),
                to: Default::default(),
            })
        }
    };
    let module = rescoped(&module, &ContentScope::of(content), frame.reader.scope()).ok()?;
    Some(vec![skipped(frame, worked)?, DrawnChange::Add(module)])
}

/// The file that worked `worked` out, to open: the kind of the module, the strew a patch or a
/// dressing strews, the terrain that grows it, or the land's names.
fn file_of(frame: &AreaSnapshot, worked: &Worked) -> Option<String> {
    let content = &frame.content;
    let path = match worked {
        Worked::Named(_) => {
            let names = frame.area_id()?.get(content).names?;
            names.path(content)
        }
        Worked::Piece {
            by: WorkedBy::Ground(terrain),
            ..
        } => frame.area().terrains.get(*terrain)?.path(content),
        Worked::Piece {
            by: WorkedBy::Module(module),
            ..
        } => {
            let placed = frame.picture.placed.get(*module)?;
            match &placed.module {
                AreaModule::Way(way) => way.way.path(content),
                AreaModule::Floor(floor) => floor.floor.path(content),
                AreaModule::Wall(run) => run.wall.path(content),
                AreaModule::Strewn(Strewn {
                    strew: StrewOf::File(strew),
                    ..
                }) => strew.path(content),
                _ => return None,
            }
        }
    };
    Some(path.to_owned())
}
