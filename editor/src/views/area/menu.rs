//! The menu of the stage, at a right click or the menu key. Top to bottom, a row showing only
//! where it does something.

use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::{AreaModule, Place};
use ui::egui::{self, Pos2, Ui};
use ui::menu;

use super::scene_tree::SceneAction;
use super::{AreaAction, AreaFrame, AreaSnapshot, AreaViewState, nodes, pins, warps};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::play;
use crate::widgets;

#[derive(Clone, Copy)]
pub struct AreaMenuAnchor {
    pub at: Pos2,
    pub ground: Pos<Meters>,
}

pub(super) fn context_menu_at(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let Some(ground) = frame.pointer_ground else {
        return;
    };
    let view = editor.views.area.view_mut(view_key);
    view.drag.take();
    let selecting = !view.draws();
    if selecting
        && let Some(hit) = frame.hit(ground)
        && !super::selected_parts(editor, &frame.bundle).contains(&hit)
    {
        nodes::select(editor, &frame.bundle, vec![hit]);
    }
    let view = editor.views.area.view_mut(view_key);
    open_menu(
        &frame.response.ctx,
        view,
        view_key,
        frame.pointer.unwrap_or(frame.canvas.screen.center()),
        ground,
    );
}

pub(super) fn open_menu(
    ctx: &egui::Context,
    view: &mut AreaViewState,
    view_key: &str,
    at: Pos2,
    ground: Pos<Meters>,
) {
    egui::Popup::open_id(ctx, menu_id(view_key));
    view.menu = Some(AreaMenuAnchor { at, ground });
}

fn menu_id(view_key: &str) -> egui::Id {
    egui::Id::new((view_key, "context"))
}

/// What a row of the menu asks for.
enum MenuAction {
    PlayHere,
    MoreOfThis,
    GoTo,
    GoInside(String),
    Scene(SceneAction),
    Area(AreaAction),
    Cut,
    PasteHere,
    SetStart,
    ImportHeights,
}

pub(super) fn show_menu(ui: &mut Ui, editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let id = menu_id(view_key);
    if !egui::Popup::is_id_open(ui.ctx(), id) {
        return;
    }
    let Some(AreaMenuAnchor { at, ground }) = editor
        .views
        .area
        .views
        .get(view_key)
        .and_then(|view| view.menu)
    else {
        return;
    };
    let mut action: Option<MenuAction> = None;
    let mut selected: Vec<String> = super::selected_parts(editor, &frame.bundle)
        .into_iter()
        .collect();
    nodes::sort_in_scene_order(&mut selected);
    let one = match selected.as_slice() {
        [node] => Some(node.clone()),
        _ => None,
    };
    let node_of = |pointer: &String| nodes::node(frame.nodes(), pointer);
    let module = one.as_ref().and_then(|node| frame.module(node));
    let in_area = frame.area_id().is_some();
    let under = frame.hit(ground).is_some() || in_area;
    let group = one
        .as_ref()
        .and_then(node_of)
        .filter(|node| nodes::is_group(node));
    let door = (one.as_ref()).and_then(|node| door_of(frame, node));
    egui::Popup::new(
        id,
        ui.ctx().clone(),
        egui::PopupAnchor::Position(at),
        ui.layer_id(),
    )
    .open_memory(None)
    .show(|ui| {
        ui.set_min_width(220.0);
        if in_area {
            let said = format!("Play here as {}", play::played_name(editor));
            let entry = widgets::shortcut_button(said, EditorKey::PlayHere);
            if play::plays(editor, ui, |ui| ui.add(entry)).clicked() {
                action = Some(MenuAction::PlayHere);
                ui.close();
            }
        }
        let mut row = |ui: &mut Ui, said: &str, key: Option<EditorKey>, does: MenuAction| {
            let clicked = match key {
                Some(key) => ui.add(widgets::shortcut_button(said, key)).clicked(),
                None => menu::entry(ui, said).clicked(),
            };
            if clicked {
                action = Some(does);
                ui.close();
            }
        };
        if under {
            row(
                ui,
                "More of this",
                Some(EditorKey::ArmUnderPointer),
                MenuAction::MoreOfThis,
            );
        }
        row(
            ui,
            "Go to",
            Some(EditorKey::FrameSelection),
            MenuAction::GoTo,
        );
        if let (Some(node), Some(AreaModule::Building(_))) = (&one, module) {
            row(ui, "Go inside", None, MenuAction::GoInside(node.clone()));
        }
        if let Some((node, to)) = &door {
            let (area, at) = to.clone();
            row(
                ui,
                "Go through",
                None,
                MenuAction::Area(AreaAction::GoTo(area, at)),
            );
            let leads_back = (editor.project.as_ref())
                .is_none_or(|project| warps::has_way_back(project, &frame.bundle, &to.0));
            if !leads_back {
                row(
                    ui,
                    "Make the door back",
                    None,
                    MenuAction::Area(AreaAction::ReturnDoor(node.clone())),
                );
            }
        }
        if !selected.is_empty() {
            ui.separator();
            match &group {
                Some(_) => row(
                    ui,
                    "Ungroup",
                    None,
                    MenuAction::Scene(SceneAction::Ungroup(selected.clone())),
                ),
                None => row(
                    ui,
                    "Group",
                    Some(EditorKey::Group),
                    MenuAction::Scene(SceneAction::Group(selected.clone())),
                ),
            }
            row(
                ui,
                "Save for reuse…",
                None,
                MenuAction::Area(AreaAction::SaveForReuse),
            );
            if let (Some(node), Some(AreaModule::Group(copy))) = (&one, module)
                && !copy.own.is_empty()
            {
                row(
                    ui,
                    "Change for every copy",
                    None,
                    MenuAction::Area(AreaAction::ChangeForEveryCopy(node.clone())),
                );
            }
            if let (Some(node), Some(AreaModule::Place(place))) = (&one, module)
                && place.scatter.is_some()
            {
                row(
                    ui,
                    "Make separate things",
                    None,
                    MenuAction::Area(AreaAction::MakeSeparate(node.clone())),
                );
            }
            ui.separator();
            row(ui, "Cut", Some(EditorKey::Cut), MenuAction::Cut);
            row(
                ui,
                "Copy",
                Some(EditorKey::Copy),
                MenuAction::Area(AreaAction::Copy),
            );
            row(
                ui,
                "Duplicate",
                Some(EditorKey::Duplicate),
                MenuAction::Area(AreaAction::Duplicate),
            );
            row(
                ui,
                "Delete",
                Some(EditorKey::Delete),
                MenuAction::Area(AreaAction::Delete),
            );
        }
        if editor.clipboard.is_some() {
            row(
                ui,
                "Paste here",
                Some(EditorKey::Paste),
                MenuAction::PasteHere,
            );
        }
        if in_area {
            ui.separator();
            row(ui, "Set the game's start here", None, MenuAction::SetStart);
            if selected.is_empty() {
                row(
                    ui,
                    "Start ground from a heightmap…",
                    None,
                    MenuAction::ImportHeights,
                );
            }
        }
    });
    let Some(action) = action else {
        return;
    };
    let spot = crate::views::snap(ground, false);
    match action {
        MenuAction::PlayHere => {
            if let Some(area) = frame.area_id() {
                play::start(editor, Some(Place::ground(area, spot)));
            }
        }
        MenuAction::MoreOfThis => super::tools::pick_up_at(editor, view_key, frame, ground),
        MenuAction::GoTo => super::tools::frame_selection(editor, view_key, frame),
        MenuAction::GoInside(node) => {
            super::select::go_inside(editor, view_key, frame, &node, None)
        }
        MenuAction::Scene(action) => super::panel::act(editor, view_key, frame, action),
        MenuAction::Area(action) => super::run_action(editor, frame, action),
        MenuAction::Cut => {
            super::select::copy_selection(editor, frame);
            super::select::delete_selection(editor, frame);
        }
        MenuAction::PasteHere => super::select::paste_here(editor, view_key, frame, spot),
        MenuAction::SetStart => pins::set_spawn(editor, &frame.bundle, spot),
        MenuAction::ImportHeights => super::height_import::ask(editor, &frame.bundle, Some(ground)),
    }
}

/// The door the row at `node` is, or holds as a group: where its place is written, and the area
/// and the spot it leads to.
pub(super) fn door_of(frame: &AreaSnapshot, node: &str) -> Option<(String, (String, Pos<Meters>))> {
    let leads = |pointer: &str| {
        let module = frame.module(pointer)?;
        let to = warps::warp_destinations(&module.behaviour()?, frame.reader.as_ref());
        Some((pointer.to_owned(), to.into_iter().next()?))
    };
    leads(node).or_else(|| {
        let group = nodes::node(frame.nodes(), node).filter(|node| nodes::is_group(node))?;
        (0..group.children().len()).find_map(|index| leads(&nodes::child(node, index)))
    })
}
