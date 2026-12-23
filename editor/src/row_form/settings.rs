use std::sync::Arc;

use engine::core::content::{RULES_FILE, SETTINGS_FILE};
use engine::field;
use engine::systems::GameSettings;
use serde_json::{Map, Value};
use ui::egui::Ui;

use crate::app::Editor;
use crate::day;
use crate::forms::{self, FormChange, FormCx};
use crate::project::{ContentEdit, Project};

pub(crate) fn show_game(editor: &mut Editor, ui: &mut Ui) {
    page(editor, ui, "The game", |ui, cx, value| {
        let schema = cx.root;
        forms::object_without(ui, cx, schema, value, "", &APART)
    });
}

/// What of the settings has pages of its own, or is the engine's to write.
const APART: [&str; 3] = [
    "content_version",
    field!(GameSettings, interface).split_at(1).1,
    field!(GameSettings, controls).split_at(1).1,
];

/// Draws a page about the game's settings, or a part of them, with `draw` and writes what it
/// changes.
pub(crate) fn page(
    editor: &mut Editor,
    ui: &mut Ui,
    called: &str,
    draw: impl FnOnce(&mut Ui, &mut FormCx, &mut Value) -> FormChange,
) {
    super::with_legend(editor, ui, (SETTINGS_FILE, called), |editor, ui| {
        fields(editor, ui, called, draw);
    });
}

fn fields(
    editor: &mut Editor,
    ui: &mut Ui,
    called: &str,
    draw: impl FnOnce(&mut Ui, &mut FormCx, &mut Value) -> FormChange,
) {
    let Some(mut value) = editor
        .project
        .as_ref()
        .and_then(|project| project.laid_json(SETTINGS_FILE))
        .map(Arc::unwrap_or_clone)
    else {
        return;
    };
    let shapes = editor.shapes;
    let mut actions = Vec::new();
    let changed = {
        let Editor {
            project,
            form,
            shapes: known,
            ..
        } = editor;
        let project = project.as_ref().expect("a project");
        let mut cx = FormCx::new(project, &shapes.settings, known, form, &mut actions)
            .editing("", Some(SETTINGS_FILE))
            .page_of(SETTINGS_FILE, ui.available_width());
        ui.push_id("game", |ui| draw(ui, &mut cx, &mut value)).inner
    };
    if changed.is_some() {
        let label = changed.label(called).unwrap_or_default();
        let mut edit = ContentEdit::new(label);
        let Some(project) = editor.project.as_ref() else {
            return;
        };
        edit.write_laid(project, SETTINGS_FILE, &value);
        for (file, bytes) in std::mem::take(&mut editor.form.brings) {
            edit.write(file, bytes);
        }
        if let Ok(before) = project.settings()
            && let Ok(after) = project.reader().from_json::<GameSettings>(&value)
        {
            let times = |settings: &GameSettings| {
                settings
                    .daylight
                    .as_ref()
                    .map_or_else(Vec::new, |cycle| cycle.times.clone())
            };
            let places = day::carry_names(project, &mut edit, &times(&before), &times(&after));
            if places > 0 {
                editor.form.status = vec![format!(
                    "The time of day was changed in {places} places that name it"
                )];
            }
        }
        editor.apply(edit);
    }
    for action in actions {
        super::act(editor, action, "", SETTINGS_FILE);
    }
}

/// The game's rules, every row of every type too small for files of its own.
pub(crate) fn show_rules(editor: &mut Editor, ui: &mut Ui) {
    super::with_legend(editor, ui, (RULES_FILE, "The rules"), rows);
}

fn rows(editor: &mut Editor, ui: &mut Ui) {
    let held = |project: &Project| match project.files.json(RULES_FILE) {
        Some(rules) => Arc::unwrap_or_clone(rules),
        None => Value::Object(Map::new()),
    };
    let Some(mut value) = editor.project.as_ref().map(held) else {
        return;
    };
    let shapes = editor.shapes;
    let mut actions = Vec::new();
    let changed = {
        let Editor {
            project,
            form,
            shapes: known,
            ..
        } = editor;
        let project = project.as_ref().expect("a project");
        let mut cx = FormCx::new(project, &shapes.rules, known, form, &mut actions)
            .editing("", Some(RULES_FILE))
            .page_of(RULES_FILE, ui.available_width());
        ui.push_id("rules", |ui| {
            forms::object_without(ui, &mut cx, &shapes.rules, &mut value, "", &[])
        })
        .inner
    };
    if changed.is_some() {
        let mut edit = ContentEdit::new("Edit the rules");
        edit.write_json(RULES_FILE, &value);
        editor.apply(edit);
    }
    for action in actions {
        super::act(editor, action, "", RULES_FILE);
    }
}
