use std::collections::BTreeSet;

use crate::widgets::Badge;
use engine::core::content::{FileSize, NOTE_EXTENSION, RULES_FILE};
use ui::controls;
use ui::egui;
use ui::egui::{Align, Layout, Ui};
use ui::face;
use ui::form;
use ui::link;
use ui::menu::SteadyPopup;
use ui::theme;

use crate::app::Editor;
use crate::names::title_of_file;
use crate::project::Project;
use crate::project::files::content_holding;
use crate::rules;
use crate::schema;
use crate::widgets;

/// How many places use the thing or the file at `path`: what its *Used by* says.
pub(crate) fn count(editor: &Editor, path: &str) -> usize {
    let project = editor.project.as_ref();
    project.map_or(0, |project| {
        if rules::keeps_rows(path) {
            users_of_rows(project, path).len()
        } else {
            project.uses_of(path)
        }
    })
}

/// The things that use any row of the list `file` keeps, which nothing names itself.
fn users_of_rows(project: &Project, file: &str) -> BTreeSet<String> {
    let rows = rules::rows_of(project, file);
    let places = rows.iter().flat_map(|row| project.places_naming(row));
    places
        .map(|usage| {
            let thing = content_holding(&usage.file);
            thing.unwrap_or(&usage.file).to_owned()
        })
        .collect()
}

/// The list *Used by* opens at `opener`: the places that use the thing or the file at `path`.
pub(crate) fn used_by(editor: &mut Editor, opener: &egui::Response, path: &str) {
    egui::Popup::from_toggle_button_response(opener)
        .width(WIDTH)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_steady(|ui| {
            ui.set_width(WIDTH);
            places(editor, ui, path);
        });
}

const WIDTH: f32 = 380.0;
const TALLEST: f32 = 420.0;
const ROW: f32 = 26.0;

/// Every place that uses the thing or the file at `path`, those a thing names it at in one field
/// together: what *Used by* opens, and what a page that shows it standing draws. Whether one was
/// pressed, which opens what uses it.
pub(crate) fn places(editor: &mut Editor, ui: &mut Ui, path: &str) -> bool {
    let Some(project) = &editor.project else {
        return false;
    };
    let users = rules::keeps_rows(path).then(|| users_of_rows(project, path));
    let users = users.into_iter().flatten().map(|thing| FieldUsages {
        thing,
        field: String::new(),
        count: 1,
    });
    let mut groups: Vec<FieldUsages> = users.collect();
    let named = project.places_naming(path);
    let named = named
        .iter()
        .map(|usage| (&usage.file, &usage.pointer, None));
    let reaches = project.reached_by_kind(path);
    let reached = reaches
        .iter()
        .map(|reach| (&reach.place.file, &reach.place.pointer, Some(&reach.kind)));
    for (file, pointer, kind) in named.chain(reached) {
        let row = rules::split(project, file, pointer);
        let (thing, within) = row.unwrap_or_else(|| (file.clone(), pointer));
        let field = match kind {
            Some(kind) => kind.clone(),
            None => crate::rows::field_of(project, file, within),
        };
        match groups
            .iter_mut()
            .find(|group| group.thing == thing && group.field == field)
        {
            Some(group) => group.count += 1,
            None => groups.push(FieldUsages {
                thing,
                field,
                count: 1,
            }),
        }
    }
    let count: usize = groups.iter().map(|group| group.count).sum();
    form::section_count(ui, "Used by", count);
    if groups.is_empty() {
        form::hint(ui, "nothing yet");
        return false;
    }
    let mut open = None;
    // The rows have one height, told to the list, so it is as tall as they are from the frame
    // it opens in: no row is measured before it is drawn.
    let list = ui::menu::list(TALLEST).id_salt(path);
    list.show_rows(ui, ROW, groups.len(), |ui, shown| {
        for group in &groups[shown] {
            if let Some(press) = link::pressed(&place(editor, ui, group)) {
                open = Some((group.thing.clone(), press));
            }
        }
    });
    let Some((thing, press)) = open else {
        return false;
    };
    editor.follow(press, |editor| {
        if let Some((table, word)) = rules::row_of(&thing) {
            editor.open_row(table, word);
        } else if let Some(path) = content_holding(&thing) {
            editor.open_path(path);
        }
    });
    true
}

fn place(editor: &mut Editor, ui: &mut Ui, group: &FieldUsages) -> egui::Response {
    let of_rules = rules::row_of(&group.thing).is_some();
    let row = content_holding(&group.thing);
    let name = match (row, &editor.project) {
        (_, Some(project)) if of_rules => rules::said(project, &group.thing),
        (Some(row), _) => editor.name_of(row),
        _ if group.thing == RULES_FILE => "The rules".to_owned(),
        _ => title_of_file(&group.thing),
    };
    let field = schema::title(&group.field);
    let size = egui::vec2(ui.available_width(), ROW);
    let response = controls::pressable(ui, |ui| {
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            let table = rules::table_of_thing(&group.thing);
            if group.field.is_empty() {
                widgets::table_mark(ui, table.unwrap_or_default());
            } else {
                widgets::badge(ui, Badge::of_tag(&group.field, table));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if group.count > 1 {
                    ui.label(
                        theme::muted(format!("× {}", group.count))
                            .monospace()
                            .size(12.0),
                    );
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(face::body(&name));
                    if !group.field.is_empty() {
                        let field = face::small_faint(&field);
                        ui.add(egui::Label::new(field).truncate());
                    }
                });
            });
        })
    })
    .response;
    let said = match (group.field.is_empty(), group.count) {
        (true, 1) => name,
        (true, count) => format!("{name} × {count}"),
        (false, 1) => format!("{name} · {field}"),
        (false, count) => format!("{name} · {field} × {count}"),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
    response
}

pub(crate) fn show_asset(editor: &mut Editor, ui: &mut Ui, path: &str) {
    if path.ends_with(&format!(".{NOTE_EXTENSION}")) {
        show_note(editor, ui, path);
        return;
    }
    let ctx = ui.ctx().clone();
    let (thumb, size) = {
        let Editor { project, form, .. } = editor;
        let Some(project) = project.as_ref() else {
            return;
        };
        let bytes = project
            .files
            .get(path)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        let thumb = if path.to_lowercase().ends_with(".png") {
            form.thumbnails.image(&ctx, &project.files, path)
        } else {
            None
        };
        (thumb, bytes)
    };
    ui.label(theme::muted(FileSize(size).to_string()));
    if let Some(thumb) = thumb {
        let scale = ((ui.available_width() - 8.0) / thumb.size[0].max(1) as f32).min(4.0);
        ui.add(egui::Image::from_texture((
            thumb.texture.id(),
            egui::vec2(thumb.size[0] as f32 * scale, thumb.size[1] as f32 * scale),
        )));
        ui.label(theme::muted(format!(
            "{} × {} px",
            thumb.size[0], thumb.size[1]
        )));
    }
}

/// A note reads here as it is; it is written in an editor of the user's choosing.
fn show_note(editor: &Editor, ui: &mut Ui, path: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    if controls::button(ui, "Open in the text editor").clicked() {
        let _ = opener::open(project.root.join(path));
    }
    ui.add_space(6.0);
    let text = project.files.text(path).unwrap_or_default();
    ui.add(egui::Label::new(face::mono(text).color(theme::TEXT)).wrap());
}

/// The places in one file that name a thing from the same field.
struct FieldUsages {
    thing: String,
    field: String,
    count: usize,
}
