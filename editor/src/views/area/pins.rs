//! The pins of a stage: where each warp of another area arrives here, the game's start, and
//! the slots characters wait in on the character select screen. None is a placed thing: a pin
//! is read from the file that says it, and dragging it writes that file.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::{Content, FolderReader, SETTINGS, SETTINGS_FILE, default_file};
use engine::core::geometry::inside_outline;
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::field;
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::area::character_select::CharacterPlace;
use engine::systems::area::{AreaDef, AreaId, AreaModule, check_place};
use ui::egui;
use ui::egui::{Color32, Pos2, Stroke as EStroke, Vec2};
use ui::glyph::{Icon, phosphor};
use ui::theme;

use super::{AreaDrag, AreaFrame, AreaSnapshot, area_select, carried, nodes, view_key, warps};
use crate::app::{Editor, PlacePick};
use crate::doc::{HeldValue, Unplaced};
use crate::forms::metres;
use crate::names::{Naming, owner_called};
use crate::project::files::content_of;
use crate::project::{ContentEdit, Project, ProjectFiles, scene_kept_in};
use crate::scene_graph;
use crate::scene_places::NOT_THERE;
use crate::usages::ContentUsages;

const INITIAL_SPAWN: &str = field!(GameSettings, start);

#[derive(Clone, Debug)]
pub struct ArrivalPin {
    pub file: String,
    pub pointer: String,
    pub at: Pos<Meters>,
    pub initial_spawn: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PinHit {
    InitialSpawn,
    Place(HeldValue),
    /// A slot of the character select screen, by its place among the area's.
    Slot(usize),
}

impl PinHit {
    /// What the pin stands for, as its tag and the panel say it.
    pub fn name(&self, editor: &Editor, names: &HashMap<String, String>) -> String {
        match self {
            PinHit::InitialSpawn => "The game's start".to_owned(),
            PinHit::Slot(slot) => format!("Slot {}", slot + 1),
            PinHit::Place(place) => {
                let project = editor.project.as_ref();
                let pointer = project.and_then(|project| place.place(project).ok());
                let arrival = ArrivalPin {
                    file: place.file().to_owned(),
                    pointer: pointer.unwrap_or_default(),
                    at: Pos::new(0.0, 0.0),
                    initial_spawn: false,
                };
                chip_label(editor, names, &arrival)
            }
        }
    }

    fn of(project: &Project, arrival: &ArrivalPin) -> PinHit {
        if arrival.initial_spawn {
            PinHit::InitialSpawn
        } else {
            PinHit::Place(HeldValue::new(project, &arrival.file, &arrival.pointer))
        }
    }

    /// Goes on from where it stands in the files as they are.
    pub(super) fn follow(&mut self, project: &Project) -> Result<(), Unplaced> {
        match self {
            PinHit::Place(place) => place.follow(project),
            PinHit::InitialSpawn | PinHit::Slot(_) => Ok(()),
        }
    }
}

/// What says where arrivals are: the files, what names what in them, and what reads them.
pub type ArrivalsIn<'a> = (&'a ProjectFiles, &'a ContentUsages, &'a FolderReader);

/// Every arrival into `area_key`: each place in the files that leads there.
pub fn arrivals(files: ArrivalsIn, area_key: &str) -> Vec<ArrivalPin> {
    arrivals_where(files, area_key, |_| true)
}

/// Where the pin being dragged on the stage of `frame` would be left.
pub(super) fn dragged_to(editor: &Editor, frame: &AreaFrame) -> Option<(PinHit, Pos<Meters>)> {
    let views = &editor.views.area.views;
    let hit = match views.get(&view_key(&frame.bundle))?.drag.as_ref()? {
        AreaDrag::Pin(place) => PinHit::Place(place.clone()),
        AreaDrag::InitialSpawn => PinHit::InitialSpawn,
        AreaDrag::Slot(slot) => PinHit::Slot(*slot),
        _ => return None,
    };
    let at = crate::views::snap(frame.drag_ground()?, carried::is_fine(frame));
    Some((hit, at))
}

/// The arrivals into `area_key` whose files are at hand, so a frame drawing them parses nothing:
/// one in a file not yet parsed shows once the background has parsed it.
fn arrivals_at_hand(editor: &Editor, area_key: &str) -> Vec<ArrivalPin> {
    let Some(project) = &editor.project else {
        return Vec::new();
    };
    let reader = project.reader();
    let files = (&project.files, &*project.usages, &*reader);
    arrivals_where(files, area_key, |file| {
        project.files.json_at_hand(&project.work, file)
    })
}

fn arrivals_where(
    (files, usages, reader): ArrivalsIn,
    area_key: &str,
    at_hand: impl Fn(&str) -> bool,
) -> Vec<ArrivalPin> {
    let default_settings = default_file(SETTINGS);
    let mut out = Vec::new();
    for usage in usages.outside_of(area_key, files) {
        let Some(parent) = usage.pointer.strip_suffix(field!(Place, area)) else {
            continue;
        };
        if !at_hand(&usage.file) {
            continue;
        }
        let json = files.json(&usage.file);
        let place = json.as_ref().and_then(|json| json.pointer(parent));
        let Some(place) = place.and_then(|place| reader.from_json::<Place>(place).ok()) else {
            continue;
        };
        let settings = usage.file == SETTINGS_FILE || usage.file == default_settings;
        out.push(ArrivalPin {
            file: usage.file.clone(),
            pointer: parent.to_owned(),
            at: place.at,
            initial_spawn: settings && parent == INITIAL_SPAWN,
        });
    }
    // The settings' default file states where a game starts only until the settings do.
    let stated = |pin: &ArrivalPin| pin.initial_spawn && pin.file == SETTINGS_FILE;
    if out.iter().any(stated) {
        out.retain(|pin| !pin.initial_spawn || pin.file == SETTINGS_FILE);
    }
    out
}

impl ArrivalPin {
    /// Whose file the arrival is in, and the object leading to it when a scene's object does.
    pub fn names(
        &self,
        editor: &Editor,
        names: &HashMap<String, String>,
    ) -> (String, Option<String>) {
        let owner = owner_called(names, &self.file);
        let spot = scene_kept_in(&self.file)
            .and_then(|bundle| nodes::bundle_of(editor, bundle))
            .and_then(|bundle| {
                let node = scene_graph::node_pointer(&self.pointer);
                nodes::module(bundle.nodes(), &node)?
                    .name()
                    .map(str::to_owned)
            });
        (owner, spot)
    }
}

/// The ground under a pointer taken as a place in an area, with whether the game accepts it.
pub(crate) struct PickedPlace {
    pub place: Place,
    /// As far as its ground is at hand.
    pub verdict: Result<(), engine::core::content::ContentProblem>,
}

impl PickedPlace {
    pub fn at(content: &Content, area: AreaId, ground: Pos<Meters>, fine: bool) -> PickedPlace {
        let at = crate::views::snap(ground, fine);
        let place = Place::ground(area, at);
        let verdict = check_place(content, place, None);
        PickedPlace { place, verdict }
    }

    pub fn color(&self) -> Color32 {
        if self.verdict.is_ok() {
            Color32::from_rgb(255, 230, 120)
        } else {
            theme::DANGER
        }
    }

    /// Takes the place once its ground is known to be one the game accepts.
    pub fn commit(self, editor: &mut Editor, content: &Content, area_key: &str) {
        let (content, area_key) = (content.clone(), area_key.to_owned());
        let PickedPlace { place, .. } = self;
        editor.run_busy(
            "Taking the place",
            move |_, off| check_place(&content, place, Some(off)),
            move |editor, verdict| match verdict {
                Ok(()) => commit_pick(editor, &area_key, place.at),
                Err(problem) => editor.warn(problem.to_string()),
            },
        );
    }
}

/// Puts the place `at` in `area_key` where the place being picked goes, and ends the pick.
fn commit_pick(editor: &mut Editor, area_key: &str, at: Pos<Meters>) {
    let Some(PlacePick { file, pointer, .. }) = editor.pick.clone() else {
        return;
    };
    let names = editor.shown_names();
    let (here, whose) = (names.called(area_key), owner_called(names.as_ref(), &file));
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Some(area) = project.reader().id_of::<AreaDef>(area_key) else {
        return;
    };
    let mut edit = ContentEdit::new(format!(
        "Place for {whose}: {here} {}, {}",
        metres(at.x),
        metres(at.y)
    ));
    if let Err(error) = edit.update_at(project, &file, &pointer, |place: &mut Option<Place>| {
        *place = Some(Place::ground(area, at));
    }) {
        editor.warn(error);
        editor.pick = None;
        return;
    }
    if editor.apply(edit) {
        editor.pick = None;
    }
}

/// Draws the pins of the stage: each arrival with where it comes from, the game's start with
/// its flag, and the slots of the character select screen by their numbers.
pub(crate) fn draw_pins(
    editor: &Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let canvas = &frame.canvas;
    let picked = editor.views.area.view(view_key).pin.clone();
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let dragged = dragged_to(editor, frame);
    for arrival in arrivals_at_hand(editor, &frame.bundle) {
        let hit = PinHit::of(project, &arrival);
        let to = dragged.as_ref().filter(|(pin, _)| *pin == hit);
        let at = canvas.to_screen(to.map_or(arrival.at, |(_, to)| *to));
        let lit = picked.as_ref() == Some(&hit);
        if arrival.initial_spawn {
            flag(painter, at, START_INK);
        } else {
            pin(painter, at, ARRIVAL_INK, lit);
        }
        if canvas.scale() >= 4.0 || lit {
            let name = hit.name(editor, &frame.names);
            (frame.labels).chip(at + Vec2::new(8.0, -10.0), name, Color32::WHITE);
        }
    }
    let mut slots = slots(frame).to_vec();
    if let Some((PinHit::Slot(slot), to)) = dragged
        && let Some(place) = slots.get_mut(slot)
    {
        place.at = to;
    }
    let over = area_select::waiting_height(editor, frame);
    let chips = slot_rects(frame, &slots, over);
    for ((slot, place), chip) in slots.iter().enumerate().zip(chips) {
        let at = canvas.to_screen(place.at);
        let lit = picked == Some(PinHit::Slot(slot));
        let way = place.facing.radians().heading();
        let tip = canvas.to_screen(place.at + way * 0.8);
        painter.line_segment([at, tip], EStroke::new(1.5, SLOT_INK));
        painter.circle_filled(at, 2.5, SLOT_INK);
        let head = frame.canvas.lifted(place.at, over);
        if chip != slot_rect(head) {
            painter.line_segment([head, chip.center_bottom()], EStroke::new(1.0, SLOT_INK));
        }
        slot_chip(painter, chip, slot + 1, lit);
    }
}

const START_INK: Color32 = Color32::from_rgb(120, 255, 160);
const ARRIVAL_INK: Color32 = Color32::from_rgb(255, 190, 90);
/// The sign of a slot a character waits in.
pub(super) const SLOT_ICON: Icon = Icon::regular(phosphor::USER);
const SLOT_INK: Color32 = Color32::from_rgb(150, 200, 255);

/// The slots characters wait in, where the area pictured is the character select screen's.
pub(crate) fn slots(frame: &AreaSnapshot) -> Arc<[CharacterPlace]> {
    let overlook = (frame.content.by_path::<AreaDef>(&frame.bundle))
        .and_then(|area| area.get(&frame.content).overlook.as_ref());
    overlook.map_or_else(|| Arc::from([]), |overlook| overlook.slots.clone().into())
}

fn chip_label(editor: &Editor, names: &HashMap<String, String>, arrival: &ArrivalPin) -> String {
    let (owner, spot) = arrival.names(editor, names);
    match spot {
        Some(spot) => format!("from {owner} · {spot}"),
        None => format!("from {owner}"),
    }
}

fn pin(painter: &egui::Painter, at: Pos2, color: Color32, lit: bool) {
    painter.circle_filled(at, 4.0, color);
    painter.circle_stroke(at, 4.0, EStroke::new(1.0, Color32::BLACK));
    if lit {
        painter.circle_stroke(at, 8.0, EStroke::new(1.5, color));
    }
}

/// The chip of each of `slots`, `over` the ground there, one that would lie on another standing over it instead.
fn slot_rects(frame: &AreaFrame, slots: &[CharacterPlace], over: Meters) -> Vec<egui::Rect> {
    let mut chips: Vec<egui::Rect> = Vec::new();
    for place in slots {
        let mut chip = slot_rect(frame.canvas.lifted(place.at, over));
        while let Some(under) = chips.iter().find(|under| under.intersects(chip)) {
            let up = under.top() - CHIPS_APART - chip.bottom();
            chip = chip.translate(Vec2::new(0.0, up));
        }
        chips.push(chip);
    }
    chips
}

const CHIPS_APART: f32 = 2.0;

/// The chip of a slot over `at`.
fn slot_rect(at: Pos2) -> egui::Rect {
    egui::Rect::from_center_size(at + Vec2::new(0.0, -16.0), Vec2::new(36.0, 20.0))
}

fn slot_chip(painter: &egui::Painter, rect: egui::Rect, number: usize, lit: bool) {
    let (fill, ink) = if lit {
        (ui::ink::INK, ui::ink::LIGHT)
    } else {
        (ui::ink::LIGHT, ui::ink::INK)
    };
    painter.rect(
        rect,
        3.0,
        fill,
        EStroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let icon = egui::Rect::from_center_size(rect.center() - Vec2::new(8.0, 0.0), Vec2::splat(13.0));
    SLOT_ICON.paint(painter, icon, ink);
    painter.text(
        rect.center() + Vec2::new(7.0, 0.0),
        egui::Align2::CENTER_CENTER,
        number.to_string(),
        egui::FontId::proportional(12.5),
        ink,
    );
}

/// A pin with a flag, for where the game starts.
fn flag(painter: &egui::Painter, at: Pos2, color: Color32) {
    let top = at + Vec2::new(0.0, -18.0);
    painter.line_segment([at, top], EStroke::new(2.0, Color32::BLACK));
    painter.add(egui::Shape::convex_polygon(
        vec![top, top + Vec2::new(11.0, 4.0), top + Vec2::new(0.0, 8.0)],
        color,
        EStroke::new(1.0, Color32::BLACK),
    ));
    painter.circle_filled(at, 3.0, color);
}

pub(crate) fn pin_at(editor: &Editor, frame: &AreaFrame, pointer: Pos2) -> Option<PinHit> {
    pins_shown(editor, frame)
        .into_iter()
        .find(|(hit, _)| hit.contains(pointer))
        .map(|(_, pin)| pin)
}

/// Every pin the canvas shows, with the rect a press picks it in.
pub(crate) fn pins_shown(editor: &Editor, frame: &AreaFrame) -> Vec<(egui::Rect, PinHit)> {
    let hit_at = |at: Pos<Meters>| {
        let at = frame.canvas.to_screen(at);
        egui::Rect::from_min_max(at + Vec2::new(-8.0, -20.0), at + Vec2::new(8.0, 2.0))
    };
    let arrivals = arrivals_at_hand(editor, &frame.bundle)
        .into_iter()
        .filter_map(|arrival| {
            let pin = PinHit::of(editor.project.as_ref()?, &arrival);
            Some((hit_at(arrival.at), pin))
        });
    let slots = slots(frame);
    let over = area_select::waiting_height(editor, frame);
    let chips = slot_rects(frame, &slots, over).into_iter().enumerate();
    let slots = chips.map(|(slot, chip)| (chip, PinHit::Slot(slot)));
    arrivals.chain(slots).collect()
}

/// The panel of the pin picked: what it stands for, and where to go from it.
pub(super) fn panel(editor: &mut Editor, ui: &mut ui::egui::Ui, view_key: &str) {
    let Some(pin) = editor.views.area.view(view_key).pin.clone() else {
        return;
    };
    let names = editor.shown_names();
    ui.label(theme::strong(pin.name(editor, &names)));
    ui.add_space(4.0);
    match pin {
        PinHit::InitialSpawn | PinHit::Slot(_) => {}
        PinHit::Place(place) => {
            let link = ui::controls::button(ui, "Go to that warp");
            let project = editor.project.as_ref();
            if let Some(press) = ui::link::pressed(&link)
                && let Some(pointer) = project.and_then(|project| place.place(project).ok())
            {
                editor.follow(press, |editor| go_to_warp(editor, place.file(), &pointer));
            }
        }
    }
}

/// Opens the scene that holds the warp whose arrival is at `pointer` of `file`, with the warp
/// selected; the page of the file where it is no scene.
fn go_to_warp(editor: &mut Editor, file: &str, pointer: &str) {
    let Some((table, key)) = content_of(file) else {
        return;
    };
    let (table, key) = (table.to_owned(), key.to_owned());
    editor.open_row(&table, &key);
    if scene_kept_in(file).is_some() {
        let node = scene_graph::node_pointer(pointer);
        editor.select_nodes(&key, vec![node]);
    }
}

/// Moves the arrival `place` to `at`, as one step. An arrival dropped inside a warp is refused, since
/// whoever arrived would be sent on at once.
pub(crate) fn move_pin(editor: &mut Editor, frame: &AreaFrame, place: &HeldValue, at: Pos<Meters>) {
    let in_a_warp = frame.doc.modules().any(|module| match module.module {
        AreaModule::Place(place) => {
            warps::is_warp(module.module, frame.reader.as_ref())
                && (place.outlines.iter()).any(|outline| inside_outline(outline, at))
        }
        _ => false,
    });
    if in_a_warp {
        editor.warn("Whoever comes in would walk straight back out");
        return;
    }
    let label = format!(
        "Move where warps lead in {} to {}, {}",
        editor.name_of(&frame.bundle),
        metres(at.x),
        metres(at.y)
    );
    let arrival = place.clone();
    let moves = move |editor: &mut Editor| set_arrival(editor, label, &arrival, at);
    match place.node() {
        Some(node) => editor.once_placed(node.clone(), move |editor, _| moves(editor)),
        None => moves(editor),
    }
}

/// Has the arrival the files hold at `arrival` be at `at`, as one step called `label`.
fn set_arrival(editor: &mut Editor, label: String, arrival: &HeldValue, at: Pos<Meters>) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Ok(pointer) = arrival.place(project) else {
        editor.warn(NOT_THERE);
        return;
    };
    let mut edit = ContentEdit::new(label);
    if let Err(error) = edit.update_at(project, arrival.file(), &pointer, |place: &mut Place| {
        place.at = at
    }) {
        editor.warn(error);
        return;
    }
    editor.apply(edit);
}

/// Moves the slot `slot` of the character select screen pictured to `at`, as one step.
pub(crate) fn move_slot(editor: &mut Editor, frame: &AreaFrame, slot: usize, at: Pos<Meters>) {
    let Some(area) = editor.read_so_far::<AreaDef>(&frame.bundle) else {
        return;
    };
    let mut moved = (*area).clone();
    let Some(place) = (moved.overlook.as_mut()).and_then(|overlook| overlook.slots.get_mut(slot))
    else {
        return;
    };
    place.at = at;
    let label = format!("Move slot {}", slot + 1);
    editor.write_area_fields(&label, &frame.bundle, Arc::new(moved));
}

pub(crate) fn set_spawn(editor: &mut Editor, area_key: &str, at: Pos<Meters>) {
    let label = format!(
        "Set the game's start to {} {}, {}",
        editor.name_of(area_key),
        metres(at.x),
        metres(at.y)
    );
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let (Ok(settings), Some(area)) = (
        project.settings(),
        project.reader().id_of::<AreaDef>(area_key),
    ) else {
        return;
    };
    let mut settings = (*settings).clone();
    settings.start = Place::ground(area, at);
    let mut edit = ContentEdit::new(label);
    if let Err(error) = edit.write_settings(project, &settings) {
        editor.warn(error);
        return;
    }
    editor.apply(edit);
}
