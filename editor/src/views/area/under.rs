use ui::egui::{self, Ui};
use ui::menu;

use super::AreaFrame;
use crate::app::Editor;

const WIDTH: f32 = 220.0;

pub(super) fn open(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let Some(at) = frame.pointer else {
        return;
    };
    let lying = frame.all_at(at);
    let lying: Vec<_> = lying.iter().map(|node| frame.held(node)).collect();
    if lying.is_empty() {
        return;
    }
    egui::Popup::open_id(&frame.response.ctx, id(view_key));
    editor.views.area.view_mut(view_key).lying = Some((at, lying));
}

pub(super) fn show(ui: &mut Ui, editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let id = id(view_key);
    if !egui::Popup::is_id_open(ui.ctx(), id) {
        return;
    }
    let Some((at, lying)) = editor.views.area.view(view_key).lying.clone() else {
        return;
    };
    let mut picked = None;
    egui::Popup::new(
        id,
        ui.ctx().clone(),
        egui::PopupAnchor::Position(at),
        ui.layer_id(),
    )
    .open_memory(None)
    .show(|ui| {
        ui.set_min_width(WIDTH);
        for held in &lying {
            let Some(node) = frame.place_of(editor, held) else {
                continue;
            };
            let Some(module) = frame.module(&node) else {
                continue;
            };
            if menu::entry(ui, frame.label(module)).clicked() {
                picked = Some(node);
                ui.close();
            }
        }
    });
    if let Some(node) = picked {
        frame.select(editor, vec![node]);
    }
}

fn id(view_key: &str) -> egui::Id {
    egui::Id::new((view_key, "under the pointer"))
}
