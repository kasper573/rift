use std::path::{Path, PathBuf};
use ui::controls;
use ui::dialog;
use ui::egui;
use ui::face;
use ui::form;
use ui::input;
use ui::panel;
use ui::theme;
use ui::words;

use engine::core::content::{ContentFile, SETTINGS_FILE, version};
use engine::core::script::ScriptDef;
use engine::systems::area::AreaDef;
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::player::CharacterDef;
use ui::egui::{Context, Ui};
use ui::glyph::{self, Mark};
use ui::sheet;

use crate::app::Editor;
use crate::icons;
use crate::keymap::EditorKey;
use crate::modal::{
    CloseThen, ConfirmAction, ModalDialog, NewGameDialog, NewGameSource, PickRowThen,
};
use crate::project::ContentEdit;
use crate::rows::{self, UsageDecision};
use crate::shell::{self, start};
use crate::widgets;

use crate::tabs::shown_path;
use crate::templates::{self, GameTemplate};
use crate::views::area::{placement, resize};
use crate::views::script;
use ui::input::InputField;

pub fn show(editor: &mut Editor, ctx: &Context) {
    let mut dialogs = std::mem::take(&mut editor.dialogs);
    let shown = dialogs.len();
    let mut keep = Vec::new();
    for dialog in dialogs.drain(..) {
        if let Some(dialog) = one(editor, ctx, dialog) {
            keep.push(dialog);
        }
    }
    let opened = std::mem::take(&mut editor.dialogs);
    // What a dialog did on closing, or one opened, shows only from the next frame.
    if keep.len() != shown || !opened.is_empty() {
        ctx.request_repaint();
    }
    keep.extend(opened);
    editor.dialogs = keep;
}

fn new_game(editor: &mut Editor, ctx: &Context, mut dialog: NewGameDialog) -> Option<ModalDialog> {
    let mut outcome = None;
    let templates = templates::list();
    let mut pressed = dialog::Keys::default();
    let copy_source = match &dialog.source {
        NewGameSource::Copy { folder, files } => Some((folder.clone(), files.clone())),
        NewGameSource::Template(_) => None,
    };
    let title = match &copy_source {
        Some((folder, _)) => format!("+ New game from {}", start::game_name(folder)),
        None => "+ New game".to_owned(),
    };
    dialog::card(
        ctx,
        "new-game",
        if copy_source.is_some() { 600.0 } else { 1080.0 },
        |ui| {
            pressed = dialog::keys(ui);
            dialog::title(ui, &title);
            match &mut dialog.source {
                NewGameSource::Template(picked) => {
                    ui.horizontal_top(|ui| {
                        template_cards(ui, picked, templates);
                        ui.add_space(20.0);
                        if let Some(template) = templates.iter().find(|t| t.key == *picked) {
                            template_summary(ui, editor, template);
                        }
                    });
                }
                NewGameSource::Copy { folder, .. } => {
                    form::kv_code(ui, "from", shell::pretty_path(folder));
                }
            }
            ui.add_space(10.0);
            ui.separator();
            form::kv(ui, "name", |ui| {
                let response = InputField::new(&mut dialog.name).width(360.0).show(ui);
                if response.changed() && !dialog.folder_touched {
                    let base = Path::new(&dialog.folder)
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_default();
                    dialog.folder = base.join(start::slug(&dialog.name)).display().to_string();
                }
                ui.label(theme::muted(format!(
                    "written into the new {SETTINGS_FILE}"
                )));
            });
            form::kv(ui, "folder", |ui| {
                if InputField::new(&mut dialog.folder)
                    .width(300.0)
                    .show(ui)
                    .changed()
                {
                    dialog.folder_touched = true;
                }
                if controls::button(ui, "pick…").clicked()
                    && let Some(folder) = rfd::FileDialog::new()
                        .set_title("Folder for the new game (new or empty)")
                        .pick_folder()
                {
                    dialog.folder = folder.display().to_string();
                    dialog.folder_touched = true;
                }
                ui.label(theme::muted("new, or empty"));
            });
            if let Some((source, counted)) = &copy_source {
                ui.add_space(6.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(300.0);
                        sheet::section(ui, "Copied");
                        ui.label(face::mono(format!(
                            "{SETTINGS_FILE}   name → {}",
                            dialog.name
                        )));
                        ui.label(face::mono(match counted.get() {
                            Some(files) => {
                                format!("every other file · {}", files.saturating_sub(1))
                            }
                            None => "every other file".to_owned(),
                        }));
                    });
                    ui.vertical(|ui| {
                        sheet::section(ui, "Stays behind");
                        ui.label(theme::muted(
                            "files and folders whose names start with a dot",
                        ));
                    });
                });
                ui.add_space(6.0);
                ui.label(theme::muted(format!(
                    "{} isn't touched. Nothing links the two afterwards.",
                    start::game_name(source)
                )));
            } else {
                ui.add_space(6.0);
                let name = templates
                    .iter()
                    .find(|t| matches!(&dialog.source, NewGameSource::Template(k) if *k == t.key))
                    .map(|t| t.name.clone())
                    .unwrap_or_default();
                ui.label(theme::muted(format!(
                    "Create writes {name}'s files into {} and opens it. Nothing links the game to its template.",
                    shell::pretty_path(Path::new(&dialog.folder))
                )));
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(theme::DANGER, error);
            }
            ui.add_space(8.0);
            let label = if copy_source.is_some() {
                "Create and open"
            } else {
                "Create"
            };
            let keys = format!(
                "{} picks · {} creates · {} cancels",
                EditorKey::Move.name(),
                EditorKey::Confirm.name(),
                EditorKey::Cancel.name()
            );
            match dialog::AnswerRow::new(label, crate::modal::CANCEL)
                .confirm_key(false)
                .hint(keys)
                .show(ui)
            {
                Some(dialog::Answer::Confirm) => outcome = Some(true),
                Some(dialog::Answer::Cancel) => outcome = Some(false),
                None => {}
            }
        },
    );
    if pressed.confirm && !ctx.egui_wants_keyboard_input() {
        outcome = Some(true);
    }
    if pressed.cancel {
        outcome = Some(false);
    }
    match outcome {
        Some(true) => {
            create_game(editor, dialog);
            None
        }
        Some(false) => None,
        None => Some(ModalDialog::NewGame(dialog)),
    }
}

/// Makes the game `dialog` asks for, the editor waiting for it, then opens it; the dialog comes
/// back saying why when it can't be made.
fn create_game(editor: &mut Editor, mut dialog: NewGameDialog) {
    let folder = PathBuf::from(dialog.folder.trim());
    let name = dialog.name.trim().to_owned();
    let (source, made) = (dialog.source.clone(), folder.clone());
    editor.run_busy(
        format!("Making {name}"),
        move |progress| match source {
            NewGameSource::Template(template) => {
                templates::new_game(&template, &name, &made, progress)
            }
            NewGameSource::Copy {
                folder: source,
                files,
            } => templates::new_game_from(&source, &name, &made, files.get().copied(), progress),
        },
        move |editor, result| match result {
            Ok(()) => {
                editor.tell(format!("Made {}", folder.display()));
                shell::request_close(editor, CloseThen::Open(folder));
            }
            Err(error) => {
                dialog.error = Some(error);
                editor.dialogs.push(ModalDialog::NewGame(dialog));
            }
        },
    );
}

fn template_cards(ui: &mut Ui, picked: &mut String, templates: &[GameTemplate]) {
    if !ui.ctx().egui_wants_keyboard_input()
        && let Some([_, step]) = ui.input(|i| EditorKey::Move.arrow(i))
        && let Some(at) = templates.iter().position(|t| t.key == *picked)
    {
        let next = at
            .saturating_add_signed(step as isize)
            .min(templates.len() - 1);
        *picked = templates[next].key.clone();
    }
    ui.vertical(|ui| {
        ui.set_width(460.0);
        sheet::section(ui, "Built into this editor");
        for template in templates {
            let selected = *picked == template.key;
            let response = panel::tile(selected)
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(theme::strong(&template.name));
                                ui.label(theme::muted(&template.key).monospace());
                            });
                            ui.label(theme::muted(template_counts(template)));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                theme::faint(format!("build {}", version::build()))
                                    .monospace()
                                    .size(12.0),
                            );
                        });
                    });
                })
                .response
                .interact(egui::Sense::click());
            if response.clicked() {
                *picked = template.key.clone();
            }
        }
    });
}

fn template_counts(template: &GameTemplate) -> String {
    let areas = template.rows_in(AreaDef::TABLE);
    let characters = template.rows_in(CharacterDef::TABLE);
    let scripts = template.rows_in(ScriptDef::TABLE);
    format!(
        "{areas} area{} · {characters} character{} · {scripts} script{}",
        words::plural(areas),
        words::plural(characters),
        words::plural(scripts)
    )
}

fn template_summary(ui: &mut Ui, editor: &Editor, template: &GameTemplate) {
    ui.vertical(|ui| {
        ui.set_width(560.0);
        form::kv(ui, "name", |ui| {
            ui.label(theme::strong(&template.name));
            ui.label(theme::muted(format!("from {SETTINGS_FILE}")));
        });
        form::kv_code(ui, "initial spawn", &template.initial_spawn);
        form::kv(ui, "holds", |ui| {
            let mut parts: Vec<String> = vec![SETTINGS_FILE.to_owned(), "every fixture".to_owned()];
            for (table, keys) in &template.rows {
                let own: Vec<&str> = keys
                    .iter()
                    .map(String::as_str)
                    .filter(|key| !editor.shapes.is_fixture(table, key))
                    .collect();
                if !own.is_empty() {
                    parts.push(
                        own.iter()
                            .map(|key| shown_path(key))
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
            }
            ui.add(egui::Label::new(theme::muted(parts.join(" · "))).wrap());
        });
    });
}

fn one(editor: &mut Editor, ctx: &Context, dialog: ModalDialog) -> Option<ModalDialog> {
    match dialog {
        ModalDialog::Confirm(confirm) => {
            let mut outcome = None;
            dialog::card(
                ctx,
                "confirm",
                if confirm.compare.is_some() {
                    600.0
                } else {
                    440.0
                },
                |ui| {
                    dialog::title(ui, &confirm.title);
                    ui.label(theme::muted(&confirm.body));
                    if let Some(compare) = &confirm.compare {
                        ui.add_space(8.0);
                        ui.columns(2, |columns| {
                            sheet::section(&mut columns[0], &compare.left_title);
                            panel::code_block(&mut columns[0], &compare.left);
                            sheet::section(&mut columns[1], &compare.right_title);
                            panel::code_block(&mut columns[1], &compare.right);
                        });
                    }
                    ui.add_space(10.0);
                    match dialog::AnswerRow::new(&confirm.label, crate::modal::CANCEL)
                        .danger(confirm.action.destroys())
                        .show(ui)
                    {
                        Some(dialog::Answer::Confirm) => outcome = Some(true),
                        Some(dialog::Answer::Cancel) => outcome = Some(false),
                        None => {}
                    }
                },
            );
            match outcome {
                Some(true) => {
                    confirmed(editor, confirm.action);
                    None
                }
                Some(false) => None,
                None => Some(ModalDialog::Confirm(confirm)),
            }
        }
        ModalDialog::NewGame(dialog) => new_game(editor, ctx, dialog),
        ModalDialog::Delete(mut dialog) => {
            let mut outcome = None;
            dialog::card(ctx, "delete", 620.0, |ui| {
                ui.horizontal(|ui| {
                    glyph::show(ui, Mark::Cross, 16.0, theme::DANGER);
                    dialog::title(ui, &rows::delete_title(&dialog));
                });
                ui.add_space(4.0);
                rows::delete_body(editor, ui, &mut dialog);
                ui.add_space(8.0);
                let edits: usize = dialog.groups.iter().map(|group| group.usages.len()).sum();
                let ready = dialog.groups.iter().all(|group| match &group.decision {
                    UsageDecision::Undecided => false,
                    UsageDecision::Repoint(key) => !key.is_empty(),
                    UsageDecision::Remove | UsageDecision::Unpack => true,
                });
                let unpacked: usize = dialog
                    .groups
                    .iter()
                    .filter(|group| group.decision == UsageDecision::Unpack)
                    .map(|group| group.usages.len())
                    .sum();
                let deleted = dialog.gone.len();
                let label = if edits == 0 && deleted <= 1 {
                    "Delete".to_owned()
                } else if edits == 0 {
                    format!("Delete {deleted} files")
                } else if unpacked == edits {
                    format!(
                        "Delete and unpack {edits} placement{}",
                        words::plural(edits)
                    )
                } else {
                    format!("Delete and apply {edits} edit{}", words::plural(edits))
                };
                match dialog::AnswerRow::new(&label, crate::modal::CANCEL)
                    .danger(true)
                    .enabled(ready)
                    .confirm_key(false)
                    .show(ui)
                {
                    Some(dialog::Answer::Confirm) => outcome = Some(true),
                    Some(dialog::Answer::Cancel) => outcome = Some(false),
                    None => {}
                }
            });
            match outcome {
                Some(true) => {
                    rows::delete(editor, dialog);
                    None
                }
                Some(false) => None,
                None => Some(ModalDialog::Delete(dialog)),
            }
        }
        ModalDialog::Import(dialog) => crate::import::dialog(editor, ctx, dialog),
        ModalDialog::Resize(dialog) => {
            resize::resize_dialog(editor, ctx, dialog).map(ModalDialog::Resize)
        }
        ModalDialog::RenameNode(dialog) => {
            script::rename_node_dialog(editor, ctx, dialog).map(ModalDialog::RenameNode)
        }
        ModalDialog::LinkNode(dialog) => {
            script::link_node_dialog(editor, ctx, dialog).map(ModalDialog::LinkNode)
        }
        ModalDialog::PickRow(mut dialog) => {
            let mut outcome = None;
            dialog::window(ctx, &dialog.title, |ui| {
                let mut candidates: Vec<String> = if dialog.options.is_empty() {
                    editor
                        .project
                        .as_ref()
                        .map(|p| p.files.paths_of(&dialog.table))
                        .unwrap_or_default()
                } else {
                    dialog.options.clone()
                };
                let editing = dialog.then.editing();
                candidates.sort_by_cached_key(|key| {
                    (crate::forms::seen_from(editing, key).0, key.clone())
                });
                let search = input::search(ui, &mut dialog.search, "search", None);
                input::default_focus(ui, &search);
                let needle = dialog.search.to_lowercase();
                let listed: Vec<(String, String, Option<String>)> = candidates
                    .into_iter()
                    .filter(|key| needle.is_empty() || key.to_lowercase().contains(&needle))
                    .map(|key| {
                        let shown = match (key.as_str(), editing) {
                            ("", _) => "the game folder".to_owned(),
                            (key, Some(_)) => crate::forms::seen_from(editing, key).1,
                            (key, None) => key.to_owned(),
                        };
                        let refused = editing
                            .filter(|_| dialog.table == BlueprintDef::TABLE)
                            .zip(editor.project.as_ref())
                            .and_then(|(into, project)| {
                                placement::holds_itself(project, into, &key)
                            });
                        let shown = shown_path(&shown).to_owned();
                        (key, shown, refused)
                    })
                    .collect();
                let pickable: Vec<&str> = listed
                    .iter()
                    .filter(|(_, _, refused)| refused.is_none())
                    .map(|(key, ..)| key.as_str())
                    .collect();
                let at = dialog
                    .picked
                    .as_deref()
                    .and_then(|picked| pickable.iter().position(|key| *key == picked));
                let step = ui.input(|i| EditorKey::Move.arrow(i)).map(|[_, step]| step);
                let moved_to = match (at, step) {
                    (Some(at), Some(step)) => Some(
                        at.saturating_add_signed(step as isize)
                            .min(pickable.len() - 1),
                    ),
                    (None, _) if !pickable.is_empty() => Some(0),
                    _ => None,
                };
                if let Some(to) = moved_to {
                    dialog.picked = Some(pickable[to].to_owned());
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (key, shown, refused) in &listed {
                            let kind = match &dialog.then {
                                PickRowThen::MoveInto { .. } | PickRowThen::MoveNodes { .. } => {
                                    Mark::Folder.into()
                                }
                                PickRowThen::ReplaceBlueprint { .. } => {
                                    icons::of_table(&dialog.table)
                                }
                            };
                            if let Some(reason) = refused {
                                ui.add_enabled_ui(false, |ui| {
                                    widgets::kind_option(
                                        ui,
                                        kind,
                                        &format!("{shown} · {reason}"),
                                        false,
                                    )
                                });
                                continue;
                            }
                            let picked = dialog.picked.as_deref() == Some(key.as_str());
                            let response = widgets::kind_option(ui, kind, shown, picked)
                                .on_hover_text(shown_path(key));
                            if picked && step.is_some() {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                dialog.picked = Some(key.clone());
                            }
                            if response.double_clicked() {
                                dialog.picked = Some(key.clone());
                                outcome = Some(true);
                            }
                        }
                        if listed.is_empty() {
                            ui.label(theme::muted("nothing matches"));
                        }
                    });
                match dialog::AnswerRow::new("Pick", crate::modal::CANCEL)
                    .enabled(dialog.picked.is_some())
                    .show(ui)
                {
                    Some(dialog::Answer::Confirm) => outcome = Some(true),
                    Some(dialog::Answer::Cancel) => outcome = Some(false),
                    None => {}
                }
            });
            match outcome {
                Some(true) => {
                    let picked = dialog.picked.clone().unwrap_or_default();
                    match dialog.then {
                        PickRowThen::MoveNodes {
                            bundle,
                            ids,
                            folders,
                        } => crate::views::area::panel::move_into_picked(
                            editor, &bundle, &ids, &folders, &picked,
                        ),
                        PickRowThen::MoveInto { paths } => {
                            if let Err(error) = rows::move_into(editor, &paths, &picked) {
                                editor.warn(error);
                            }
                        }
                        PickRowThen::ReplaceBlueprint { area, node } => {
                            placement::replace_with(editor, &area, &node, &picked)
                        }
                    }
                    None
                }
                Some(false) => None,
                None => Some(ModalDialog::PickRow(dialog)),
            }
        }
    }
}

fn confirmed(editor: &mut Editor, action: ConfirmAction) {
    match action {
        ConfirmAction::ReplaceModule {
            table,
            key,
            index,
            module,
        } => {
            let (Some(value), Some(reader)) = (editor.fields_json(&key), editor.reader()) else {
                return;
            };
            let replaced = reader.modules_in(&table, &value).and_then(|mut modules| {
                *modules.get_mut(index).ok_or("the module is gone")? = module;
                reader.with_modules_in(&table, &value, &modules)
            });
            match replaced {
                Ok(value) => {
                    let mut edit =
                        ContentEdit::new(format!("Replace module {index} of {}", shown_path(&key)));
                    if let Some(project) = editor.project.as_ref() {
                        edit.write_laid(project, &key, &value);
                    }
                    editor.apply(edit);
                }
                Err(error) => editor.warn(error),
            }
        }
        ConfirmAction::DeleteScriptNodes { script, names } => {
            script::delete_nodes_now(editor, &script, names)
        }
    }
}
