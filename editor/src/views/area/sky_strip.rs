//! The sky strip over the stage: whether the stage selects or draws, the hour and the weather
//! it is shown under, the storey worked on, the overlays, and how many problems the area has.

use engine::core::units::Storey;
use engine::systems::area::landform::{LandDef, LandId};
use ui::controls::KeyHint;
use ui::egui::{self, Align, Layout, Rect as ERect, Ui, Vec2};
use ui::keys::KeyCap;
use ui::{chip, controls, menu, theme};

use super::land::{self, LandAction};
use super::resize::ResizeDialog;
use super::{AreaOverlay, hour, nodes, problems, tools};
use crate::app::{BottomTab, Editor};
use crate::keymap::EditorKey;
use crate::modal::ModalDialog;
use crate::tabs::file_title;

/// Shows the strip along the top of `canvas`: how far down it reaches.
pub(super) fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str, canvas: ERect) -> f32 {
    hour::advance(editor, ui);
    let Some(snapshot) = super::AreaSnapshot::for_view(editor, view_key) else {
        return canvas.top();
    };
    let room = ERect::from_min_max(
        canvas.min + Vec2::new(8.0, 8.0),
        canvas.max - Vec2::new(8.0, 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(room)
            .layout(Layout::top_down(Align::Min)),
    );
    let top_storey = snapshot.area_id().map(|_| tools::top_storey_of(&snapshot));
    let spells: Vec<String> = snapshot
        .area_id()
        .map(|_| {
            snapshot
                .area()
                .climate
                .spells
                .iter()
                .map(|spell| spell.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let problems = problems::in_bundle(editor, &snapshot.bundle).len();
    let block_lights = (editor.views.area.hover.as_ref())
        .filter(|hover| hover.area == snapshot.bundle && snapshot.area_id().is_some())
        .map(|hover| snapshot.area().lights_on_block(hover.ground));
    let shown = ui::slip::show(&mut child, |ui| {
        ui.set_max_width(room.width() - 2.0 * ui::slip::frame().total_margin().sum().x);
        ui.horizontal_wrapped(|ui| {
            modes(editor, ui, view_key);
            ui.separator();
            if hour::has_cycle(editor) {
                let said = hour::said(&editor.views.area.day);
                menu::button(ui, said, |ui| hour::menu(editor, ui));
            }
            let view = editor.views.area.view_mut(view_key);
            if !spells.is_empty() {
                let held = view
                    .shown_spell
                    .and_then(|spell| spells.get(spell))
                    .map_or("as the climate rolls", String::as_str);
                menu::button(ui, format!("Weather · {held}"), |ui| {
                    if menu::entry(ui, "As the climate rolls").clicked() {
                        view.shown_spell = None;
                    }
                    for (index, spell) in spells.iter().enumerate() {
                        if menu::entry(ui, spell).clicked() {
                            view.shown_spell = Some(index);
                        }
                    }
                });
            }
            if let Some(top) = top_storey {
                view.storey = Storey(view.storey.0.min(top.0));
                menu::button(ui, format!("Storey · {}", storey_said(view.storey)), |ui| {
                    for storey in (0..=top.0).rev().map(Storey) {
                        if menu::entry(ui, storey_said(storey)).clicked() {
                            view.storey = storey;
                        }
                    }
                    ui.separator();
                    controls::key_hint_text(ui, &EditorKey::StoreyUp.cap(), "up a storey");
                    controls::key_hint_text(ui, &EditorKey::StoreyDown.cap(), "down a storey");
                });
            }
            ui.separator();
            for (overlay, name, key) in [
                (AreaOverlay::Walk, "Walk", EditorKey::WalkOverlay),
                (AreaOverlay::Flow, "Flow", EditorKey::FlowOverlay),
                (AreaOverlay::Automatic, "Automatic", EditorKey::AutomaticOverlay),
            ] {
                if chip::toggle(ui, name, view.overlays.contains(&overlay))
                    .on_hover_text(format!("{name} overlay ({})", key.name()))
                    .clicked()
                {
                    view.toggle(overlay);
                }
            }
            ui.separator();
            if let Some(block) = &block_lights {
                let ink = if block.over() {
                    theme::DANGER
                } else {
                    theme::MUTED
                };
                chip::colored(
                    ui,
                    format!("Lights · {} of {}", block.lights.len(), block.most),
                    theme::RAISED,
                    ink,
                )
                .on_hover_text("The lights on the block of ground under the pointer, against the most it may hold");
            }
            let said = format!("{problems} problem{}", ui::words::plural(problems));
            let ink = if problems == 0 {
                theme::MUTED
            } else {
                theme::DANGER
            };
            if chip::colored(ui, said, theme::RAISED, ink)
                .on_hover_text("What the game refuses about this area, in Output")
                .clicked()
            {
                editor.bottom_tab = BottomTab::Output;
            }
        });
    });
    crate::shown::cover(ui.ctx(), shown.response.rect);
    let day = &mut editor.views.area.day;
    day.point(shown.response.contains_pointer());
    if day.pointed() && ui.input_mut(|input| EditorKey::PlayDay.consume(input)) {
        day.toggle_play();
    }
    shown.response.rect.bottom()
}

/// Select and Draw: the stage draws while a kind is armed, and selects otherwise.
fn modes(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let draws = editor.views.area.view(view_key).draws();
    if chip::mode(ui, "Select", !draws)
        .on_hover_text(format!(
            "Select, move and edit what stands ({})",
            EditorKey::SelectTool.name()
        ))
        .clicked()
    {
        editor.views.area.view_mut(view_key).select_mode();
    }
    if chip::mode(ui, "Draw", draws)
        .on_hover_text("Arm a kind in the catalogue or on the hotbar to draw it")
        .clicked()
        && !draws
    {
        editor.bottom_tab = BottomTab::Catalogue;
    }
}

/// A storey as a designer names it.
fn storey_said(storey: Storey) -> String {
    match storey.0 {
        0 => "ground".to_owned(),
        1 => "1st up".to_owned(),
        2 => "2nd up".to_owned(),
        3 => "3rd up".to_owned(),
        up => format!("{up}th up"),
    }
}

/// On an area that is nothing but empty ground: what it is, and the two ways to start.
pub(super) fn empty_ground(editor: &mut Editor, ui: &mut Ui, view_key: &str, canvas: ERect) {
    let Some(snapshot) = super::AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    let nodes::SceneBundle::Area(area) = snapshot.doc.bundle() else {
        return;
    };
    let view = editor.views.area.view(view_key);
    if !snapshot.nodes().is_empty() || area.land.is_some() || view.draws() || view.laying() {
        return;
    }
    let recipes: Vec<(LandId, String)> = snapshot
        .reader
        .paths_of::<LandDef>()
        .iter()
        .filter_map(|path| Some((snapshot.reader.id_of::<LandDef>(path)?, path.clone())))
        .collect();
    let (size, ground) = (area.size(), area.size);
    let at = ERect::from_center_size(canvas.center(), Vec2::new(360.0, 110.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(at)
            .layout(Layout::top_down(Align::Min)),
    );
    let (mut generate, mut resize) = (None, false);
    ui::slip::show(&mut child, |ui| {
        ui.label(theme::strong(format!(
            "This area is empty ground, {} × {} m.",
            size.width, size.height
        )));
        ui.label(theme::muted(
            "Pick a kind below and draw, or start from land.",
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            menu::button(ui, "Generate land from a recipe", |ui| {
                for (recipe, path) in &recipes {
                    if menu::entry(ui, file_title(path)).clicked() {
                        generate = Some(*recipe);
                    }
                }
                if recipes.is_empty() {
                    ui.label(
                        theme::muted("This game has no land recipe yet: the Land shelf makes one.")
                            .size(12.5),
                    );
                }
            });
            resize = controls::button(ui, "Resize…").clicked();
        });
    });
    if let Some(recipe) = generate {
        land::act(editor, view_key, LandAction::Generate(recipe));
    }
    if resize {
        editor
            .dialogs
            .push(ModalDialog::Resize(ResizeDialog::for_bundle(
                &snapshot.bundle,
                ground,
            )));
    }
}

/// The keys of the stage that arm and disarm, along its bottom while it takes them.
pub(super) fn key_hints(editor: &Editor, ui: &mut Ui, view_key: &str, canvas: ERect) {
    let draws = editor.views.area.view(view_key).draws();
    let slots = !super::catalogue::hotbar(editor).is_empty();
    let digits = KeyCap::text("1–9");
    let (arm, select, search) = (
        EditorKey::ArmUnderPointer.cap(),
        EditorKey::SelectTool.cap(),
        EditorKey::SearchCatalogue.cap(),
    );
    let mut hints = Vec::new();
    if slots {
        hints.push(KeyHint {
            keys: &digits,
            does: "hotbar",
        });
    }
    hints.push(KeyHint {
        keys: &arm,
        does: "arm what is under the pointer",
    });
    if draws {
        hints.push(KeyHint {
            keys: &select,
            does: "select",
        });
    }
    hints.push(KeyHint {
        keys: &search,
        does: "search",
    });
    let room = ERect::from_min_max(
        egui::pos2(
            canvas.min.x + 8.0,
            canvas.max.y - 8.0 - controls::HINT_LINE_HEIGHT - 12.0,
        ),
        canvas.max - Vec2::new(8.0, 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(room)
            .layout(Layout::bottom_up(Align::Min)),
    );
    ui::slip::show(&mut child, |ui| {
        ui.set_width(ui.available_width().min(520.0));
        controls::hint_line(ui, &hints, None);
    });
}
