use ui::egui;

use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::AreaModule;
use engine::systems::area::Place;
use ui::egui::{Pos2, RichText, Ui};
use ui::menu;

use super::select::start_paste;
use super::{AreaAction, AreaFrame, AreaViewState, nodes, pick, pins, placement};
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
    let selected = super::selected_parts(editor, &frame.bundle);
    egui::Popup::new(
        id,
        ui.ctx().clone(),
        egui::PopupAnchor::Position(at),
        ui.layer_id(),
    )
    .open_memory(None)
    .show(|ui| {
        ui.set_min_width(220.0);
        let spot = crate::views::snap(ground, false);
        ui.label(RichText::new(format!("{}, {} m", spot.x, spot.y)).weak());
        let character = play::played_name(editor);
        let in_area = frame.area_id().is_some();
        if in_area
            && ui
                .add(widgets::shortcut_button(
                    format!("Play here as {character}"),
                    EditorKey::PlayHere,
                ))
                .clicked()
        {
            action = Some(MenuAction::PlayHere);
            ui.close();
        }
        ui.add_enabled_ui(in_area, |ui| {
            ui.menu_button("Play here as…", |ui| {
                for other in play::test_characters(editor) {
                    if menu::entry(
                        ui,
                        format!("{} · level {} · {}", other.key, other.level, other.area),
                    )
                    .clicked()
                    {
                        action = Some(MenuAction::PlayHereAs(other.key));
                        ui.close();
                    }
                }
            })
        });
        if ui
            .add(widgets::shortcut_button(
                "Play from its own start",
                EditorKey::PlayFromStart,
            ))
            .clicked()
        {
            action = Some(MenuAction::PlayFromStart);
            ui.close();
        }
        ui.separator();
        if in_area && menu::entry(ui, "Set the game's spawn here").clicked() {
            action = Some(MenuAction::SetSpawn);
            ui.close();
        }
        if in_area
            && menu::entry(
                ui,
                format!("Listen here ({} click)", EditorKey::Listen.name()),
            )
            .clicked()
        {
            action = Some(MenuAction::Listen);
            ui.close();
        }
        if !selected.is_empty() {
            ui.separator();
            ui.label(RichText::new(format!("{} selected", selected.len())).strong());
            if ui
                .add(widgets::shortcut_button("Copy", EditorKey::Copy))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::Copy));
                ui.close();
            }
            if ui
                .add(widgets::shortcut_button("Duplicate", EditorKey::Duplicate))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::Duplicate));
                ui.close();
            }
            if ui
                .add(widgets::shortcut_button(
                    "Save for reuse…",
                    EditorKey::SaveForReuse,
                ))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::SaveForReuse));
                ui.close();
            }
            if selected.len() == 1 {
                let node = selected.iter().next().cloned().unwrap_or_default();
                if let Some(module) = frame.module(&node) {
                    if let AreaModule::Group(_) = module {
                        if ui
                            .add(widgets::shortcut_button(
                                "Change the group in place",
                                EditorKey::Confirm,
                            ))
                            .clicked()
                        {
                            action = Some(MenuAction::EditInPlace(node.clone()));
                            ui.close();
                        }
                        if menu::entry(ui, "Make it stand alone").clicked() {
                            action = Some(MenuAction::Area(AreaAction::Unpack(node.clone())));
                            ui.close();
                        }
                        if menu::entry(ui, "Replace with…").clicked() {
                            action = Some(MenuAction::Area(AreaAction::Replace(node.clone())));
                            ui.close();
                        }
                    }
                    if matches!(module, AreaModule::Thing(_))
                        && menu::entry(ui, "Return door…").clicked()
                    {
                        action = Some(MenuAction::Area(AreaAction::ReturnDoor(node.clone())));
                        ui.close();
                    }
                }
            }
            if ui
                .add(widgets::shortcut_button("Delete", EditorKey::Delete))
                .clicked()
            {
                action = Some(MenuAction::Area(AreaAction::Delete));
                ui.close();
            }
        }
        if editor.clipboard.is_some()
            && ui
                .add(widgets::shortcut_button("Paste here", EditorKey::Paste))
                .clicked()
        {
            action = Some(MenuAction::Paste);
            ui.close();
        }
    });
    let Some(action) = action else {
        return;
    };
    match action {
        MenuAction::PlayHere => {
            if let Some(area) = frame.area_id() {
                let place = Place::ground(area, crate::views::snap(ground, false));
                play::start(editor, Some(place));
            }
        }
        MenuAction::PlayHereAs(character) => {
            if let Some(area) = frame.area_id() {
                let place = Place::ground(area, crate::views::snap(ground, false));
                play::play_as(editor, Some(character), Some(place));
            }
        }
        MenuAction::PlayFromStart => play::start(editor, None),
        MenuAction::SetSpawn => {
            pins::set_spawn(editor, &frame.bundle, crate::views::snap(ground, false))
        }
        MenuAction::Listen => {
            let view = editor.views.area.view_mut(view_key);
            view.listener = Some(ground);
            let storey = view.storey;
            pick::listen(editor, frame, ground, storey);
        }
        MenuAction::Paste => start_paste(editor, view_key),
        MenuAction::EditInPlace(node) => placement::edit_in_place(editor, view_key, frame, &node),
        MenuAction::Area(action) => super::run_action(editor, frame, action),
    }
}

pub(super) enum MenuAction {
    PlayHere,
    /// As the test character at this path.
    PlayHereAs(String),
    PlayFromStart,
    SetSpawn,
    Listen,
    Paste,
    EditInPlace(String),
    Area(AreaAction),
}
