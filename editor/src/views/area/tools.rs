//! The hand on the stage: how the pointer and the keys drive Select and Draw, the camera, and
//! what each draws over the picture while it works.

use std::sync::Arc;

use engine::core::ground::LaysGroundwork;
use engine::core::jobs::Handoff;
use engine::core::math::{Offset, Pos, Rect};
use engine::core::units::{Degrees, MeterSize, Meters, Storey};
use engine::systems::area::scene::ModuleNode;
use engine::systems::area::{AreaModule, AreaModuleKind, LaidModule};
use engine::systems::liquid::LiquidId;
use ui::egui;
use ui::egui::{Color32, Stroke as EStroke, Ui, Vec2};
use ui::words;

use super::brush::{HeldStroke, PlayedOn, SculptMode, StrokeKind};
use super::camera::{self, OrbitCamera};
use super::draw::{self, Drawn, DrawnChange, Gesture, Refused};
use super::kinds::{Armed, Click, GroundBrush, Kind, Shelf};
use super::liquid::Flood;
use super::modules::{context_menu_at, show_menu};
use super::select::{
    copy_selection, delete_selection, duplicate_selection, move_selection, paste_anchor,
    paste_in_place, select_input, selected_nodes, snapped_delta, start_paste,
};
use super::viewport::Ghost;
use super::{AreaDrag, AreaFrame, AreaOverlay, blueprint, lay, nodes, pins, placement, shapes};
use crate::app::{Editor, PlacePick};
use crate::clipboard::Clipboard;
use crate::keymap::EditorKey;
use crate::picker::Dragged;
use crate::tabs::file_title;

/// Metres a second the arrow keys pan at, scaled by how far the camera stands back.
const PAN_PER_SECOND: f32 = 0.6;

/// How far one press of the turn key turns what is laid next, or a prop selected.
const TURN_STEP: Degrees = Degrees(15.0);

pub fn input(
    editor: &mut Editor,
    ui: &mut Ui,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
) {
    let response = frame.response;
    let modifiers = ui.input(|i| i.modifiers);
    lay_strokes(editor, ui, view_key, frame);
    draw::wheel(editor, ui, view_key, frame);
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
    if let Some(ground) = frame.pointer_ground
        && let Some(Dragged::Row { table, key }) = response
            .dnd_release_payload::<Dragged>()
            .map(|dragged| (*dragged).clone())
        && Shelf::of_table(&table).is_some()
    {
        drop_file(editor, view_key, frame, key, ground);
        return;
    }
    if response.secondary_clicked() {
        context_menu_at(editor, view_key, frame);
    }
    if editor.views.area.view(view_key).draws() {
        draw::input(editor, ui, view_key, frame);
    } else {
        editor.views.area.view_mut(view_key).liquid.cancel();
        select_input(editor, ui, view_key, frame, modifiers);
    }
    show_menu(ui, editor, view_key, frame);
    super::automatic::show_menu(ui, editor, view_key, frame);
}

/// A file of a kind dragged from a list and let go of over the stage: what a click of
/// the kind lays there, or the kind armed when a click of it lays nothing.
fn drop_file(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    path: String,
    ground: Pos<Meters>,
) {
    let armed = Armed::File(path);
    let Some(kind) = Kind::of(&armed, &frame.reader) else {
        editor.warn(format!(
            "{} doesn't load, so nothing of it is laid",
            armed.name()
        ));
        return;
    };
    match kind.click(false) {
        Click::Lays(shape) => {
            let gesture = Gesture {
                shape,
                points: vec![crate::views::snap(ground, false)],
                storey: editor.views.area.view(view_key).storey,
                whole: false,
                take_away: false,
                unsnapped: false,
                amount: 0,
                height: None,
            };
            draw::lay(editor, view_key, frame, &armed, &kind, &gesture);
        }
        _ => super::catalogue::arm(editor, view_key, armed),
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

/// The shore an armed liquid would reach from under the pointer, spread a little farther every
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
        .amount()
        .map_or(1.0, |amount| amount.at(view.drawing.notches));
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
        return;
    };
    let at = crate::views::snap(at, ui.input(|i| EditorKey::Unsnapped.held(i)));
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
        let start = super::liquid::start_tile(&area, at);
        if !super::liquid::read(&work, &mut ghost.reads, &area.heights, &area.liquid, start) {
            ui.ctx().request_repaint();
        } else {
            ghost.flood = PlayedOn::of(frame)
                .and_then(|on| Flood::begin(&work, &area, Arc::new(on), at, liquid, level).ok());
            ghost.flood_on = revision;
        }
    }
    if let Some(flood) = &mut ghost.flood
        && !flood.spread()
    {
        ui.ctx().request_repaint();
    }
}

/// How much the flood an armed liquid shows would lay and how deep, as far as it has spread,
/// and whether it stands as high as its hollow's `rim` lets it.
pub(super) fn flood_said(flood: &Flood, rim: Option<Meters>) -> String {
    format!(
        "{} · deepest {} m{}{}",
        area_said(flood.flooded()),
        crate::forms::metres(flood.deepest.0),
        if rim == Some(flood.level) {
            " · up to its rim"
        } else {
            ""
        },
        if flood.is_whole() {
            ""
        } else {
            " · spreading"
        }
    )
}

/// A stroke of an armed brush or terrain: begun where the button goes down on the ground,
/// applied every frame the pointer is dragged, written as one step when it comes up. A stroke
/// begun while the bundle is read again after an edit, or while the stroke before it is laid, is
/// held as the brush goes and laid on the bundle as it stands once it can be.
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
            editor.warn("A blueprint has no ground to shape or paint; do it in an area");
        }
        return;
    };
    let take_away = ui.input(|i| EditorKey::ToggleSelection.held(i));
    let whole = ui.input(|i| EditorKey::ExtendSelection.held(i));
    let seconds = ui.input(|i| i.stable_dt).min(0.1);
    let filled = match (kind, whole && !take_away && response.clicked()) {
        (Kind::Terrain(_), true) => {
            match frame
                .press_ground(ui)
                .map(|at| enclosed(editor, view_key, frame, at))
            {
                Some(Some(outline)) => Some(outline),
                Some(None) => {
                    editor.warn("Nothing encloses the pointer here: a floor, a room or a walled yard is filled");
                    return;
                }
                None => None,
            }
        }
        _ => None,
    };
    let view = editor.views.area.view_mut(view_key);
    if let (Kind::Brush(_), Some(amount)) = (kind, kind.amount()) {
        view.brush.strength = amount.at(view.drawing.notches) as f32;
    }
    let Some(what) = stroke_kind(kind, take_away, view.paint_mask) else {
        return;
    };
    if let Some(outline) = filled {
        let mut held = HeldStroke::new(what);
        held.fill(&view.brush, outline);
        held.end();
        view.held_strokes.push_back(held);
    }
    if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) {
        // A frame is drawn only when something changes, and a brush held still changes nothing
        // but the ground under it.
        ui.ctx().request_repaint();
    }
    if (response.drag_started_by(egui::PointerButton::Primary) || response.clicked())
        && filled_none(whole, kind)
        && let Some(ground) = frame.press_ground(ui)
    {
        if let (StrokeKind::Sculpt(_), Some(holder)) = (what, ground_held(frame, ground)) {
            editor.warn(held_said(&holder));
            return;
        }
        let mut held = HeldStroke::new(what);
        held.dab(&view.brush, ground, seconds.max(1.0 / 60.0));
        view.held_strokes.push_back(held);
    } else if response.dragged_by(egui::PointerButton::Primary)
        && let Some(ground) = frame.drag_ground()
    {
        match (view.held_strokes.back_mut(), &mut view.stroke) {
            (Some(held), _) if !held.ended() => held.dab(&view.brush, ground, seconds),
            (None, Some(stroke)) if !stroke.ended() => {
                stroke.dab(&view.brush, ground, seconds);
            }
            _ => {}
        }
    }
    if response.drag_stopped_by(egui::PointerButton::Primary) || response.clicked() {
        match (view.held_strokes.back_mut(), &mut view.stroke) {
            (Some(held), _) => held.end(),
            (None, Some(stroke)) => stroke.end(),
            (None, None) => {}
        }
        ui.ctx().request_repaint();
    }
}

/// Goes on laying the strokes begun, in order: the first held once the bundle stands as the
/// stroke before it left it, and each written as one step once it is whole.
fn lay_strokes(editor: &mut Editor, ui: &Ui, view_key: &str, frame: &AreaFrame) {
    let work = editor.work.clone();
    let nodes::SceneBundle::Area(area) = frame.doc.bundle().clone() else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    if view.stroke.is_none()
        && !frame.behind
        && let Some(held) = view.held_strokes.pop_front()
    {
        let Some(on) = PlayedOn::of(frame) else {
            return;
        };
        let Some(stroke) = held.begin(&work, &area, Arc::new(on)) else {
            view.held_strokes.clear();
            editor.tell(format!(
                "{} already names every terrain or liquid it can; lay one it has",
                file_title(&frame.bundle)
            ));
            return;
        };
        view.stroke = Some(stroke);
    }
    let Some(stroke) = &mut view.stroke else {
        if !view.held_strokes.is_empty() {
            ui.ctx().request_repaint();
        }
        return;
    };
    if !stroke.lay() {
        ui.ctx().request_repaint();
    } else if stroke.is_whole()
        && let Some(stroke) = view.stroke.take()
    {
        if let Some(Refused(why)) = stroke.refused().cloned() {
            editor.tell(why);
            return;
        }
        let armed = view.drawing.armed().cloned();
        super::brush::commit(editor, &frame.bundle, stroke);
        if let Some(armed) = armed {
            super::catalogue::used(editor, armed);
        }
    }
}

/// Whether a press with `kind` armed begins a stroke of the brush: all but a Shift click with a
/// terrain armed, which fills.
fn filled_none(whole: bool, kind: &Kind) -> bool {
    !(whole && matches!(kind, Kind::Terrain(_)))
}

/// The outline of what encloses `at` on the frame's stage: a floor, a room or a walled yard.
fn enclosed(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    at: Pos<Meters>,
) -> Option<Vec<Pos<Meters>>> {
    let view = editor.views.area.view(view_key);
    let scene = nodes::modules(frame.doc.bundle().nodes());
    let cx = super::draw::DrawCx {
        reader: &frame.reader,
        bundle: &frame.bundle,
        content: &frame.content,
        area: frame.area(),
        scene: &scene,
        turn: view.drawing.turn,
        inside: view.inside.as_deref(),
        hollow: None,
    };
    Some(super::enclose::around(&cx, at, view.storey)?.outline())
}

/// What a stroke of `kind` lays: Ctrl turns raising to lowering, and painting to taking paint
/// off.
fn stroke_kind(kind: &Kind, take_away: bool, mask: super::brush::PaintMask) -> Option<StrokeKind> {
    Some(match *kind {
        Kind::Terrain(_) if take_away => StrokeKind::Unpaint { mask },
        Kind::Brush(GroundBrush::Raise) if take_away => StrokeKind::Sculpt(SculptMode::Lower),
        Kind::Brush(GroundBrush::Raise) => StrokeKind::Sculpt(SculptMode::Raise),
        Kind::Brush(GroundBrush::Level) => StrokeKind::Sculpt(SculptMode::Level),
        Kind::Brush(GroundBrush::Smooth) => StrokeKind::Sculpt(SculptMode::Smooth),
        Kind::Terrain(terrain) => StrokeKind::Paint { terrain, mask },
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
    let (at, color) = (picked.at, picked.color());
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
        file_title(&pick.file),
        EditorKey::Cancel.name()
    ));
    if frame.response.clicked() {
        picked.commit(editor, &frame.bundle);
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
                for node in selected_nodes(editor, frame) {
                    if let Some(bounds) = frame.module_bounds(&node) {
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
    if let Some(listener) = view.listener {
        let at = canvas.to_screen(listener);
        painter.circle_stroke(at, 8.0, EStroke::new(2.0, Color32::from_rgb(170, 110, 255)));
        painter.text(
            at + Vec2::new(10.0, -8.0),
            egui::Align2::LEFT_TOP,
            "listening",
            egui::FontId::proportional(11.0),
            Color32::from_rgb(170, 110, 255),
        );
    }
    if let Some(ghost) = &view.paste
        && let Some(ground) = frame.pointer_ground
    {
        let at = paste_anchor(ground);
        let mut whole: Option<Rect<Meters>> = None;
        let ghosts = nodes::modules(&ghost.nodes);
        for module in &ghosts {
            let mut placed = module.module().clone();
            placed.shift(at.x, at.y);
            if let Some(bounds) = shapes::bounds(&placed, None) {
                let kind = placed.kind();
                let color = super::overlays::module_color(kind);
                ui::paint::dashed_line(
                    painter,
                    &canvas.outline(bounds),
                    EStroke::new(1.5, color),
                    6.0,
                    4.0,
                );
                if matches!(kind, AreaModuleKind::Life | AreaModuleKind::Object) {
                    frame.labels.chip(
                        canvas.rect(bounds).min + Vec2::new(0.0, -4.0),
                        shapes::label(&placed, frame.reader.as_ref()),
                        color,
                    );
                }
                whole = Some(whole.map_or(bounds, |w| w.union(&bounds)));
            }
        }
        if let Some(whole) = whole {
            ui::paint::dashed_line(
                painter,
                &canvas.outline(whole),
                EStroke::new(1.0, Color32::from_rgba_unmultiplied(255, 120, 160, 160)),
                8.0,
                6.0,
            );
        }
        frame.labels.chip(
            canvas.to_screen(ground) + Vec2::new(16.0, 8.0),
            format!(
                "{} module{} from {}",
                ghosts.len(),
                words::plural(ghosts.len()),
                file_title(&ghost.clip.from)
            ),
            Color32::WHITE,
        );
        editor.foot.left.push(format!(
            "click or {} places · {} cancels",
            EditorKey::Confirm.name(),
            EditorKey::Cancel.name()
        ));
        editor.foot.left.push(format!(
            "{} pastes at the same spot",
            EditorKey::PasteInPlace.name()
        ));
    }
    draw::overlay(editor, painter, view_key, frame);
}

/// A fog bank selected alone, shown where its numbers apply: its sight as a ring on the ground
/// round the pointer, and its level top as the outline of the bank lifted to it.
fn fog_overlay(editor: &Editor, painter: &egui::Painter, frame: &AreaFrame) {
    let selected = selected_nodes(editor, frame);
    let [node] = selected.as_slice() else {
        return;
    };
    let area = frame.area();
    let lying = frame
        .picture
        .placed
        .iter()
        .find_map(|placed| match &placed.module {
            LaidModule::Fog(bank) if placed.origin == *node => Some(bank),
            _ => None,
        });
    let Some(bank) = lying else {
        return;
    };
    let canvas = &frame.canvas;
    let ink = super::overlays::module_color(AreaModuleKind::Place);
    let floor = area
        .fogs
        .iter()
        .find(|laid| laid.bank == *bank)
        .and_then(|laid| laid.floor(&area.heights, &area.liquid, (&editor.work, Handoff::AsDone)));
    match floor {
        Some(floor) => {
            let top = floor + bank.depth;
            let corners = engine::core::geometry::corners(bank.rect)
                .map(|corner| canvas.point(canvas.world_point(corner, top)));
            ui::paint::dashed_line(
                painter,
                &[corners.as_slice(), &corners[..1]].concat(),
                EStroke::new(1.0, ink),
                6.0,
                4.0,
            );
            frame.labels.chip(
                corners[0],
                format!("top {} m", crate::forms::metres(top.0)),
                ink,
            );
        }
        None => painter.ctx().request_repaint(),
    }
    if let Some(pointer) = frame.pointer_ground {
        painter.add(egui::Shape::closed_line(
            canvas.circle(pointer, bank.sight.0),
            EStroke::new(1.5, ink),
        ));
        frame.labels.chip(
            canvas.to_screen(pointer) + Vec2::new(12.0, 10.0),
            format!("sight {} m", crate::forms::metres(bank.sight.0)),
            ink,
        );
    }
}

/// A stretch of ground of `square_metres` as a designer reads it: in hectares once it is one
/// tenth of one.
fn area_said(square_metres: f64) -> String {
    if square_metres >= 1000.0 {
        format!("{:.1} ha", square_metres / 10_000.0)
    } else {
        format!("{} m²", square_metres.round())
    }
}

/// What the ring of a kind that works by strokes says a stroke does, with Ctrl held when
/// `take_away`, and the colour it is drawn in: none for a kind that works otherwise.
pub(super) fn ring_said(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
    take_away: bool,
) -> Option<(Color32, String)> {
    let view = editor.views.area.view(view_key);
    let (color, does) = match *kind {
        Kind::Terrain(terrain) => {
            let def = draw::loaded(&frame.content, &frame.reader, terrain)?;
            let [r, g, b, _] = <[u8; 4]>::from(def.color);
            let name = kind.name(&frame.reader);
            (
                Color32::from_rgb(r, g, b),
                if take_away {
                    format!("{name} · drag takes hand paint off")
                } else {
                    format!(
                        "{name} · drag paints · {} click fills what encloses the pointer · {} takes \
                         hand paint off · {}% fray",
                        EditorKey::ExtendSelection.name(),
                        EditorKey::ToggleSelection.name(),
                        (view.brush.falloff * 100.0).round()
                    )
                },
            )
        }
        Kind::Brush(_)
            if let Some(holder) = frame.pointer_ground.and_then(|at| ground_held(frame, at)) =>
        {
            (Color32::from_rgb(200, 70, 60), held_said(&holder))
        }
        Kind::Brush(brush) => {
            let does = match (brush, take_away) {
                (GroundBrush::Raise, true) => "drag lowers".to_owned(),
                (GroundBrush::Raise, false) => {
                    format!("drag raises · {} lowers", EditorKey::ToggleSelection.name())
                }
                (GroundBrush::Level, _) => "drag levels to where the stroke began".to_owned(),
                (GroundBrush::Smooth, _) => "drag smooths".to_owned(),
            };
            (
                kind.ink(),
                format!(
                    "{} · {does} · {}% strength",
                    brush.as_ref(),
                    (view.brush.strength * 100.0).round()
                ),
            )
        }
        _ => return None,
    };
    Some((
        color,
        format!(
            "{does} · {} m · {} {} sizes",
            crate::forms::metres(view.brush.radius.0),
            EditorKey::BrushSmaller.name(),
            EditorKey::BrushLarger.name()
        ),
    ))
}

/// The brush as a ring on the ground under the pointer, a fainter ring where its strength
/// starts to fall off, and a tip that says what a stroke does.
pub(super) fn brush_overlay(
    editor: &Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
) {
    let view = editor.views.area.view(view_key);
    let Some(ground) = frame.pointer_ground else {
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
    if view.brush.falloff > 0.0 {
        painter.add(egui::Shape::closed_line(
            canvas.circle(
                ground,
                view.brush.radius.0 * f64::from((1.0 - view.brush.falloff).max(0.05)),
            ),
            EStroke::new(1.0, ui::ink::wash(color, 0.5)),
        ));
    }
    frame.labels.chip(
        canvas.to_screen(ground) + Vec2::new(12.0, -8.0),
        what,
        color,
    );
}

/// The prop the armed kind would stand under the pointer, for the viewport to show where it
/// would land.
pub(super) fn ghost(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<Ghost> {
    let changes = draw::would_lay(editor, view_key, frame)?.ok()?;
    let placed = changes.iter().find_map(|change| match change {
        DrawnChange::Add(AreaModule::Prop(placed)) => Some(placed),
        _ => None,
    })?;
    let area = frame.area();
    Some(Ghost {
        prop: placed.prop,
        place: area
            .snap_surfaces
            .stand((&area.heights, &area.liquid), placed),
    })
}

pub fn keys(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let input = ui.input(|i| i.clone());
    let pressed = |key: EditorKey| key.pressed(&input);
    if editor.pick.is_some() {
        if pressed(EditorKey::Cancel) {
            editor.pick = None;
            editor.tell("Pick cancelled");
        }
        return;
    }
    super::catalogue::keys(editor, &input, view_key);
    {
        let view = editor.views.area.view_mut(view_key);
        if pressed(EditorKey::SelectTool) {
            view.select_mode();
        }
        for (key, overlay) in [
            (EditorKey::WalkOverlay, AreaOverlay::Walk),
            (EditorKey::ContoursOverlay, AreaOverlay::Contours),
            (EditorKey::FootprintsOverlay, AreaOverlay::Footprints),
            (EditorKey::AutomaticOverlay, AreaOverlay::Automatic),
            (EditorKey::FlowOverlay, AreaOverlay::Flow),
        ] {
            if pressed(key) {
                view.toggle(overlay);
            }
        }
        if pressed(EditorKey::BrushSmaller) {
            view.brush.shrink();
        }
        if pressed(EditorKey::BrushLarger) {
            view.brush.grow();
        }
        if pressed(EditorKey::TopDown) {
            view.camera.top_down();
        }
        if pressed(EditorKey::StoreyUp) {
            view.storey = Storey(view.storey.0.saturating_add(1).min(top_storey(frame).0));
        }
        if pressed(EditorKey::StoreyDown) {
            view.storey = Storey(view.storey.0.saturating_sub(1));
        }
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
        if view.cancel_gesture() || view.paste.take().is_some() {
            return;
        }
        if view.draws() {
            view.select_mode();
        } else if view.show_only.take().is_none() && view.inside.take().is_none() {
            view.in_place.pop();
            editor.selection.parts.clear();
        }
        return;
    }
    if editor.views.area.view(view_key).draws() {
        pan_keys(editor, view_key, &input);
        return;
    }
    if pressed(EditorKey::Confirm)
        && let [node] = selected_nodes(editor, frame).as_slice()
    {
        match frame.module(node) {
            Some(AreaModule::Blueprint(_)) => {
                placement::edit_in_place(editor, view_key, frame, node)
            }
            Some(AreaModule::Building(_)) => {
                super::select::go_inside(editor, view_key, frame, node)
            }
            _ => {}
        }
    }
    if pressed(EditorKey::Delete) && !super::handles::remove_point(editor, view_key, frame) {
        delete_selection(editor, frame);
    }
    let (copied, pasted) = ui.input(|i| {
        (
            i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Copy)),
            i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_))),
        )
    });
    if copied || pressed(EditorKey::Copy) {
        copy_selection(editor, frame);
        if let Some(clip) = editor.clipboard.as_ref().and_then(Clipboard::scene) {
            ui.ctx().copy_text(clip.nodes.text());
        }
    }
    if pressed(EditorKey::PasteInPlace) {
        paste_in_place(editor, frame);
    } else if pasted || pressed(EditorKey::Paste) {
        start_paste(editor, view_key);
    }
    if pressed(EditorKey::Duplicate) {
        duplicate_selection(editor, frame);
    }
    if pressed(EditorKey::SelectAll) {
        super::select::select_all(editor, frame);
    }
    if pressed(EditorKey::MakeBlueprint) {
        blueprint::make_blueprint_from_selection(editor, frame);
    }
    if editor.selection.parts.is_empty() {
        pan_keys(editor, view_key, &input);
    } else if let Some([x, y]) = EditorKey::Move.arrow(&input) {
        let step = if EditorKey::FineStep.held(&input) {
            1.0 / 16.0
        } else {
            0.5
        };
        move_selection(editor, frame, f64::from(x) * step, f64::from(y) * step);
    }
    if pressed(EditorKey::ContextMenu) {
        let at = frame.pointer.unwrap_or(frame.canvas.screen.center());
        let ground = frame
            .pointer_ground
            .unwrap_or(editor.views.area.view(view_key).camera.target);
        let view = editor.views.area.view_mut(view_key);
        super::modules::open_menu(ui.ctx(), view, view_key, at, ground);
    }
}

/// Brings the selection into frame, or the whole area when nothing is selected.
fn frame_selection(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let selected = selected_nodes(editor, frame);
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
pub(super) fn top_storey(frame: &AreaFrame) -> Storey {
    top_storey_of(frame)
}

/// The highest storey anything of `snapshot`'s scene stands on.
pub(super) fn top_storey_of(snapshot: &super::AreaSnapshot) -> Storey {
    let top = nodes::modules(snapshot.doc.bundle().nodes())
        .iter()
        .map(|module| match module.module() {
            AreaModule::Building(building) => building.storeys.len().saturating_sub(1),
            AreaModule::Floor(floor) => floor.storey.index(),
            AreaModule::Climb(climb) => climb.to.index(),
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    Storey(u8::try_from(top).unwrap_or(u8::MAX))
}

/// Arms the kind of whatever is under the pointer, with its turn, its scale and a floor's height:
/// a module of the scene, else the liquid that lies there, else the terrain of the ground.
fn arm_under_pointer(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let Some(ground) = frame.pointer_ground else {
        return;
    };
    let module = frame
        .hit(ground)
        .and_then(|node| frame.module(&node).cloned());
    let area = frame.area();
    let armed = match &module {
        Some(module) => Armed::of_module(module, &frame.reader),
        None => area
            .lying_at(ground)
            .map(|lying| lying.liquid.path(&frame.content))
            .or_else(|| {
                let laid = usize::from(area.laid().at(ground));
                Some(area.terrains.get(laid)?.path(&frame.content))
            })
            .map(|path| Armed::File(path.to_owned())),
    };
    let Some(armed) = armed else {
        editor.warn("Nothing here has a kind to arm");
        return;
    };
    let height = match &module {
        Some(AreaModule::Floor(floor)) => Some(floor.height),
        _ => None,
    };
    let (turn, scale) = match &module {
        Some(AreaModule::Prop(placed)) => (Some(placed.yaw), Some(placed.scale)),
        Some(AreaModule::Blueprint(placed)) => (Some(placed.yaw), None),
        Some(AreaModule::Building(building)) => (Some(building.yaw), None),
        Some(AreaModule::Object(object)) => (Some(object.yaw), None),
        _ => (None, None),
    };
    super::catalogue::arm(editor, view_key, armed);
    let drawing = &mut editor.views.area.view_mut(view_key).drawing;
    if let Some(turn) = turn {
        drawing.turn = turn;
    }
    drawing.height = height;
    if let (Some(scale), Some(amount)) = (
        scale,
        drawing
            .armed()
            .and_then(|armed| Kind::of(armed, &frame.reader))
            .and_then(|kind| kind.amount()),
    ) {
        drawing.notches = ((f64::from(scale) - amount.from) / amount.step).round() as i32;
    }
}

/// Turns what is laid next by a step while a kind is armed, else the selection: props and
/// objects by the step, anything else a quarter.
fn turn(editor: &mut Editor, view_key: &str, frame: &AreaFrame, clockwise: bool) {
    let step = Degrees(if clockwise { TURN_STEP.0 } else { -TURN_STEP.0 });
    let view = editor.views.area.view_mut(view_key);
    if view.draws() {
        view.drawing.turn = Degrees((view.drawing.turn.0 + step.0).rem_euclid(360.0));
        return;
    }
    let turned = selected_nodes(editor, frame);
    if turned.is_empty() {
        return;
    }
    let reader = frame.reader.clone();
    nodes::change_scene(editor, &frame.bundle, |scene| {
        for node in &turned {
            match scene.module_mut(node)? {
                ModuleNode {
                    module: AreaModule::Prop(prop),
                    ..
                } => prop.yaw = Degrees((prop.yaw.0 + step.0).rem_euclid(360.0)),
                ModuleNode {
                    module: AreaModule::Object(object),
                    ..
                } => object.yaw = Degrees((object.yaw.0 + step.0).rem_euclid(360.0)),
                node => shapes::turn(&mut node.module, clockwise),
            }
        }
        let what = shapes::nodes_label(scene, &turned, reader.as_ref())?;
        Some(format!("{what} turned"))
    });
}

/// What holds the ground at `at` with groundwork of its own, so a brush shapes nothing there:
/// the floor, way or building, by the path of its node in the scene.
fn ground_held(frame: &AreaFrame, at: Pos<Meters>) -> Option<String> {
    let (content, ground) = (&frame.content, &frame.area().heights);
    frame.picture.placed.iter().find_map(|placed| {
        let work = match &placed.module {
            LaidModule::Floor(floor) => floor.groundwork(content, ground),
            LaidModule::Building(building) => building.groundwork(content, ground),
            LaidModule::Way(way) => way.groundwork(content, &way.dry(|_| 0.0)),
            _ => return None,
        };
        work.iter()
            .any(|work| work.holds(at))
            .then(|| placed.origin.clone())
    })
}

/// What a brush is told over ground `holder` holds.
fn held_said(holder: &str) -> String {
    format!("{holder} holds this ground: move or reshape it to change the ground here")
}
