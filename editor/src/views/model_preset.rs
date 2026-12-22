//! The model preset view: the preset's look in the model editor, beside the body it dresses.

use engine::core::content::{ContentFile, ContentScope, rescoped};
use engine::systems::actor::preset::ModelPresetDef;
use ui::egui::{self, Ui};
use ui::{form, sheet};

use super::look;
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::row_form;
use crate::stage;
use crate::tabs::file_title;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let (Some(preset), Some(reader)) = (
        super::read_shown::<ModelPresetDef>(editor, ui, key),
        editor.reader(),
    ) else {
        return;
    };
    let mut written = None;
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
                        let Some(content) = editor.loaded() else {
                            form::hint(ui, "The look shows once the game loads.");
                            return;
                        };
                        let loaded = ContentScope::of(&content);
                        let mut shown = match rescoped(&preset.0, reader.scope(), &loaded) {
                            Ok(shown) => shown,
                            Err(error) => {
                                form::hint(ui, &format!("The look shows once it reads: {error}"));
                                return;
                            }
                        };
                        if look::edit(ui, &mut editor.views.look, &content, key, &mut shown, true) {
                            written = rescoped(&shown, &loaded, reader.scope())
                                .ok()
                                .map(ModelPresetDef);
                        }
                    });
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.set_width(preview);
                    crate::shell::preview_heading(ui);
                    row_form::preview::show(editor, ui, ModelPresetDef::TABLE, key);
                });
            });
        });
    if let Some(preset) = written {
        let label = format!("Edit the look of {}", file_title(key));
        editor.write_content_as(ContentEdit::new(label).merging(), key, &preset);
    }
}
