//! The strip over the stage, one row: the tool in hand or the card held, whether things snap, the building the stage
//! is inside of with its storeys, the hour and weather the picture is seen at, what *Show* paints
//! over it, whether it is listened to, and the button that looks straight down.

use engine::core::units::Storey;
use engine::systems::area::AreaModule;
use strum::VariantArray;
use ui::egui::{self, Align, Layout, Ui, Vec2};
use ui::fitted::FittedRow;
use ui::glyph::Mark;
use ui::{chip, controls, theme};

use super::gizmo::StageTool;
use super::kinds::Kind;
use super::show::{self, ShowTick};
use super::{AreaSnapshot, Inside, catalogue, height_import, hour};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::shown::{self, ShownControl};
use crate::views::snapping;

/// How high the strip stands over the stage.
pub const HEIGHT: f32 = 40.0;
const GAP: f32 = 4.0;

/// Tells the probe of a control of the strip.
pub(super) fn told(ui: &Ui, name: &str, response: &egui::Response, on: bool) {
    shown::stage_strip(ui.ctx(), |strip| {
        strip.controls.push(ShownControl {
            name: name.to_owned(),
            rect: response.rect,
            on,
        });
    });
}

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    hour::advance(editor, ui);
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    ui.horizontal_centered(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            from_above(editor, ui, view_key);
            FittedRow::show(ui, "strip", |ui, row| {
                ui.spacing_mut().item_spacing.x = GAP;
                ui.add_space(8.0);
                tools(editor, ui, row, view_key);
                card_chip(editor, ui, view_key, &snapshot);
                let snap = snapping::button(ui);
                told(ui, "Snap", &snap, !snapping::is_off(ui.ctx(), false));
                inside(editor, ui, row, view_key, &snapshot);
                ui.separator();
                seen_at(editor, ui, row, view_key, &snapshot);
                shown_over(editor, ui, row, view_key, &snapshot);
                if snapshot.area_id().is_some() {
                    show::listen(editor, ui, row, view_key);
                }
            });
        });
    });
}

fn tools(editor: &mut Editor, ui: &mut Ui, row: &mut FittedRow, view_key: &str) {
    for &tool in StageTool::VARIANTS {
        let view = editor.views.area.view(view_key);
        let on = !view.draws() && view.tool == tool;
        let response = row.mode(ui, tool.mark(), tool.said(), on);
        told(ui, tool.said(), &response, on);
        // With a card in hand the key is the card's.
        let is_keyed = !(view.draws() && tool == StageTool::Scale);
        let response = if is_keyed {
            response.on_hover_text(format!("{} ({})", tool.said(), tool.key().name()))
        } else {
            response
        };
        if response.clicked() {
            editor.views.area.view_mut(view_key).take_tool(tool);
        }
    }
}

/// The card held: its picture, *Draw: Barrel*, and the cross that puts it down.
fn card_chip(editor: &mut Editor, ui: &mut Ui, view_key: &str, snapshot: &AreaSnapshot) {
    let Some(armed) = editor.views.area.view(view_key).drawing.armed().cloned() else {
        return;
    };
    let name = armed.name(&snapshot.names);
    let (art, _) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
    let mut decodes = 0;
    catalogue::art_of(editor, ui, snapshot, &armed, art, &mut decodes);
    let (response, closed) = chip::closable(ui, &format!("Draw: {name}"));
    told(ui, "Draw", &response, true);
    if closed {
        editor.views.area.view_mut(view_key).select_mode();
    }
}

/// *Inside: Mara's bakery · storey 2 of 2*, a storey down, a storey up, and *Leave*.
fn inside(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &mut FittedRow,
    view_key: &str,
    snapshot: &AreaSnapshot,
) {
    let Some(inside) = snapshot.inside(editor) else {
        return;
    };
    let Some(AreaModule::Building(building)) = snapshot.module(&inside.building) else {
        return;
    };
    let storeys = building.storeys.len().max(1);
    let name = (building.name.clone()).unwrap_or_else(|| {
        (Kind::Building(building.building)).name(&snapshot.reader, &snapshot.names)
    });
    ui.separator();
    let said = format!(
        "Inside: {name} · storey {} of {storeys}",
        inside.storey.number()
    );
    row.label(ui, &said, theme::strong(&said));
    let on = |storey: usize| Inside {
        building: snapshot.held(&inside.building),
        storey: Storey(u8::try_from(storey).unwrap_or(u8::MAX)),
        picked: None,
    };
    let (down, up) = (
        inside.storey.index().checked_sub(1),
        Some(inside.storey.index() + 1).filter(|above| *above < storeys),
    );
    let lower = controls::tool(ui, Mark::CaretDown, "A storey down", down.is_some())
        .on_hover_text(format!("A storey down ({})", EditorKey::StoreyDown.name()));
    told(ui, "A storey down", &lower, false);
    let upper = controls::tool(ui, Mark::CaretUp, "A storey up", up.is_some())
        .on_hover_text(format!("A storey up ({})", EditorKey::StoreyUp.name()));
    told(ui, "A storey up", &upper, false);
    let leave = controls::button(ui, "Leave");
    told(ui, "Leave", &leave, false);
    let view = editor.views.area.view_mut(view_key);
    if let (true, Some(storey)) = (lower.clicked(), down) {
        view.inside = Some(on(storey));
    }
    if let (true, Some(storey)) = (upper.clicked(), up) {
        view.inside = Some(on(storey));
    }
    if leave.clicked() {
        view.leave();
    }
}

/// *Seen at*: the hour and the weather the picture is shown under, which change the picture and
/// never the game.
fn seen_at(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &mut FittedRow,
    view_key: &str,
    snapshot: &AreaSnapshot,
) {
    let spells: Vec<String> = match snapshot.area_id() {
        Some(_) => (snapshot.area().weather.spells.iter())
            .map(|spell| spell.name.clone())
            .collect(),
        None => Vec::new(),
    };
    let said = hour::seen_at_said(editor, view_key, &spells);
    let opened = row.menu(ui, (Some(Mark::Sun), &said), Some(hour::MENU_WIDTH), |ui| {
        hour::seen_at_menu(editor, ui, view_key, &spells)
    });
    told(ui, "Seen at", &opened.response, false);
    if ui.input_mut(|input| EditorKey::PlayDay.consume(input)) && hour::has_cycle(editor) {
        editor.views.area.day.toggle_play();
    }
}

/// *Show*, naming the ticks that are on, and the list that stands beside it.
fn shown_over(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &mut FittedRow,
    view_key: &str,
    snapshot: &AreaSnapshot,
) {
    let ticks: Vec<ShowTick> = {
        let view = editor.views.area.view(view_key);
        (ShowTick::VARIANTS.iter().copied())
            .filter(|tick| view.show.contains(tick))
            .collect()
    };
    let opened = row.menu(ui, (Some(Mark::Eye), &show::said(&ticks)), None, |ui| {
        show::menu(editor, ui, view_key)
    });
    told(ui, "Show", &opened.response, !ticks.is_empty());
    if !height_import::holds(editor, view_key) {
        show::unwalked(editor, ui, row, view_key, snapshot);
    }
}

/// The map button: looks straight down, and pressed again, back to the view before.
fn from_above(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    let on = view.looked_from.is_some();
    let response = controls::tool(ui, Mark::Map, "From above", true).on_hover_text(if on {
        "Back to the view before"
    } else {
        "From above"
    });
    told(ui, "From above", &response, on);
    if response.clicked() {
        match view.looked_from.take() {
            Some(before) => {
                view.camera.yaw = before.0;
                view.camera.pitch = before.1;
            }
            None => {
                view.looked_from = Some((view.camera.yaw, view.camera.pitch));
                view.camera.top_down();
            }
        }
    }
}
