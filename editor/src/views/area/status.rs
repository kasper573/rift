//! The readout, one line under the stage: what is under the pointer, and the position and the
//! size of what is selected, which are typed there.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::content::Content;
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::Meters;
use engine::core::work::{OffFrame, Work, WorkKind, WorkStep, off_frame};
use engine::systems::area::{Area, AreaDef, AreaModule};
use engine::systems::region::Whereabouts;
use ui::controls::CONTROL_HEIGHT;
use ui::egui::{Align, Label, Layout, TextStyle, TextWrapMode, Ui, Vec2, WidgetText};
use ui::input::NumberField;
use ui::{menu, theme, words};

use super::{AreaFrame, AreaSnapshot, nodes, shapes};
use crate::app::Editor;
use crate::doc::HeldPlace;
use crate::forms;
use crate::names::Naming;

/// How high the readout stands under the stage.
pub const HEIGHT: f32 = CONTROL_HEIGHT + 2.0 * MARGIN;

/// How far its boxes keep from the lines over and under it.
const MARGIN: f32 = 3.0;

/// What the readout says of the stage, as the frame before found it.
#[derive(Default)]
pub struct Readout {
    /// What is under the pointer, part by part.
    pub under: Vec<String>,
    /// Where the pointer is on the ground.
    pub at: Option<String>,
    /// What a gesture left out, said until the next one.
    pub skipped: Option<String>,
}

impl Readout {
    /// The line as it reads, for what asks about it without seeing it.
    pub fn said(&self) -> String {
        in_one_line(self.under.iter().chain(&self.skipped).chain(&self.at))
    }

    fn beside_the_place(&self) -> String {
        in_one_line(self.under.iter().chain(&self.skipped))
    }
}

fn in_one_line<'a>(parts: impl Iterator<Item = &'a String>) -> String {
    parts.cloned().collect::<Vec<_>>().join(" · ")
}

/// Takes down what the readout says of where the pointer is on `frame`'s stage.
pub(super) fn tell(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let mut under = Vec::new();
    let at = frame.pointer_ground.map(place_said);
    if let Some(ground) = frame.pointer_ground {
        if frame.in_map(ground) {
            let place = (frame.content.by_path::<AreaDef>(&frame.bundle))
                .map(|area| Whereabouts::at(&frame.content, area, ground).shown(&frame.content));
            under.extend(
                place
                    .filter(|place| !place.trail.is_empty())
                    .map(|place| place.trail.join(" › ")),
            );
        }
        if frame.in_map(ground) {
            let view = editor.views.area.view(view_key);
            under.extend(view.ground_told.of(
                &editor.work,
                (frame.made, frame.canvas.area()),
                (&frame.content, &frame.names),
                ground,
            ));
        }
    }
    let readout = &mut editor.views.area.view_mut(view_key).readout;
    (readout.under, readout.at) = (under, at);
}

/// Always to the centimetre, so it is as long from one spot to the next.
fn place_said(at: Pos<Meters>) -> String {
    words::with_minus(format_args!("{:.2}, {:.2} m", at.x, at.y))
}

/// The readout: what is under the pointer on the left, and on the right where the pointer is, in
/// room of its own that holds any spot of the map, so nothing beside it moves as the pointer does.
/// Before it stands what is selected with its position and size to type, and the corners of an
/// outline or a line. What is typed takes its room first; the name of what is selected and the
/// line about the pointer share the rest.
pub(super) fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    let readout = &editor.views.area.view(view_key).readout;
    let small = |text: String| theme::muted(text).size(12.0);
    let said = small(readout.beside_the_place());
    let place = small(readout.at.clone().unwrap_or_default());
    let size = snapshot.area().size;
    let widest: String = place_said(Pos::new(-size.width, -size.height))
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    let width = |ui: &Ui, text: WidgetText| {
        text.into_galley(
            ui,
            Some(TextWrapMode::Extend),
            f32::INFINITY,
            TextStyle::Body,
        )
        .size()
        .x
    };
    ui.horizontal_centered(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(EDGE);
            let room = Vec2::new(width(ui, small(widest).into()), ui.available_height());
            ui.allocate_ui_with_layout(room, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_width(room.x);
                ui.add(Label::new(place).extend());
            });
            ui.add_space(EDGE);
            let beside = width(ui, said.clone().into()) + EDGE + ui.spacing().item_spacing.x;
            selected(editor, ui, view_key, snapshot, beside);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(EDGE);
                ui.add(Label::new(said).truncate());
            });
        });
    });
}

/// How tall the list of a shape's corners grows before it scrolls.
const CORNERS_TALLEST: f32 = 320.0;

/// How far the readout's words keep from its ends.
const EDGE: f32 = 8.0;

/// What is selected, with what of it is typed: the spot of what stands at one, the size of what
/// is a box, and the corners of an outline or a line. Its name shares the room the typed boxes
/// leave with the line about the pointer, which takes `beside`: where both don't fit the name is
/// cut short, to no less than half of that room.
fn selected(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    snapshot: &AreaSnapshot,
    beside: f32,
) {
    let picked = snapshot.picked(&snapshot.selected(editor));
    let [pointer] = &*picked.modules else {
        if picked.modules.len() > 1 {
            let across = picked.covers.map_or_else(String::new, |bounds| {
                format!(
                    " · {} × {} m",
                    forms::metres(bounds.size.width),
                    forms::metres(bounds.size.height)
                )
            });
            ui.label(theme::muted(format!("{} things{across}", picked.modules.len())).size(12.0));
        }
        return;
    };
    let Some(module) = snapshot.module(pointer) else {
        return;
    };
    let mut typed: Option<Typed> = None;
    let piece = editor.selection.piece();
    if let Some(corners) = corners_of(module, piece) {
        let lit = editor
            .views
            .area
            .view(view_key)
            .picked_point
            .map(HeldPlace::place);
        let said = format!("{} corner{}", corners.len(), words::plural(corners.len()));
        menu::button(ui, said, |ui| {
            ui.set_min_width(200.0);
            menu::list(CORNERS_TALLEST).show(ui, |ui| {
                for (nth, corner) in corners.iter().enumerate() {
                    let (mut x, mut y) = (corner.x, corner.y);
                    ui.horizontal(|ui| {
                        let name = format!("{}", nth + 1);
                        if lit == Some(nth) {
                            ui.label(theme::strong(name));
                        } else {
                            ui.label(theme::muted(name));
                        }
                        if NumberField::of(("corner", nth), [&mut x, &mut y])
                            .unit("m")
                            .width(64.0)
                            .widening()
                            .show(ui)
                        {
                            typed = Some(Typed::Corner(piece, nth, Pos::new(x, y)));
                        }
                    });
                }
            });
        });
    }
    if shapes::has_size(module)
        && let Some(bounds) = shapes::bounds(module, None)
    {
        let (mut wide, mut deep) = (bounds.size.width, bounds.size.height);
        if NumberField::of("size", [&mut wide, &mut deep])
            .unit("m")
            .width(56.0)
            .widening()
            .show(ui)
        {
            typed = Some(Typed::Size(wide, deep));
        }
        ui.label(theme::muted("size").size(12.0));
    }
    if let Some(at) = spot_of(module) {
        let (mut x, mut y) = (at.x, at.y);
        if NumberField::of("place", [&mut x, &mut y])
            .unit("m")
            .width(64.0)
            .widening()
            .show(ui)
        {
            typed = Some(Typed::Spot(Pos::new(x, y)));
        }
        ui.label(theme::muted("at").size(12.0));
    }
    let room = ui.available_width().max(0.0);
    ui.scope(|ui| {
        ui.set_max_width((room - beside).max(room / 2.0));
        ui.add(Label::new(theme::muted(snapshot.label(module)).size(12.0)).truncate());
    });
    if let Some(typed) = typed {
        let (node, shown) = (snapshot.held(pointer), snapshot.clone());
        let is_of_a_part = matches!(typed, Typed::Corner(..));
        let sets = move |editor: &mut Editor, node: String| {
            nodes::change_scene(editor, &shown.bundle, |scene| {
                let module = scene.module_mut(&node)?;
                typed.set(module)?;
                Some(format!("{} typed", shown.label(module)))
            });
        };
        if is_of_a_part {
            editor.once_placed_as_it_was(node, sets);
        } else {
            editor.once_placed(node, sets);
        }
    }
}

/// What was typed of the module selected alone.
enum Typed {
    /// Where a corner of its outline, of the piece where it has several, or a point of its line is.
    Corner(Option<usize>, usize, Pos<Meters>),
    Size(f64, f64),
    Spot(Pos<Meters>),
}

impl Typed {
    /// Has `module` be as typed: none where it lacks what was typed of it.
    fn set(self, module: &mut AreaModule) -> Option<()> {
        match self {
            Typed::Corner(piece, nth, at) => *corners_mut(module, piece)?.get_mut(nth)? = at,
            Typed::Size(wide, deep) => shapes::resize(module, wide, deep),
            Typed::Spot(to) => {
                let at = spot_of(module)?;
                module.shift(to.x - at.x, to.y - at.y);
            }
        }
        Some(())
    }
}

/// Where `module` stands, when it stands at one spot.
fn spot_of(module: &AreaModule) -> Option<Pos<Meters>> {
    match module {
        AreaModule::Thing(thing) => Some(thing.at),
        AreaModule::Group(copy) => Some(copy.at),
        AreaModule::Life(life) => life.at,
        AreaModule::Building(building) => Some(building.at),
        _ => None,
    }
}

/// The corners of the outline `module` is drawn as, of the piece `piece` where it has several, or
/// the points of its line.
fn corners_of(module: &AreaModule, piece: Option<usize>) -> Option<&Vec<Pos<Meters>>> {
    match module {
        AreaModule::Floor(floor) => Some(&floor.outline),
        AreaModule::Life(life) if !life.outline.is_empty() => Some(&life.outline),
        AreaModule::Place(place) => place.outlines.get(piece.unwrap_or_default()),
        AreaModule::Wall(run) => Some(&run.points),
        AreaModule::Way(way) => Some(&way.points),
        _ => None,
    }
}

fn corners_mut(module: &mut AreaModule, piece: Option<usize>) -> Option<&mut Vec<Pos<Meters>>> {
    match module {
        AreaModule::Floor(floor) => Some(&mut floor.outline),
        AreaModule::Life(life) if !life.outline.is_empty() => Some(&mut life.outline),
        AreaModule::Place(place) => place.outlines.get_mut(piece.unwrap_or_default()),
        AreaModule::Wall(run) => Some(&mut run.points),
        AreaModule::Way(way) => Some(&mut way.points),
        _ => None,
    }
}

/// What the readout tells of the ground under the pointer, asked beside the frames: the first
/// ask about a stretch of ground works out where bodies walk on it and reads its ground from the
/// files, which no frame waits for. The bar tells what was last answered until the next answer
/// comes.
#[derive(Default)]
pub struct GroundTold {
    answered: Arc<Mutex<Option<(GroundAsked, String)>>>,
    asking: Arc<AtomicBool>,
}

/// A point of the ground of the snapshot made as `made`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct GroundAsked {
    made: u64,
    at: (u64, u64),
}

impl GroundTold {
    fn of(
        &self,
        work: &Work,
        (made, area): (u64, &Arc<Area>),
        (content, names): (&Content, &Arc<HashMap<String, String>>),
        ground: Pos<Meters>,
    ) -> Option<String> {
        let asked = GroundAsked {
            made,
            at: (ground.x.to_bits(), ground.y.to_bits()),
        };
        let answered = self
            .answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let answers = answered.as_ref().is_some_and(|(of, _)| *of == asked);
        if !answers && !self.asking.swap(true, Ordering::AcqRel) {
            let (area, content, names) = (area.clone(), content.clone(), names.clone());
            let (answer, asking) = (self.answered.clone(), self.asking.clone());
            work.spawn(
                &TELLING,
                off_frame(move |off| {
                    let told = told_of(&area, &content, &names, ground, off);
                    *answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((asked, told));
                    asking.store(false, Ordering::Release);
                }),
            )
            .detach();
        }
        answered.map(|(_, told)| told)
    }
}

static TELLING: WorkKind =
    WorkKind::new("Telling the ground under the pointer", WorkStep::Refining);

/// What stands at `ground`: whether it can be walked or why not, its terrain, its height, what
/// a step sounds of, and the liquid that lies there.
fn told_of(
    area: &Area,
    content: &Content,
    names: &HashMap<String, String>,
    ground: Pos<Meters>,
    off: &OffFrame,
) -> String {
    let round = area.bodies.radius.0;
    let steep = area
        .whole(off)
        .too_steep(Rect::new(ground, Size::zero()).inflate(round, round));
    let steepest = steep.iter().map(|(_, slope)| slope.0).reduce(f32::max);
    let lying = area.whole(off).lying_at(ground);
    let mut what = if area.whole(off).walk().walkable(ground) {
        "walkable".to_owned()
    } else if let Some(slope) = steepest {
        format!("too steep to walk ({slope:.0}°)")
    } else if lying.is_some() {
        "not walked: under liquid".to_owned()
    } else {
        "not walked: something stands here".to_owned()
    };
    let index = usize::from(area.whole(off).laid().at(ground)).min(area.terrains.len() - 1);
    what.push_str(&format!(
        " · {}",
        names.called(area.terrains[index].path(content))
    ));
    let height = area.heights.whole(off).height_at(ground).0;
    if height.abs() >= 0.05 {
        let height = ui::words::with_minus(format_args!("{height:+.1}"));
        what.push_str(&format!(" · {height} m"));
    }
    if let Some(surface) = area.whole(off).footstep_at(ground) {
        what.push_str(&format!(" · {}", names.called(surface.path(content))));
    }
    if let Some(lying) = lying {
        what.push_str(&format!(
            " · {}, {:.1} m deep",
            names.called(lying.liquid.path(content)),
            lying.depth.0
        ));
    }
    what
}
