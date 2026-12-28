//! The hand on the stage: how the pointer and the keys drive selecting and drawing, the camera,
//! and what each draws over the picture while it works.

use std::sync::Arc;

use engine::core::ground::LaysGroundwork;
use engine::core::jobs::Handoff;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, MeterSize, Meters, Storey};
use engine::systems::area::{AreaModule, AreaModuleKind, FogBank, LaidModule};
use engine::systems::liquid::LiquidId;
use ui::egui;
use ui::egui::{Color32, Stroke as EStroke, Ui, Vec2};
use ui::words;

use super::brush::{Asked, HeldStroke, PlayedOn, SculptMode, StrokeKind};
use super::camera::{self, OrbitCamera};
use super::draw::{self, CardInHand, Gesture, Refused};
use super::kinds::{Armed, Kind, Shelf};
use super::liquid::Flood;
use super::menu::{context_menu_at, show_menu};
use super::select::{
    copy_selection, delete_selection, duplicate_selection, move_selection, select_input,
    selected_nodes, snapped_delta,
};
use super::viewport::Ghost;
use super::{AreaDrag, AreaFrame, AreaSnapshot, GoingStep, lay, nodes, pins, shapes};
use crate::app::{Editor, PlacePick};
use crate::clipboard::Clipboard;
use crate::keymap::EditorKey;
use crate::names::owner_called;
use crate::picker::Dragged;
use crate::project::history::StepVersion;

/// Metres a second the arrow keys pan at, scaled by how far the camera stands back.
const PAN_PER_SECOND: f32 = 0.6;

/// How far one press of the turn key turns what is laid next, or what is selected.
const TURN_STEP: Degrees = Degrees(15.0);

pub fn input(
    editor: &mut Editor,
    ui: &mut Ui,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    act(editor, ui, painter, view_key, frame);
    if !ui.input(|input| input.pointer.primary_down()) {
        editor.views.area.view_mut(view_key).end_stroke();
    }
}

fn act(
    editor: &mut Editor,
    ui: &mut Ui,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let response = frame.response;
    let modifiers = ui.input(|i| i.modifiers);
    if navigate(editor, ui, view_key, frame) {
        return;
    }
    if let Some(pick) = editor.pick.clone() {
        pick_place(
            editor,
            painter,
            frame,
            &pick,
            EditorKey::Unsnapped.held_among(modifiers),
        );
        return;
    }
    if editor.views.area.view(view_key).picks_back_to {
        pick_back_to(
            editor,
            painter,
            view_key,
            frame,
            EditorKey::Unsnapped.held_among(modifiers),
        );
        return;
    }
    if let Some(ground) = frame.pointer_ground {
        let card = response
            .dnd_release_payload::<Armed>()
            .map(|card| (*card).clone());
        let file = || match response
            .dnd_release_payload::<Dragged>()
            .map(|dragged| (*dragged).clone())
        {
            Some(Dragged::Row { table, key }) if Shelf::holds(&table) => Some(Armed::File(key)),
            _ => None,
        };
        if let Some(card) = card.or_else(file) {
            drop_card(editor, view_key, frame, card, ground);
            return;
        }
    }
    if response.secondary_clicked() && !editor.views.area.view(view_key).paints() {
        context_menu_at(editor, view_key, frame);
    }
    if editor.views.area.view(view_key).draws() {
        draw::input(editor, ui, view_key, frame);
    } else {
        editor.views.area.view_mut(view_key).liquid.cancel();
        select_input(editor, ui, view_key, frame, modifiers);
    }
    show_menu(ui, editor, view_key, frame);
}

/// A card dragged from the catalogue, or a file from a list, and let go of over the stage: what
/// a click of it lays there, and the card is put down again. A card that works by strokes is
/// picked up instead, and so is one whose thing is still on its way.
fn drop_card(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    card: Armed,
    ground: Pos<Meters>,
) {
    let kind = match CardInHand::of(editor, &card, frame) {
        CardInHand::Lays(kind) if !kind.strokes() => kind,
        CardInHand::Lays(_) | CardInHand::OnItsWay => {
            super::catalogue::arm(editor, view_key, card);
            return;
        }
        CardInHand::Gone => {
            editor.warn(format!(
                "{} doesn't load, so nothing of it is laid",
                card.name(&frame.names)
            ));
            return;
        }
    };
    let held = editor.views.area.view(view_key).drawing.armed().cloned();
    super::catalogue::arm(editor, view_key, card.clone());
    let storey = editor.views.area.view(view_key).storey();
    let mut gesture = Gesture::click(kind.click(), crate::views::snap(ground, false)).on(storey);
    gesture.across = frame.canvas.across();
    draw::lay(editor, view_key, frame, &card, &kind, &gesture);
    let view = editor.views.area.view_mut(view_key);
    match held {
        Some(held) => view.drawing.arm(held),
        None => view.select_mode(),
    }
}

pub(crate) fn navigate(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    frame: &AreaFrame,
) -> bool {
    let farthest = OrbitCamera::framing_distance(frame.canvas.area().size.bounds());
    let view = editor.views.area.view_mut(view_key);
    camera::navigate(
        ui,
        frame.response,
        &mut view.camera,
        frame.canvas.screen.height(),
        farthest,
    )
}

/// The shore the liquid in hand would reach from under the pointer, spread a little farther every
/// frame: begun again where the pointer comes to ground the flood shown doesn't cover, or where
/// a body laid there would stand at another level.
pub(super) fn flood_ghost(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    frame: &AreaFrame,
    liquid: LiquidId,
) {
    let work = editor.work.clone();
    let revision = editor
        .project
        .as_ref()
        .map(|project| project.files.revision());
    let view = editor.views.area.view_mut(view_key);
    let over = Kind::Liquid(liquid)
        .amount(&frame.content, &frame.reader)
        .map_or(1.0, |amount| amount.at(view.drawing.set.notches));
    let ghost = &mut view.liquid;
    let nodes::SceneBundle::Area(area) = frame.doc.bundle().clone() else {
        ghost.cancel();
        return;
    };
    if frame.behind {
        return;
    }
    if ghost.flood_on != revision {
        ghost.flood = None;
    }
    let Some(at) = frame.pointer_ground else {
        ghost.cancel();
        return;
    };
    let held = ui.input(draw::Held::of);
    let at = crate::views::snap(at, held.unsnapped);
    if held.take_away {
        ghost.dried = Some(at);
    }
    if ghost.dried == Some(at) {
        ghost.cancel();
        return;
    }
    ghost.dried = None;
    let Some(hollow) = ghost.hollow(&work, frame.made, &frame.area().heights, at) else {
        ui.ctx().request_repaint();
        return;
    };
    let level = lay::body_level(&hollow, over);
    if hollow.within(level).is_none() {
        ghost.flood = None;
        return;
    }
    let shown = ghost
        .flood
        .as_ref()
        .is_some_and(|flood| flood.liquid == liquid && flood.level == level && flood.floods(at));
    if !shown {
        ghost.flood = PlayedOn::of(frame)
            .and_then(|on| Flood::begin(&work, &area, Arc::new(on), at, liquid, level));
        ghost.flood_on = revision;
    }
    if let Some(flood) = &mut ghost.flood
        && !flood.spread()
    {
        ui.ctx().request_repaint();
    }
}

/// What the flood of the liquid `name` in hand would lay, as far as it has spread: how deep it
/// stands at its deepest.
pub(super) fn flood_said(name: &str, flood: &Flood) -> String {
    format!(
        "{name}, {} m at its deepest{}",
        crate::forms::metres(flood.deepest.0),
        if flood.is_whole() {
            ""
        } else {
            " · spreading"
        }
    )
}

/// A stroke of the card that shapes the ground or of a terrain: begun where the button goes
/// down on the ground, applied every frame that button is held, whatever other is pressed
/// meanwhile, and written as one step when it comes up. A stroke begun while the bundle is read
/// again after an edit, or while the stroke before it is laid, is held as the brush goes and laid
/// on the bundle as it stands once it can be.
pub(super) fn brush_input(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
) {
    let response = frame.response;
    let nodes::SceneBundle::Area(_) = frame.doc.bundle() else {
        if response.clicked() || response.drag_started() {
            editor.warn("A saved group has no ground to shape or paint; do it in an area");
        }
        return;
    };
    let take_away = ui.input(|i| EditorKey::ToggleSelection.held(i));
    let seconds = ui.input(|i| i.stable_dt).min(0.1);
    let view = editor.views.area.view_mut(view_key);
    let Some(what) = stroke_kind(kind, take_away, view.shape, view.paint_mask) else {
        return;
    };
    if ui.input(|i| i.pointer.primary_down())
        && (response.is_pointer_button_down_on() || view.paints())
    {
        // A frame is drawn only when something changes, and a brush held still changes nothing
        // but the ground under it.
        ui.ctx().request_repaint();
    }
    let painted = view.paints();
    if painted && !ui.input(|i| i.pointer.primary_released()) {
        if let Some(ground) = frame.drag_ground() {
            view.dab(ground, seconds);
        }
        return;
    }
    view.end_stroke();
    let clicked = response.clicked() && !painted;
    if (clicked || response.drag_started_by(egui::PointerButton::Primary))
        && let Some(ground) = frame.press_ground(ui)
    {
        if let (StrokeKind::Sculpt(_), Some(holder)) = (what, ground_held(frame, ground)) {
            editor.warn(holder);
            return;
        }
        let view = editor.views.area.view_mut(view_key);
        let mut held = HeldStroke::new(what);
        held.dab(&view.brush, ground, seconds.max(1.0 / 60.0));
        if clicked {
            held.end();
        }
        view.held_strokes.push_back(held);
        if let Some(armed) = view.drawing.armed().cloned() {
            super::catalogue::used(editor, armed);
        }
    }
}

/// Goes on laying the strokes begun, in order: the first held once the bundle stands as the
/// stroke before it left it, and each written as one step once it is whole. One under which the
/// files' ground changes is laid anew on what they hold now, so it writes over nothing but what it
/// painted.
pub(super) fn lay_strokes(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) {
    let work = editor.work.clone();
    let nodes::SceneBundle::Area(area) = frame.doc.bundle().clone() else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    if view.stroke.is_none()
        && !frame.behind
        && !view.held_strokes.is_empty()
        && let Some(on) = PlayedOn::of(frame)
        && let Some(held) = view.held_strokes.pop_front()
    {
        let files = editor.project.as_ref().map(|project| project.files.step());
        let last = (view.written.as_ref())
            .filter(|written| written.is_all && Some(written.step) == files)
            .filter(|written| written.terrain.is_named_as_in(&frame.content))
            .map(|written| written.terrain.ground.clone());
        let Some(stroke) = held.begin(&work, &area, Arc::new(on), last) else {
            has_no_room(editor, frame);
            return;
        };
        // Begun before the game is brought to the files, it begins on the ground of older ones.
        if let Some(project) = editor.project.as_ref()
            && project.holds(&frame.bundle)
        {
            let held = project.files_held(&frame.bundle);
            (view.grounds).keep(held, stroke.terrain(), stroke.kept_bytes());
        }
        view.stroke = Some(stroke);
    }
    let Some(stroke) = &mut view.stroke else {
        return;
    };
    let is_on_files = !frame.behind && stroke.stands_on(&area);
    if !frame.behind
        && !is_on_files
        && let Some(on) = PlayedOn::of(frame)
        && !stroke.begin_again(&area, Arc::new(on))
    {
        view.stroke = None;
        has_no_room(editor, frame);
        return;
    }
    if stroke.lay()
        && is_on_files
        && stroke.is_whole()
        // What the editor waits on may still change what the stroke is written into.
        && !editor.busy.is_busy()
        && let Some(stroke) = view.stroke.take()
    {
        if let Some(Refused(why)) = stroke.refused().cloned() {
            editor.warn(why);
            return;
        }
        let (asked, before) = (stroke.asked, last_step(editor));
        super::brush::commit(editor, &frame.bundle, stroke);
        has_written(editor, asked, before);
    }
}

/// Tells that the area of `frame` can name no terrain or liquid more, so a stroke that lays one is
/// dropped.
fn has_no_room(editor: &mut Editor, frame: &AreaSnapshot) {
    editor.warn(format!(
        "{} already names every terrain or liquid it can; lay one it has",
        frame.called(&frame.bundle)
    ));
}

/// Goes on laying what was begun in the views this frame didn't draw. The button that painted there
/// is no longer theirs, so what it painted is whole, and what it only held is let go of.
pub(super) fn lay_out_of_sight(editor: &mut Editor) {
    let mut begun = Vec::new();
    for view in editor.views.area.views.values_mut() {
        if !view.asked {
            view.end_stroke();
            view.drag = None;
            view.drawing.drop_gesture();
        }
        if view.paints() || view.laying() {
            begun.push((view.bundle.clone(), view.asked));
        }
    }
    for (bundle, is_in_sight) in begun {
        let view_key = super::view_key(&bundle);
        if is_unreadable(editor, &bundle) {
            editor.views.area.view_mut(&view_key).drop_laying();
            let name = editor.name_of(&bundle);
            editor.warn(format!(
                "What was just laid on {name} is lost: its files don't read any more"
            ));
        } else if !is_in_sight && let Some(frame) = AreaSnapshot::for_view(editor, &view_key) {
            lay_strokes(editor, &view_key, &frame);
            draw::lay_waiting(editor, &view_key, &frame);
            super::ground_beside(editor, &view_key, &frame);
        }
    }
    take_back_laid(editor);
}

/// Whether the area or saved group at `bundle` is gone or no longer reads.
fn is_unreadable(editor: &Editor, bundle: &str) -> bool {
    let project = editor.project.as_ref();
    project.is_some_and(|project| nodes::read_yet(project, bundle))
        && nodes::bundle_of(editor, bundle).is_none()
}

/// The last step that stands.
pub(super) fn last_step(editor: &Editor) -> Option<StepVersion> {
    let history = &editor.project.as_ref()?.history;
    Some(history.steps()[..history.applied()].last()?.version)
}

/// Keeps the step made since `before` was the last, which `asked` made, to be taken back where that is.
pub(super) fn has_written(editor: &mut Editor, asked: Asked, before: Option<StepVersion>) {
    let made = last_step(editor).filter(|last| asked.goes && Some(*last) != before);
    if let Some(step) = made {
        editor.views.area.going.push(GoingStep { asked, step });
    }
}

/// Takes back the steps that were to go as they were laid. While all that is still being laid is to go as
/// well they wait for it, so they go together and can be made again together.
pub(super) fn take_back_laid(editor: &mut Editor) {
    let areas = &mut editor.views.area;
    if areas.lays_only_what_goes() {
        return;
    }
    let going = std::mem::take(&mut areas.going);
    let further = std::mem::take(&mut areas.further_back);
    for step in going.iter().rev() {
        if last_step(editor) != Some(step.step) {
            editor.warn("What was done since stands on what was to be taken back");
            return;
        }
        editor.take_back_step();
    }
    for _ in 0..further {
        editor.take_back_step();
    }
}

/// What a stroke of `kind` lays: the card that shapes does what `shape` says, and with Ctrl it
/// lowers whichever that is; a terrain paints, and with Ctrl takes paint off.
fn stroke_kind(
    kind: &Kind,
    take_away: bool,
    shape: SculptMode,
    mask: super::brush::PaintMask,
) -> Option<StrokeKind> {
    Some(match *kind {
        Kind::Terrain(_) if take_away => StrokeKind::Unpaint { mask },
        Kind::Terrain(terrain) => StrokeKind::Paint { terrain, mask },
        Kind::Shape if take_away => StrokeKind::Sculpt(SculptMode::Lower),
        Kind::Shape => StrokeKind::Sculpt(shape),
        _ => return None,
    })
}

/// A place being picked for a file's field: the ground under the pointer, shown as the game would
/// take it, and taken by a click.
fn pick_place(
    editor: &mut Editor,
    painter: &egui::Painter,
    frame: &AreaFrame,
    pick: &PlacePick,
    fine: bool,
) {
    let Some(area_id) = frame.area_id() else {
        return;
    };
    let Some(ground) = frame.pointer_ground else {
        return;
    };
    let picked = pins::PickedPlace::at(&frame.content, area_id, ground, fine);
    let (at, color) = (picked.place.at, picked.color());
    painter.circle_stroke(frame.canvas.to_screen(at), 6.0, EStroke::new(2.0, color));
    let what = match &picked.verdict {
        Ok(()) => "click to pick".to_owned(),
        Err(problem) => problem.expected.clone(),
    };
    frame.labels.chip(
        frame.canvas.to_screen(at) + Vec2::new(10.0, -6.0),
        format!(
            "{}, {} · {what}",
            crate::forms::metres(at.x),
            crate::forms::metres(at.y)
        ),
        color,
    );
    editor.foot.left.push(format!(
        "picking a place for {} · {} cancels",
        owner_called(frame.names.as_ref(), &pick.file),
        EditorKey::Cancel.name()
    ));
    if frame.response.clicked() {
        picked.commit(editor, &frame.content, &frame.bundle);
    }
}

/// Where leaving a private copy comes back to, picked for the warp's card in hand: the ground
/// under the pointer, taken by a click.
fn pick_back_to(
    editor: &mut Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
    fine: bool,
) {
    let Some(ground) = frame.pointer_ground else {
        return;
    };
    let at = crate::views::snap(ground, fine);
    let ink = Color32::from_rgb(255, 230, 120);
    let on_screen = frame.canvas.to_screen(at);
    painter.circle_stroke(on_screen, 6.0, EStroke::new(2.0, ink));
    (frame.labels).chip(
        on_screen + Vec2::new(10.0, -6.0),
        "Back to here".to_owned(),
        ink,
    );
    if frame.response.clicked() {
        let view = editor.views.area.view_mut(view_key);
        view.drawing.set.warp.back_to = Some(at);
        view.picks_back_to = false;
    }
}

pub fn overlay(editor: &mut Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let canvas = &frame.canvas;
    let view = editor.views.area.view(view_key);
    let accent = Color32::from_rgb(255, 230, 120);
    match view.drag.as_ref() {
        Some(AreaDrag::Box { from }) => {
            if let Some(ground) = frame.drag_ground() {
                painter.add(egui::Shape::closed_line(
                    canvas.outline(Rect::from_points([*from, ground])),
                    EStroke::new(1.0, accent),
                ));
            }
        }
        Some(AreaDrag::Move { from, moved: true }) => {
            if let Some(ground) = frame.drag_ground() {
                let alt = painter.ctx().input(|i| EditorKey::Unsnapped.held(i));
                let (dx, dy) = snapped_delta(*from, ground, alt);
                for node in &*selected_nodes(editor, frame) {
                    if let Some(bounds) = frame.module_bounds(node) {
                        let moved = bounds.translate(Offset::new(dx, dy));
                        painter.add(egui::Shape::closed_line(
                            canvas.outline(moved),
                            EStroke::new(1.5, accent),
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    if !view.draws() {
        super::handles::overlay(editor, painter, view_key, frame);
    }
    fog_overlay(editor, painter, frame);
    draw::overlay(editor, painter, view_key, frame);
}

/// A fog bank selected alone, shown where its numbers apply: its sight as a ring on the ground
/// round the pointer, and its level top as the outline of each bank lifted to it.
fn fog_overlay(editor: &Editor, painter: &egui::Painter, frame: &AreaFrame) {
    let selected = selected_nodes(editor, frame);
    let [node] = &*selected else {
        return;
    };
    let area = frame.area();
    let lying: Vec<&FogBank> = (frame.placed_by(node))
        .filter_map(|placed| match &placed.module {
            LaidModule::Fog(bank) => Some(bank),
            _ => None,
        })
        .collect();
    let [first, ..] = lying.as_slice() else {
        return;
    };
    let canvas = &frame.canvas;
    let ink = super::overlays::module_color(AreaModuleKind::Place);
    for bank in &lying {
        let laid = area.fogs().find(|laid| laid.bank == **bank);
        let lie = laid.and_then(|laid| laid.lie((&editor.work, Handoff::AsDone)));
        let Some(lie) = lie else {
            painter.ctx().request_repaint();
            continue;
        };
        let top = lie.floor + bank.depth;
        for (index, ring) in bank.over.rings().iter().enumerate() {
            let corners: Vec<egui::Pos2> = (ring.iter().chain(ring.first()))
                .map(|&corner| canvas.point(canvas.world_point(corner, top)))
                .collect();
            ui::paint::dashed_line(painter, &corners, EStroke::new(1.0, ink), 6.0, 4.0);
            if index == 0 {
                let said = format!("top {} m", crate::forms::metres(top.0));
                frame.labels.chip(corners[0], said, ink);
            }
        }
    }
    if let Some(pointer) = frame.pointer_ground {
        painter.add(egui::Shape::closed_line(
            canvas.circle(pointer, first.sight.0),
            EStroke::new(1.5, ink),
        ));
        frame.labels.chip(
            canvas.to_screen(pointer) + Vec2::new(12.0, 10.0),
            format!("sight {} m", crate::forms::metres(first.sight.0)),
            ink,
        );
    }
}

/// What the ring of a card that works by strokes says a stroke does, with Ctrl held when
/// `take_away`, and the colour it is drawn in: none for a card that works otherwise.
pub(super) fn ring_said(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
    take_away: bool,
) -> Option<(Color32, String)> {
    let view = editor.views.area.view(view_key);
    let across = crate::forms::metres(view.brush.radius.0 * 2.0);
    let at = frame.at();
    Some(match *kind {
        Kind::Terrain(terrain) => {
            let def = draw::loaded(&frame.content, &frame.reader, terrain)?;
            let [r, g, b, _] = <[u8; 4]>::from(def.color);
            let name = kind.name(&frame.reader, &frame.names);
            let says = if take_away {
                format!("takes the paint off, back to the area's own ground, {across} m across")
            } else {
                format!("{name}, {across} m across")
            };
            (Color32::from_rgb(r, g, b), says)
        }
        Kind::Shape if let Some(holder) = at.and_then(|at| ground_held(frame, at)) => {
            (ui::theme::DANGER, holder)
        }
        Kind::Shape => {
            let lowers = take_away || view.shape == SculptMode::Lower;
            let does = match view.shape {
                _ if lowers => "Lowers",
                SculptMode::Raise => "Raises",
                SculptMode::Level => "Levels to where the stroke begins",
                SculptMode::Smooth => "Smooths",
                SculptMode::Lower => "Lowers",
            };
            let stops = (view.brush.stops_at)
                .filter(|_| view.shape == SculptMode::Raise || lowers)
                .map_or_else(String::new, |stop| {
                    format!(" to {} m", crate::forms::metres(stop.0))
                });
            let wet =
                if lowers && at.is_some_and(|at| frame.area().at_hand().lying_at(at).is_some()) {
                    " · the water stays where it is"
                } else {
                    ""
                };
            (kind.ink(), format!("{does}{stops}, {across} m across{wet}"))
        }
        _ => return None,
    })
}

/// The brush as a ring on the ground under the pointer, a fainter ring where its strength
/// starts to fall off, and a label that says what a stroke does.
pub(super) fn brush_overlay(
    editor: &Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
) {
    let view = editor.views.area.view(view_key);
    let Some(ground) = frame.at() else {
        return;
    };
    let canvas = &frame.canvas;
    let take_away = painter.ctx().input(|i| EditorKey::ToggleSelection.held(i));
    let Some((color, what)) = ring_said(editor, view_key, frame, kind, take_away) else {
        return;
    };
    painter.add(egui::Shape::closed_line(
        canvas.circle(ground, view.brush.radius.0),
        EStroke::new(2.0, color),
    ));
    if view.brush.soft_edge {
        painter.add(egui::Shape::closed_line(
            canvas.circle(ground, view.brush.radius.0 / 2.0),
            EStroke::new(1.0, ui::ink::wash(color, 0.5)),
        ));
    }
    frame.labels.chip(
        canvas.to_screen(ground) + Vec2::new(12.0, -8.0),
        what,
        color,
    );
}

/// The first prop the card in hand would stand under the pointer, for the viewport to show
/// where it would land.
pub(super) fn ghost(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<Ghost> {
    let mut placed = (draw::ghost_props(editor, view_key, frame).into_iter()).next()?;
    let area = frame.area();
    let storey = editor.views.area.view(view_key).storey();
    if !storey.is_ground() {
        let floor = area.at_hand().height_at(placed.at, storey);
        placed.rise.0 += floor.0 - area.heights.at_hand().height_at(placed.at).0;
    }
    Some(Ghost {
        prop: placed.prop,
        place: (area.snap_surfaces().for_props_of(&frame.content))
            .stand((area.heights.at_hand(), area.liquid.at_hand()), &placed),
    })
}

/// The keys of the stage, while it has them.
pub fn keys(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let input = ui.input(|i| i.clone());
    let pressed = |key: EditorKey| key.pressed(&input);
    if editor.pick.is_some() {
        if pressed(EditorKey::Cancel) {
            editor.pick = None;
        }
        return;
    }
    if super::area_size::cut_keys(editor, &input, view_key) {
        return;
    }
    super::catalogue::keys(editor, &input, view_key);
    let more = pressed(EditorKey::More);
    if more || pressed(EditorKey::Less) {
        amount(editor, view_key, frame, more);
    }
    let up = pressed(EditorKey::StoreyUp);
    if up || pressed(EditorKey::StoreyDown) {
        storey(editor, view_key, frame, up);
    }
    if pressed(EditorKey::ArmUnderPointer) {
        arm_under_pointer(editor, view_key, frame);
    }
    if pressed(EditorKey::FrameSelection) {
        frame_selection(editor, view_key, frame);
    }
    let clockwise = pressed(EditorKey::TurnClockwise);
    if clockwise || pressed(EditorKey::TurnCounter) {
        turn(editor, view_key, frame, clockwise);
    }
    if pressed(EditorKey::Cancel) {
        let view = editor.views.area.view_mut(view_key);
        if view.cancel_gesture() || view.copy_part.take().is_some() {
            return;
        }
        if view.draws() {
            view.select_mode();
        } else if view.catalogue.browse_all {
            view.catalogue.browse_all = false;
        } else if !editor.selection.parts.is_empty() {
            editor.unselect_parts();
        } else {
            view.leave();
        }
        return;
    }
    let pastes = pressed(EditorKey::Paste)
        || ui.input(|i| {
            i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
        });
    if pastes {
        super::select::pick_up_copied(editor, view_key);
        return;
    }
    if editor.views.area.view(view_key).draws() {
        pan_keys(editor, view_key, &input);
        return;
    }
    if pressed(EditorKey::Confirm)
        && let [node] = &*selected_nodes(editor, frame)
    {
        super::select::open(editor, view_key, frame, node, None);
    }
    if pressed(EditorKey::Delete) {
        delete(editor, view_key, frame, |editor, view_key, frame| {
            let slot = super::area_select::open_slot_of(editor, &frame.bundle);
            super::handles::remove_point(editor, view_key, frame)
                || super::automatic::delete(editor, view_key, frame)
                || super::taken_out::picked(editor, view_key, frame)
                || super::copy_card::leave_picked_out(editor, view_key, frame)
                || super::handles::remove_piece(editor, frame)
                || slot.is_some_and(|slot| {
                    let is_alone = editor.selection.parts.is_empty();
                    if is_alone {
                        super::area_select::remove_slot(editor, &frame.bundle, slot);
                    }
                    is_alone
                })
        });
    }
    if pressed(EditorKey::NextHandle) {
        super::handles::step(editor, view_key, frame, !input.modifiers.shift);
    }
    let event = |wanted: fn(&egui::Event) -> bool| ui.input(|i| i.events.iter().any(wanted));
    let cut = pressed(EditorKey::Cut) || event(|event| matches!(event, egui::Event::Cut));
    if cut || pressed(EditorKey::Copy) || event(|event| matches!(event, egui::Event::Copy)) {
        copy_selection(editor, frame);
        let ctx = ui.ctx().clone();
        frame.once_told(editor, move |editor, _| {
            if let Some(clip) = editor.clipboard.as_ref().and_then(Clipboard::scene) {
                ctx.copy_text(clip.nodes.text());
            }
        });
        if cut {
            delete_selection(editor, frame);
        }
    }
    if pressed(EditorKey::Duplicate) {
        duplicate_selection(editor, frame);
    }
    if pressed(EditorKey::SelectAll) {
        super::select::select_all(editor, view_key, frame);
    }
    if pressed(EditorKey::Group) && !editor.selection.parts.is_empty() {
        super::panel::group_selected(editor, view_key, frame);
    }
    if editor.selection.parts.is_empty() {
        pan_keys(editor, view_key, &input);
    } else if let Some([x, y]) = EditorKey::Move.arrow(&input) {
        move_selection(editor, frame, f64::from(x) * 0.5, f64::from(y) * 0.5);
    }
    if pressed(EditorKey::ContextMenu) {
        let at = frame.pointer.unwrap_or(frame.canvas.screen.center());
        let ground = frame
            .pointer_ground
            .unwrap_or(editor.views.area.view(view_key).camera.target);
        let view = editor.views.area.view_mut(view_key);
        super::menu::open_menu(ui.ctx(), view, view_key, at, ground);
    }
}

/// Deletes what is selected, unless `part` takes away something picked in its place: once it is told
/// where what is selected stands. A part picked that is gone by then takes nothing else with it.
pub(super) fn delete(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    part: impl FnOnce(&mut Editor, &str, &AreaSnapshot) -> bool + Send + Sync + 'static,
) {
    let picks = |editor: &Editor, view_key: &str| {
        editor.views.area.view(view_key).picks_a_part() || editor.selection.piece().is_some()
    };
    let (picked, view_key) = (picks(editor, view_key), view_key.to_owned());
    frame.once_selected(editor, move |editor, frame| {
        if picks(editor, &view_key) != picked {
            editor.warn("It was changed meanwhile");
        } else if !part(editor, &view_key, frame) {
            delete_selection(editor, frame);
        }
    });
}

/// Less or more: the amount of the card in hand, a brush's ring among them, else of what is
/// selected: a thing's size, a building's storeys, how many live, a floor's height, how thick a
/// scatter lies.
fn amount(editor: &mut Editor, view_key: &str, frame: &AreaFrame, more: bool) {
    let view = editor.views.area.view_mut(view_key);
    if let Some(armed) = view.drawing.armed() {
        let Some(kind) = frame.kind_of(armed) else {
            return;
        };
        if kind.strokes() {
            if more {
                view.brush.grow();
            } else {
                view.brush.shrink();
            }
        } else if let Some(amount) =
            (view.drawing.set).amount_of(&kind, &frame.content, &frame.reader)
        {
            let step = if more { 1 } else { -1 };
            view.drawing.set.notches = amount.kept(view.drawing.set.notches + step);
        }
        return;
    }
    frame.once_selected(editor, move |editor, frame| {
        let selected = selected_nodes(editor, frame);
        change_amount(editor, frame, selected, more);
    });
}

/// Less or more of each of the modules `selected`, as one step.
pub(super) fn change_amount(
    editor: &mut Editor,
    frame: &super::AreaSnapshot,
    selected: Arc<[String]>,
    more: bool,
) {
    if selected.is_empty() {
        return;
    }
    frame.once_told(editor, move |editor, frame| {
        if let Some(selected) = frame.filed(editor, &selected) {
            change_filed(editor, frame, &selected, more);
        }
    });
}

/// Less or more of each of the modules the files hold at `selected`.
fn change_filed(editor: &mut Editor, frame: &super::AreaSnapshot, selected: &[String], more: bool) {
    let (reader, names) = (frame.reader.clone(), frame.names.clone());
    let step = if more { 1.0 } else { -1.0 };
    let mut refused = None;
    nodes::change_scene(editor, &frame.bundle, |scene| {
        let mut changed = false;
        let mut lowered = false;
        let mut gone = Vec::new();
        for node in selected {
            if !more && let Some(done) = super::taken_out::top_storey(scene, &reader, node) {
                match done {
                    Ok(stood) => {
                        gone.extend(stood);
                        (changed, lowered) = (true, true);
                    }
                    Err(why) => refused = Some(why),
                }
                continue;
            }
            match scene.module_mut(node)? {
                AreaModule::Thing(thing) => {
                    let scale = ((f64::from(thing.scale) + 0.1 * step) * 10.0).round() / 10.0;
                    thing.scale = scale.clamp(0.1, 10.0) as f32;
                    changed = true;
                }
                AreaModule::Life(life) => {
                    if let Some(count) = &mut life.count {
                        *count = (i64::from(*count) + step as i64).max(1) as u32;
                        changed = true;
                    }
                }
                AreaModule::Floor(floor) => {
                    floor.height = Meters(floor.height.0 + 0.25 * step);
                    changed = true;
                }
                AreaModule::Building(building) => match building.add_storey() {
                    Ok(()) => changed = true,
                    Err(why) => refused = Some(why),
                },
                AreaModule::Place(place) => {
                    if let Some(scatter) = &mut place.scatter {
                        let by: f32 = if more { 1.25 } else { 0.8 };
                        scatter.per_square_meter *= by;
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        if !changed {
            return None;
        }
        let what = shapes::nodes_label(scene, selected, reader.as_ref(), names.as_ref())?;
        let did = match (more, lowered) {
            (true, _) => "more",
            (false, true) => "the top storey taken off",
            (false, false) => "less",
        };
        let step = format!("{what}: {did}");
        if gone.is_empty() {
            return Some(step);
        }
        let with = format!("with the {} on it", words::counted(gone.len(), "thing"));
        nodes::restructure(scene, |tree| tree.remove(&gone));
        Some(format!("{step}, {with}"))
    });
    if let Some(why) = refused {
        editor.warn(why);
    }
}

/// The storey above or below: inside a building, the storey worked on; else, while a way of
/// steps is in hand, the storey it is drawn from.
fn storey(editor: &mut Editor, view_key: &str, frame: &AreaFrame, up: bool) {
    let top = top_storey(frame);
    let inside = frame.inside(editor);
    let storeys = match inside.and_then(|inside| frame.module(&inside.building)) {
        Some(AreaModule::Building(building)) => building.storeys.len(),
        _ => 1,
    };
    let top_inside = u8::try_from(storeys.saturating_sub(1)).unwrap_or(u8::MAX);
    let view = editor.views.area.view_mut(view_key);
    let moved = |storey: Storey, top: u8| {
        if up {
            Storey(storey.0.saturating_add(1).min(top))
        } else {
            Storey(storey.0.saturating_sub(1))
        }
    };
    if let Some(inside) = &mut view.inside {
        inside.storey = moved(inside.storey, top_inside);
        inside.picked = None;
        return;
    }
    let steps = (view.drawing.armed())
        .and_then(|armed| frame.kind_of(armed))
        .is_some_and(|kind| draw::is_steps(frame, &kind));
    if steps {
        view.drawing.storey = moved(view.drawing.storey, top.0);
    }
}

/// Brings the selection into frame, or the whole area when nothing is selected.
pub(super) fn frame_selection(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let selected = selected_nodes(editor, frame);
    if selected.is_empty()
        && super::panel::frame_picked_ground(editor.views.area.view_mut(view_key))
    {
        return;
    }
    let bounds = selected
        .iter()
        .filter_map(|node| frame.module_bounds(node))
        .reduce(|a, b| a.union(&b))
        .unwrap_or_else(|| frame.size().bounds());
    let view = editor.views.area.view_mut(view_key);
    view.camera.frame(bounds.inflate(1.0, 1.0));
}

/// The arrow keys pan the camera.
fn pan_keys(editor: &mut Editor, view_key: &str, input: &egui::InputState) {
    let Some([x, y]) = EditorKey::Move.arrow(input) else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    let step = view.camera.distance.0 * f64::from(PAN_PER_SECOND * input.stable_dt.min(0.1)) * 8.0;
    view.camera
        .pan(bevy::math::DVec2::new(f64::from(x), -f64::from(y)) * step);
}

/// The highest storey anything of the scene stands on.
pub(super) fn top_storey(frame: &super::AreaSnapshot) -> Storey {
    top_storey_of(frame)
}

/// The highest storey anything of `snapshot`'s scene stands on.
pub(super) fn top_storey_of(snapshot: &super::AreaSnapshot) -> Storey {
    let top = (snapshot.doc.modules())
        .map(|module| match module.module {
            AreaModule::Building(building) => building.storeys.len().saturating_sub(1),
            AreaModule::Floor(floor) => floor.storey.index(),
            AreaModule::Way(way) => way.storeys[0].max(way.storeys[1]).index(),
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    Storey(u8::try_from(top).unwrap_or(u8::MAX))
}

/// Picks up the card of whatever is under the pointer, with its turn, its size and a floor's
/// height: a module of the scene, else the liquid that lies there, else the terrain of the
/// ground. Over a place while a place's card is held, that place is the one Shift adds to.
fn arm_under_pointer(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    if let Some(ground) = frame.at() {
        pick_up_at(editor, view_key, frame, ground);
    }
}

/// Picks up the card of whatever stands at `ground`, as the key that does it under the pointer.
pub(super) fn pick_up_at(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    ground: Pos<Meters>,
) {
    let hit = frame.hit(ground);
    let module = hit.as_ref().and_then(|node| frame.module(node).cloned());
    let view = editor.views.area.view_mut(view_key);
    let held = (view.drawing.armed()).and_then(|armed| frame.kind_of(armed));
    if let (Some(node), Some(AreaModule::Place(_)), Some(Kind::Place(_) | Kind::Scatter)) =
        (&hit, &module, held)
    {
        view.drawing.set.adds_to = Some(frame.held(node));
        return;
    }
    let area = frame.area();
    let armed = match &module {
        Some(module) => Armed::of_module(module, &frame.reader),
        None => (area.at_hand())
            .lying_at(ground)
            .map(|lying| lying.liquid.path(&frame.content))
            .or_else(|| {
                let laid = usize::from(area.at_hand().laid().at(ground));
                Some(area.terrains.get(laid)?.path(&frame.content))
            })
            .map(|path| Armed::File(path.to_owned())),
    };
    let Some(armed) = armed else {
        editor.warn("Nothing here has a card to pick up");
        return;
    };
    let height = match &module {
        Some(AreaModule::Floor(floor)) => Some(floor.height),
        _ => None,
    };
    let (turn, scale) = match &module {
        Some(AreaModule::Thing(thing)) => (Some(thing.turn), Some(thing.scale)),
        Some(AreaModule::Group(placed)) => (Some(placed.turn), None),
        Some(AreaModule::Building(building)) => (Some(building.turn), None),
        _ => (None, None),
    };
    super::catalogue::arm(editor, view_key, armed);
    let drawing = &mut editor.views.area.view_mut(view_key).drawing;
    if let Some(turn) = turn {
        drawing.set.turn = turn;
    }
    drawing.set.height = height;
    if let (Some(scale), Some(amount)) = (
        scale,
        drawing
            .armed()
            .and_then(|armed| frame.kind_of(armed))
            .and_then(|kind| kind.amount(&frame.content, &frame.reader)),
    ) {
        drawing.set.notches = amount.kept(amount.notches_for(f64::from(scale)));
    }
}

/// Turns what is laid next by a step while a card is held, else the selection: things, copies
/// and whoever stands at a spot by the step, anything else a quarter.
fn turn(editor: &mut Editor, view_key: &str, frame: &AreaFrame, clockwise: bool) {
    let by = move |turn: Degrees| {
        let step = if clockwise { TURN_STEP.0 } else { -TURN_STEP.0 };
        Degrees((turn.0 + step).rem_euclid(360.0))
    };
    let view = editor.views.area.view_mut(view_key);
    if view.draws() {
        view.drawing.set.turn = by(view.drawing.set.turn);
        return;
    }
    frame.once_selected(editor, move |editor, frame| {
        let turned = selected_nodes(editor, frame);
        let Some(turned) = frame
            .filed(editor, &turned)
            .filter(|turned| !turned.is_empty())
        else {
            return;
        };
        let (reader, names) = (frame.reader.clone(), frame.names.clone());
        nodes::change_scene(editor, &frame.bundle, |scene| {
            for node in &turned {
                match scene.module_mut(node)? {
                    AreaModule::Thing(thing) => thing.turn = by(thing.turn),
                    AreaModule::Group(copy) => copy.turn = by(copy.turn),
                    AreaModule::Life(life) if life.at.is_some() => life.facing = by(life.facing),
                    module => shapes::turn(module, clockwise),
                }
            }
            let what = shapes::nodes_label(scene, &turned, reader.as_ref(), names.as_ref())?;
            Some(format!("{what} turned"))
        });
    });
}

/// What a brush is told over the ground at `at` where something holds it with groundwork of its own,
/// so a brush shapes nothing there.
fn ground_held(frame: &AreaFrame, at: Pos<Meters>) -> Option<String> {
    let (content, ground) = (&frame.content, frame.area().heights.at_hand());
    let mut near = frame.on_ground_within(Rect::new(at, Size::zero()));
    let holder = near.find(|placed| {
        let work = match &placed.module {
            LaidModule::Floor(floor) => floor.levels(content),
            LaidModule::Building(building) => building.groundwork(content, ground),
            LaidModule::Way(way) => way.groundwork(content, &way.dry(|_| 0.0)),
            _ => return false,
        };
        work.iter().any(|work| work.holds(at))
    })?;
    let stands = frame.since_pictured(frame.picture.placed.origin_of(holder));
    let module = stands.and_then(|stands| frame.module(&stands));
    let name = module.map_or_else(|| "Something".to_owned(), |module| frame.label(module));
    Some(format!(
        "{name} holds this ground: move or reshape it to change the ground here"
    ))
}
