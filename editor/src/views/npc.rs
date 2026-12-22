//! The NPC view: the NPC's look in the model editor beside the NPC as it stands in the world, and
//! the rest of the NPC in its form.

use engine::core::content::ContentFile;
use engine::systems::npc::NpcDef;
use ui::egui::{self, Ui};
use ui::{panel, sheet};

use super::look;
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::row_form;
use crate::stage;
use crate::tabs::file_title;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let (Some(npc), Some(reader)) = (
        super::read_shown::<NpcDef>(editor, ui, key),
        editor.reader(),
    ) else {
        return;
    };
    panel::left_scrolled(ui, "npc", |ui| {
        row_form::show_row(editor, ui, NpcDef::TABLE, key)
    });
    let mut npc = (*npc).clone();
    let mut changed = false;
    egui::Frame::new()
        .inner_margin(crate::widgets::VIEW_PADDING)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let preview = stage::preview_width(ui.available_width() / 3.0);
            ui.horizontal_top(|ui| {
                let middle = ui.available_width() - preview - 16.0;
                ui.allocate_ui(egui::vec2(middle, ui.available_height()), |ui| {
                    ui.vertical(|ui| {
                        sheet::section(ui, "Look");
                        let Editor { project, views, .. } = &mut *editor;
                        let project = project.as_ref().expect("a project");
                        changed = look::source(
                            ui,
                            &mut views.look,
                            project,
                            &reader,
                            key,
                            &mut npc.appearance,
                        );
                    });
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.set_width(preview);
                    crate::shell::preview_heading(ui);
                    row_form::preview::show(editor, ui, NpcDef::TABLE, key);
                });
            });
        });
    if changed {
        let label = format!("Edit the look of {}", file_title(key));
        editor.write_content_as(ContentEdit::new(label).merging(), key, &npc);
    }
}
