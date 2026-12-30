//! How the page of an area or a saved group is laid out: the strip over the stage, the readout
//! under it, the catalogue at the side of them it is docked at, and the panel on the right, which
//! can be pulled wider. The scene list is the shell's list panel.

use engine::systems::probe::EditorRegion;
use ui::egui::{self, Rect as ERect, Ui};
use ui::panel::Edge;
use ui::theme;

use super::{
    AreaSnapshot, catalogue, height_import, inspect, nodes, panel, status, strip, view_key,
};
use crate::app::Editor;
use crate::shell;

/// How wide the panel stands, and how far it can be pulled.
const PANEL: std::ops::RangeInclusive<f32> = 320.0..=560.0;

/// The room the stage keeps beside a script that has that of the page.
const LEAST_STAGE: f32 = 350.0;

/// How much of the stage, from the catalogue's side, the drawer of every card stands over.
const DRAWER_SHARE: f32 = 0.6;

/// The page of an area or a saved group: the panel, the strip, the stage, the readout and the
/// catalogue.
pub fn show(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let view_key = view_key(bundle);
    editor.views.area.ensure_view(bundle);
    if !super::selected_parts_of(editor, bundle).is_empty() {
        editor.views.area.view_mut(&view_key).yield_to_placed();
    }
    if !editor.lists.shows_scene() {
        panel::unshown(editor, &view_key);
    }
    height_import::advance(editor, ui.ctx(), &view_key);
    let importing = height_import::holds(editor, &view_key);
    let room = ui.available_width();
    let (panel, wide, widths) = if editor.whole_script().is_some() {
        let widest = (room - LEAST_STAGE).max(*PANEL.start());
        ("area panel of a script", widest, *PANEL.start()..=widest)
    } else {
        ("area panel", *PANEL.start(), PANEL)
    };
    let column = ui::panel::resizable(ui, egui::Id::new(panel), Edge::Right, wide, widths, |ui| {
        ui::panel::rest(ui, |ui| {
            shell::region(ui, EditorRegion::Panel, ui.max_rect());
            if importing {
                height_import::panel(editor, ui, &view_key);
            } else {
                ui::panel::scrolled(ui, |ui| inspect::sidebar(editor, ui, &view_key));
            }
        });
    });
    ui::panel::divide(ui, column.response.rect, Edge::Left);
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
    let bare = |id: &'static str, high: f32, bottom: bool| {
        let panel = if bottom {
            egui::Panel::bottom(id)
        } else {
            egui::Panel::top(id)
        };
        panel
            .exact_size(high)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
    };
    if !importing {
        dock(editor, ui, &view_key);
    }
    let readout = bare("area readout", status::HEIGHT, true)
        .show(ui, |ui| ui.max_rect())
        .inner;
    let over = bare("area strip", strip::HEIGHT, false).show(ui, |ui| {
        ui::panel::rest(ui, |ui| {
            shell::region(ui, EditorRegion::Strip, ui.max_rect());
            strip::show(editor, ui, &view_key);
        });
    });
    ui::panel::divide(ui, over.response.rect, Edge::Bottom);
    let stage = ui.available_rect_before_wrap();
    show_stage(editor, ui, &view_key);
    drawer(editor, ui, &view_key, stage);
    ui.painter().rect_filled(readout, 0.0, theme::PANEL);
    ui::panel::divide(ui, readout, Edge::Top);
    if let Some(snapshot) = AreaSnapshot::for_view(editor, &view_key) {
        let mut line = ui.new_child(egui::UiBuilder::new().max_rect(readout));
        status::show(editor, &mut line, &view_key, &snapshot);
    }
}

/// The catalogue at its side of the stage, as deep as it was pulled there.
fn dock(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    let side = catalogue::side(editor);
    let edge = Edge::from(side);
    let room = ui.available_size();
    let across = matches!(edge, Edge::Top | Edge::Bottom);
    let room = if across { room.y } else { room.x };
    let least = catalogue::least(ui, side);
    let sizes = least..=(room - LEAST_BESIDE_CATALOGUE).max(least);
    let id = egui::Id::new(("area catalogue", side));
    let docked = ui::panel::resizable(ui, id, edge, least, sizes, |ui| {
        ui::panel::rest(ui, |ui| {
            shell::region(ui, EditorRegion::Catalogue, ui.max_rect());
            let margin = egui::vec2(catalogue::SIDE_MARGIN, catalogue::MARGIN);
            egui::Frame::new()
                .inner_margin(margin)
                .show(ui, |ui| shelves(editor, ui, view_key));
        });
    });
    ui::panel::divide(ui, docked.response.rect, edge.inner());
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
}

/// The room the stage keeps beside the catalogue, however deep that is pulled.
const LEAST_BESIDE_CATALOGUE: f32 = 240.0;

/// The scene list of an area or a saved group, in the shell's list panel.
pub fn left(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    editor.views.area.ensure_view(bundle);
    panel::show(editor, ui, &view_key(bundle));
}

/// Whether the area or the saved group of the view may yet show as it stands: it is being read or
/// pictured, or the game is still being loaded with it.
pub(super) fn on_its_way(editor: &Editor, view_key: &str) -> bool {
    let view = editor.views.area.view(view_key);
    editor.project.as_ref().is_some_and(|project| {
        project.loading()
            || project.yet_to_picture(&view.bundle)
            || !nodes::read_yet(project, &view.bundle)
    })
}

fn shelves(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    if editor
        .project
        .as_ref()
        .is_none_or(|project| project.content.is_none())
    {
        ui.label(theme::muted("The folder does not load."));
        return;
    }
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    catalogue::show(editor, ui, view_key, &snapshot);
}

/// Every card by name, over the part of the stage beside the catalogue, while *Browse all* is open.
fn drawer(editor: &mut Editor, ui: &mut Ui, view_key: &str, stage: ERect) {
    if !editor.views.area.view(view_key).catalogue.browse_all {
        return;
    }
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        return;
    };
    let deep = stage.size() * DRAWER_SHARE;
    let over = match Edge::from(catalogue::side(editor)) {
        Edge::Bottom => stage.with_min_y(stage.bottom() - deep.y),
        Edge::Top => stage.with_max_y(stage.top() + deep.y),
        Edge::Left => stage.with_max_x(stage.left() + deep.x),
        Edge::Right => stage.with_min_x(stage.right() - deep.x),
    };
    crate::shown::cover(ui.ctx(), over);
    // It takes the pointer from the stage under it, whose wheel would else zoom.
    let id = ui.id().with((view_key, "drawer"));
    ui.interact(over, id, egui::Sense::click_and_drag());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(over));
    catalogue::browse_all(editor, &mut child, view_key, &snapshot);
}

/// The stage: the game's own renderer with handles, pins and the ghost over it, or what is in
/// the way of showing it.
fn show_stage(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    shell::region(ui, EditorRegion::Stage, ui.available_rect_before_wrap());
    let Some(snapshot) = AreaSnapshot::for_view(editor, view_key) else {
        let bundle = editor.views.area.view(view_key).bundle.clone();
        if on_its_way(editor, view_key) {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        }
        if let Some(Err(errors)) = nodes::read_bundle(editor, &bundle) {
            crate::views::unread(editor, ui, &bundle, &errors);
            return;
        }
        let loads = editor
            .project
            .as_ref()
            .is_some_and(|project| project.content.is_some());
        let said = if loads {
            "This doesn't load; Problems says why."
        } else {
            "It shows here once the game's problems are fixed."
        };
        ui.label(egui::RichText::new(said).weak());
        return;
    };
    super::fit_once(editor, view_key, &snapshot);
    let full = ui.available_rect_before_wrap();
    let mut canvas_ui = ui.new_child(egui::UiBuilder::new().max_rect(full));
    super::canvas(editor, &mut canvas_ui, view_key, snapshot);
}
