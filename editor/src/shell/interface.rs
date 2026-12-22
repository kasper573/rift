//! The interface page: everything the game draws its own interface with, each opening its page.

use ui::egui::{self, Ui};
use ui::{face, sheet};

use crate::app::Editor;
use crate::icons;
use crate::lists::{self, EditorSection, ListedThings};
use crate::widgets;

/// The kinds the game's interface is drawn with.
const PARTS: [&str; 6] = [
    "interface_icon",
    "cursor",
    "attention",
    "notification",
    "card_style",
    "glyph",
];
const COLUMN: f32 = 260.0;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    let mut opened = None;
    let mut listed = None;
    let parts = EditorSection::Game
        .lists()
        .chain(EditorSection::LookAndSound.lists())
        .filter(|list| matches!(list.holds, ListedThings::Kind(kind) if PARTS.contains(&kind)));
    for list in parts {
        let Some(project) = &editor.project else {
            return;
        };
        let files = list.rows(&project.files.index());
        sheet::section_with(ui, list.title, |ui| {
            if ui.link("Open the list").clicked() {
                listed = Some(list);
            }
        });
        ui.label(face::small_faint(list.about));
        let columns = ((ui.available_width() / COLUMN) as usize).max(1);
        egui::Grid::new(list.title)
            .num_columns(columns)
            .min_col_width(COLUMN - 16.0)
            .show(ui, |ui| {
                for (at, file) in files.iter().enumerate() {
                    let name = editor.name_of(file);
                    let kind = icons::of_table(list.name());
                    if widgets::kind_option(ui, kind, &name, false).clicked() {
                        opened = Some(file.clone());
                    }
                    if at % columns == columns - 1 {
                        ui.end_row();
                    }
                }
            });
        ui.add_space(8.0);
    }
    if let Some(list) = listed {
        lists::show_list(editor, list);
    }
    if let Some(file) = opened {
        editor.open_path(&file);
    }
}
