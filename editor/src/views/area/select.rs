use std::sync::Arc;

use engine::core::content::table_of;
use engine::core::math::{Pos, Rect};
use engine::core::units::{Meters, Storey};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaModule, sixteenth};
use ui::egui;
use ui::egui::Ui;

use super::flags::Flag;
use super::kinds::Armed;
use super::placement;
use super::{
    AreaDrag, AreaFrame, AreaSnapshot, AreaViewState, PickedInside, StagePress, automatic, carried,
    draw, gizmo, handles, pins, scene_tree,
};
use crate::app::Editor;
use crate::clipboard::{Clipboard, SceneClip};
use crate::doc::{DocModule, HeldPlace};
use crate::keymap::EditorKey;
use crate::project::RowSelection;

/// The modules of the scene of `bundle` the selection moves, in tree order: those selected and
/// what selected folders hold.
pub(super) fn selected_nodes(editor: &Editor, frame: &AreaSnapshot) -> Arc<[String]> {
    frame.picked(&frame.selected(editor)).modules.clone()
}

pub(super) fn select_input(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    frame: &AreaFrame,
    modifiers: egui::Modifiers,
) {
    let response = frame.response;
    let fine = frame.unsnapped;
    carried::settle(editor, view_key);
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(at) = ui.input(|i| i.pointer.press_origin())
        && handles::at(editor, frame, at).is_none()
        && let Some(drag) = gizmo::grasped(editor, view_key, frame, at)
    {
        set_drag(editor, view_key, drag);
        return;
    }
    if matches!(
        editor.views.area.view(view_key).drag,
        Some(AreaDrag::Scale { .. })
    ) && response.dragged_by(egui::PointerButton::Primary)
    {
        carried::follow(editor, view_key, frame, fine);
        return;
    }
    let Some(ground) = frame.pointer_ground else {
        if response.drag_stopped() {
            finish_select_drag(editor, view_key, frame, modifiers);
        }
        return;
    };
    let hit = || {
        (frame.pointer)
            .and_then(|pointer| frame.hit_screen(pointer))
            .or_else(|| frame.hit(ground))
    };
    if response.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
        editor.views.area.view_mut(view_key).press =
            ui.input(|i| i.pointer.press_origin()).and_then(|at| {
                let ground = frame.canvas.to_ground(at)?;
                Some(StagePress {
                    at,
                    ground,
                    hit: (frame.hit_screen(at).or_else(|| frame.hit(ground)))
                        .map(|node| frame.held(&node)),
                })
            });
    }
    if response.drag_started_by(egui::PointerButton::Primary) {
        let press = editor
            .views
            .area
            .view_mut(view_key)
            .press
            .take()
            .unwrap_or_else(|| StagePress {
                at: frame.pointer.unwrap_or_default(),
                ground,
                hit: hit().map(|node| frame.held(&node)),
            });
        start_select_drag(editor, view_key, frame, press);
        return;
    }
    if response.dragged_by(egui::PointerButton::Primary) {
        track_move(editor.views.area.view_mut(view_key), ground);
        carried::follow(editor, view_key, frame, fine);
        return;
    }
    if response.drag_stopped() {
        finish_select_drag(editor, view_key, frame, modifiers);
        return;
    }
    if response.double_clicked()
        && let Some(node) = hit()
    {
        open(editor, view_key, frame, &node, frame.pointer_ground);
        return;
    }
    if response.clicked() {
        let named = (frame.pointer).and_then(|at| handles::named_at(editor, view_key, frame, at));
        if let Some(node) = named {
            let parts = toggled(editor, frame, node, modifiers);
            frame.select(editor, parts);
            editor.views.area.view_mut(view_key).picked_point = None;
            return;
        }
        if let Some(pin) = pins::pin_at(editor, frame, frame.pointer.unwrap_or_default()) {
            frame.select(editor, Vec::new());
            let view = editor.views.area.view_mut(view_key);
            view.worked = None;
            view.copy_part = None;
            view.pin = Some(pin);
            return;
        }
        let screen = frame.pointer.unwrap_or_default();
        match handles::at(editor, frame, screen) {
            Some((_, handles::Handle::Point(index))) => {
                editor.views.area.view_mut(view_key).picked_point = Some(HeldPlace::new(index));
                return;
            }
            Some((node, handles::Handle::Add(after))) => {
                handles::add_at(editor, view_key, frame, &node, after);
                return;
            }
            Some((_, handles::Handle::Side(_))) => return,
            // A door or a window set in the middle of a room's side stands under that side's
            // handle: only a drag moves the side, so a click picks what is set there.
            Some((_, handles::Handle::RoomSide { .. })) | None => {}
        }
        editor.views.area.view_mut(view_key).picked_point = None;
        let fitting = handles::fitting_under(editor, frame, screen);
        let room = handles::room_under(editor, frame, ground);
        let view = editor.views.area.view_mut(view_key);
        view.pick_inside(None);
        if let Some((node, fitting)) = fitting {
            view.pick_inside(Some(PickedInside::Fitting(fitting.held())));
            frame.select(editor, vec![node]);
            return;
        }
        if let Some((node, _, room, _)) = room {
            view.pick_inside(Some(PickedInside::Room(HeldPlace::new(room))));
            frame.select(editor, vec![node]);
            return;
        }
        view.worked = None;
        view.pin = None;
        let part = view.copy_part.take();
        let plain = !EditorKey::ExtendSelection.held_among(modifiers)
            && !EditorKey::ToggleSelection.held_among(modifiers);
        match hit() {
            // A post stands on its line, and a plant in what strews it: a click on the prop itself
            // takes the prop.
            Some(node) if plain && let Some(prop) = automatic::prop_under(frame, &node, screen) => {
                automatic::pick(editor, view_key, frame, prop);
            }
            // A click on the copy that is selected already picks the part of it under the
            // pointer, so the first click takes the whole copy and the next one a part.
            Some(node) if plain && *selected_nodes(editor, frame) == [node.clone()] => {
                let picked = placement::part_at(editor, frame, &node, ground);
                editor.views.area.view_mut(view_key).copy_part =
                    picked.filter(|picked| part.as_ref() != Some(picked));
                let piece = frame.piece_at(&node, ground, frame.canvas.scale());
                editor.pick_piece(piece);
            }
            Some(node) => {
                let piece = frame.piece_at(&node, ground, frame.canvas.scale());
                let parts = toggled(editor, frame, node, modifiers);
                frame.select(editor, parts);
                editor.pick_piece(piece.filter(|_| plain));
            }
            None if plain => {
                let table = table_of(&frame.bundle).unwrap_or_default();
                editor.select(RowSelection::row(table, &frame.bundle));
                automatic::click(editor, view_key, frame);
            }
            None => {}
        }
    }
}

/// What a box over `rect` takes, and how many it passes over because they're hidden.
fn contained(frame: &AreaFrame, rect: Rect<Meters>) -> (Vec<String>, Skipped) {
    let mut skipped = Skipped::default();
    let mut taken: Vec<DocModule> = frame
        .placed_within(rect)
        .filter(|module| {
            super::is_selectable(module.module)
                && frame
                    .bounds_of(*module)
                    .is_some_and(|bounds| rect.contains_rect(&bounds))
        })
        .collect();
    taken.sort_by_key(|module| module.id);
    let taken = taken
        .into_iter()
        .filter(|module| skipped.passes(frame.flags.row(module.pointer)))
        .map(|module| module.pointer.to_owned())
        .collect();
    (taken, skipped)
}

/// Opens what stands at `node`, as a double click or the confirm key does: a building is gone
/// inside of, on the storey over `at` where that is known, else its lowest; a copy of a saved
/// group opens the group's page; a warp is gone through; anything else opens the page of the
/// file it is made of.
pub(super) fn open(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    node: &str,
    at: Option<Pos<Meters>>,
) {
    if let Some((_, (area, to))) = super::menu::warp_of(frame, node) {
        super::run_action(editor, frame, super::AreaAction::GoTo(area, to));
        return;
    }
    let Some(module) = frame.module(node) else {
        return;
    };
    match module {
        AreaModule::Building(_) => {
            let storey = at.map(|at| draw::storey_under(frame, at));
            go_inside(editor, view_key, frame, node, storey);
        }
        AreaModule::Group(copy) => {
            if let Some(group) = frame.reader.path_of(copy.based_on) {
                let group = group.to_owned();
                super::run_action(editor, frame, super::AreaAction::OpenSavedGroup(group));
            }
        }
        module => {
            if let Some(Armed::File(path) | Armed::Harvest(path)) =
                Armed::of_module(module, &frame.reader)
            {
                editor.open_path(&path);
            }
        }
    }
}

/// Goes inside the building at `node`, on `storey` where it has that one, else on its lowest.
pub(super) fn go_inside(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    node: &str,
    storey: Option<Storey>,
) {
    let Some(AreaModule::Building(building)) = frame.module(node) else {
        return;
    };
    let top = building.storeys.len().saturating_sub(1);
    let storey = storey.map_or(0, Storey::index).min(top);
    let view = editor.views.area.view_mut(view_key);
    view.inside = Some(super::Inside {
        building: frame.held(node),
        storey: Storey(u8::try_from(storey).unwrap_or(u8::MAX)),
        picked: None,
    });
    editor.unselect_parts();
}

fn start_select_drag(editor: &mut Editor, view_key: &str, frame: &AreaFrame, press: StagePress) {
    let StagePress { at, ground, hit } = press;
    let hit = hit.and_then(|node| frame.place_of(editor, &node));
    if handles::named_at(editor, view_key, frame, at).is_some() {
        editor.pick_piece(None);
        set_drag(
            editor,
            view_key,
            AreaDrag::Move {
                from: ground,
                moved: false,
                along: None,
            },
        );
        return;
    }
    if let Some(pin) = pins::pin_at(editor, frame, at) {
        set_drag(
            editor,
            view_key,
            match pin {
                pins::PinHit::InitialSpawn => AreaDrag::InitialSpawn,
                pins::PinHit::Place(place) => AreaDrag::Pin(place),
                pins::PinHit::Slot(slot) => AreaDrag::Slot(slot),
            },
        );
        return;
    }
    if let Some((node, handle)) = handles::at(editor, frame, at) {
        let view = editor.views.area.view_mut(view_key);
        view.picked_point = match handle {
            handles::Handle::Point(index) => Some(HeldPlace::new(index)),
            _ => None,
        };
        view.drag = Some(AreaDrag::Handle {
            node: frame.held(&node),
            handle,
            from: ground,
        });
        return;
    }
    let in_folder_box = frame
        .picked(&frame.selected(editor))
        .folder
        .as_ref()
        .is_some_and(|(bounds, _)| bounds.contains(ground));
    let hit = match hit {
        None if in_folder_box => {
            set_drag(
                editor,
                view_key,
                AreaDrag::Move {
                    from: ground,
                    moved: false,
                    along: None,
                },
            );
            return;
        }
        hit => hit,
    };
    match hit {
        Some(node) => {
            if !selected_nodes(editor, frame).contains(&node) {
                frame.select(editor, vec![node]);
            }
            set_drag(
                editor,
                view_key,
                AreaDrag::Move {
                    from: ground,
                    moved: false,
                    along: None,
                },
            );
        }
        None => set_drag(editor, view_key, AreaDrag::Box { from: ground }),
    }
}

fn set_drag(editor: &mut Editor, view_key: &str, drag: AreaDrag) {
    editor.views.area.view_mut(view_key).drag = Some(drag);
}

pub(super) fn track_move(view: &mut AreaViewState, ground: Pos<Meters>) {
    if let Some(AreaDrag::Move { from, moved, .. }) = view.drag.as_mut()
        && (ground.x - from.x).abs() + (ground.y - from.y).abs() > 0.25
    {
        *moved = true;
    }
}

pub(super) fn toggled(
    editor: &Editor,
    frame: &AreaSnapshot,
    part: String,
    modifiers: egui::Modifiers,
) -> Vec<String> {
    let toggle = EditorKey::ToggleSelection.held_among(modifiers);
    let extend = EditorKey::ExtendSelection.held_among(modifiers);
    let mut parts = kept_parts(editor, frame, extend || toggle);
    if toggle && parts.contains(&part) {
        parts.retain(|p| *p != part);
    } else if !parts.contains(&part) {
        parts.push(part);
    }
    parts
}

pub(super) fn boxed(
    editor: &Editor,
    frame: &AreaSnapshot,
    hits: impl Iterator<Item = String>,
    modifiers: egui::Modifiers,
) -> Vec<String> {
    let takes_out = EditorKey::ToggleSelection.held_among(modifiers);
    let adds = EditorKey::ExtendSelection.held_among(modifiers);
    let mut parts = kept_parts(editor, frame, adds || takes_out);
    if takes_out {
        let gone: Vec<String> = hits.collect();
        parts.retain(|part| !gone.contains(part));
        return parts;
    }
    for part in hits {
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts
}

/// The nodes of the scene selected, in the order they were, where the selection is to `keep` them.
fn kept_parts(editor: &Editor, frame: &AreaSnapshot, keep: bool) -> Vec<String> {
    if keep && editor.selection.keys.as_slice() == [frame.bundle.as_str()] {
        frame.selected_in_order(editor)
    } else {
        Vec::new()
    }
}

fn finish_select_drag(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    modifiers: egui::Modifiers,
) {
    // The key ends the pointer's drag as letting go does, but what it held is to be dropped.
    if (frame.response.ctx).input(|input| EditorKey::Cancel.pressed(input)) {
        return;
    }
    let fine = frame.unsnapped;
    if let Some(
        AreaDrag::Handle { .. }
        | AreaDrag::Move { .. }
        | AreaDrag::Turn { .. }
        | AreaDrag::Scale { .. },
    ) = &editor.views.area.view(view_key).drag
    {
        carried::finish(editor, view_key, frame, fine);
        return;
    }
    let Some(drag) = editor.views.area.view_mut(view_key).drag.take() else {
        return;
    };
    let Some(ground) = frame.drag_ground() else {
        return;
    };
    match drag {
        AreaDrag::Box { from } => {
            let rect = Rect::from_points([from, ground]);
            let (hits, skipped) = contained(frame, rect);
            let count = hits.len();
            let parts = boxed(editor, frame, hits.into_iter(), modifiers);
            frame.select(editor, parts);
            if !EditorKey::ToggleSelection.held_among(modifiers) {
                skipped.tell(editor, view_key, count);
            }
        }
        AreaDrag::Handle { .. }
        | AreaDrag::Move { .. }
        | AreaDrag::Turn { .. }
        | AreaDrag::Scale { .. } => {}
        AreaDrag::Pin(place) => {
            let at = crate::views::snap(ground, fine);
            pins::move_pin(editor, frame, &place, at);
        }
        AreaDrag::InitialSpawn => {
            let at = crate::views::snap(ground, fine);
            pins::set_spawn(editor, &frame.bundle, at);
        }
        AreaDrag::Slot(slot) => {
            let at = crate::views::snap(ground, fine);
            pins::move_slot(editor, frame, slot, at);
        }
    }
}

pub(super) fn snapped_delta(from: Pos<Meters>, to: Pos<Meters>, fine: bool) -> (f64, f64) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    if fine {
        (sixteenth(dx), sixteenth(dy))
    } else {
        ((dx * 2.0).round() / 2.0, (dy * 2.0).round() / 2.0)
    }
}

pub(crate) fn copy_selection(editor: &mut Editor, frame: &AreaSnapshot) {
    frame.once_selected(editor, |editor, frame| {
        let ids = frame.selected_in_order(editor);
        scene_tree::copy_rows(editor, frame, &ids);
    });
}

/// Picks up what was copied as a card, to be laid where a click puts it.
pub fn pick_up_copied(editor: &mut Editor, view_key: &str) {
    let Some(clip) = editor
        .clipboard
        .as_ref()
        .and_then(Clipboard::scene)
        .cloned()
    else {
        editor.warn("Nothing copied");
        return;
    };
    let Some(nodes) = pasted(editor, &clip) else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    view.let_go();
    view.drawing.arm_copied(nodes.into());
}

/// Lays what was copied round `at`, as its card laid by a click there does, and puts the card
/// down again.
pub(super) fn paste_here(editor: &mut Editor, view_key: &str, frame: &AreaFrame, at: Pos<Meters>) {
    let held = editor.views.area.view(view_key).drawing.armed().cloned();
    pick_up_copied(editor, view_key);
    if editor.views.area.view(view_key).drawing.armed() != Some(&Armed::Copied) {
        return;
    }
    let kind = super::kinds::Kind::Group(super::kinds::GroupCard::Copied);
    let mut gesture = draw::Gesture::click(kind.click(), at);
    gesture.across = frame.canvas.across();
    draw::lay(editor, view_key, frame, &kind, &gesture);
    let view = editor.views.area.view_mut(view_key);
    match held {
        Some(held) => view.drawing.arm(held),
        None => view.select_mode(),
    }
}

/// The nodes of `clip` read among the files there are now.
pub(super) fn pasted(editor: &mut Editor, clip: &SceneClip) -> Option<Vec<SceneNode>> {
    let reader = editor.reader()?;
    match clip.nodes.read(&reader) {
        Ok(read) => Some(read),
        Err(problems) => {
            let said = problems
                .first()
                .map(|(pointer, problem)| format!("{pointer}: {problem}"))
                .unwrap_or_default();
            editor.warn(format!("What was copied doesn't read any more: {said}"));
            None
        }
    }
}

pub(crate) fn duplicate_selection(editor: &mut Editor, frame: &AreaSnapshot) {
    frame.once_selected(editor, |editor, frame| {
        let ids = frame.selected_in_order(editor);
        scene_tree::duplicate_rows(editor, frame, &ids);
    });
}

pub(crate) fn delete_selection(editor: &mut Editor, frame: &AreaSnapshot) {
    frame.once_selected(editor, |editor, frame| {
        let ids = frame.selected_in_order(editor);
        scene_tree::delete_rows(editor, frame, &ids);
    });
}

/// Selects every module of the scene the map lets the pointer at, or inside a building what
/// stands on the storey worked on within it, passing over what is hidden.
pub(crate) fn select_all(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let mut skipped = Skipped::default();
    let within = frame.inside(editor).and_then(|inside| {
        let bounds = frame.module_bounds(&inside.building)?;
        Some((bounds, inside.storey))
    });
    let parts: Vec<String> = (frame.doc.modules())
        .filter(|module| super::is_selectable(module.module))
        .filter(|module| match within {
            Some((bounds, storey)) => {
                storey_of(module.module) == Some(storey)
                    && (frame.bounds_of(*module)).is_some_and(|held| bounds.contains_rect(&held))
            }
            None => true,
        })
        .filter(|module| skipped.passes(frame.flags.row(module.pointer)))
        .map(|module| module.pointer.to_owned())
        .collect();
    let count = parts.len();
    frame.select(editor, parts);
    skipped.tell(editor, view_key, count);
}

/// The storey `module` stands on, where it says one.
fn storey_of(module: &AreaModule) -> Option<Storey> {
    match module {
        AreaModule::Thing(thing) => Some(thing.storey),
        AreaModule::Life(life) => Some(life.storey),
        AreaModule::Floor(floor) => Some(floor.storey),
        _ => None,
    }
}

/// What a selection over many modules passed over.
#[derive(Default)]
struct Skipped {
    hidden: usize,
}

impl Skipped {
    fn passes(&mut self, flag: Flag) -> bool {
        self.hidden += usize::from(flag.on());
        !flag.on()
    }

    /// Says in the readout what the selection passed over, until the next one.
    fn tell(&self, editor: &mut Editor, view_key: &str, selected: usize) {
        editor.views.area.view_mut(view_key).readout.skipped = (self.hidden > 0)
            .then(|| format!("Selected {selected}, {} hidden skipped", self.hidden));
    }
}
