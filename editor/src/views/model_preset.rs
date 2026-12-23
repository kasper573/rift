//! The model preset view: the page of the preset, with its look in the model editor, beside the
//! body it dresses.

use engine::core::content::{ContentFile, ContentScope, rescoped};
use engine::systems::actor::preset::ModelPresetDef;
use ui::egui::Ui;
use ui::{form, panel};

use super::look;
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::row_form;
use crate::tabs::file_title;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(read) = editor.read::<ModelPresetDef>(key) else {
        return;
    };
    match read {
        Ok(preset) => {
            row_form::page_of_its_own(editor, ui, ModelPresetDef::TABLE, key, |editor, ui| {
                look_of(editor, ui, key, &preset);
            });
        }
        Err(_) => row_form::page_beside(editor, ui, ModelPresetDef::TABLE, key),
    }
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        row_form::preview::show(editor, ui, ModelPresetDef::TABLE, key);
    });
}

fn look_of(editor: &mut Editor, ui: &mut Ui, key: &str, preset: &ModelPresetDef) {
    let Some(reader) = editor.reader() else {
        return;
    };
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
    if !look::edit(ui, &mut editor.views.look, &content, key, &mut shown, true) {
        return;
    }
    if let Ok(look) = rescoped(&shown, &loaded, reader.scope()) {
        let label = format!("Edit the look of {}", file_title(key));
        let edit = ContentEdit::new(label).merging();
        editor.write_content_as(edit, key, &ModelPresetDef(look));
    }
}
