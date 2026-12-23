//! The NPC view: the NPC's look in the model editor beside the NPC as it stands in the world, and
//! the rest of the NPC in its form.

use engine::core::content::ContentFile;
use engine::systems::npc::NpcDef;
use ui::egui::Ui;
use ui::{panel, sheet};

use super::look;
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::row_form;
use crate::tabs::file_title;

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, NpcDef::TABLE, key);
    let (Some(npc), Some(reader)) = (
        super::read_shown::<NpcDef>(editor, ui, key),
        editor.reader(),
    ) else {
        return;
    };
    let mut npc = (*npc).clone();
    let mut changed = false;
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        row_form::preview::show(editor, ui, NpcDef::TABLE, key);
        ui.add_space(12.0);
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
    if changed {
        let label = format!("Edit the look of {}", file_title(key));
        editor.write_content_as(ContentEdit::new(label).merging(), key, &npc);
    }
}
