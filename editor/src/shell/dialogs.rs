use std::path::PathBuf;
use ui::controls;
use ui::dialog;
use ui::egui;
use ui::form;
use ui::input;
use ui::panel;
use ui::theme;

use engine::core::content::{ContentFile, valid_name};
use engine::systems::area::group::GroupDef;
use ui::egui::Context;
use ui::glyph::Mark;
use ui::sheet;

use crate::app::Editor;
use crate::deletion;
use crate::findings;
use crate::icons;
use crate::keymap::EditorKey;
use crate::modal::{CloseThen, ConfirmAction, ModalDialog, NewGameDialog, PickRowThen};
use crate::project::ContentEdit;
use crate::rows;
use crate::rules;
use crate::shell::{self, start};
use crate::shown::{self, ShownPicker, ShownPickerRow};
use crate::widgets;

use crate::tabs::shown_path;
use crate::templates;
use crate::views::area::{placement, resize, reuse};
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

/// The box a new game's name is asked in. Its folder follows the name until another is chosen.
fn new_game(editor: &mut Editor, ctx: &Context, mut dialog: NewGameDialog) -> Option<ModalDialog> {
    let recent = start::recent_games(editor);
    let mut answered = None;
    dialog::card(ctx, "new-game", 560.0, |ui| {
        dialog::title(ui, "New game");
        form::kv(ui, "name", |ui| {
            let id = egui::Id::new("new game's name");
            let name = InputField::new(&mut dialog.name)
                .id(id)
                .hint("What players will know it by")
                .width(360.0)
                .show(ui);
            input::default_focus(ui, &name);
            if name.changed() && !dialog.folder_chosen {
                dialog.folder.set_file_name(start::slug(&dialog.name));
            }
        });
        form::kv(ui, "folder", |ui| {
            let mut folder = dialog.folder.display().to_string();
            if InputField::new(&mut folder).width(300.0).show(ui).changed() {
                dialog.folder = PathBuf::from(&folder);
                dialog.folder_chosen = true;
            }
            if controls::button(ui, "Pick…").clicked()
                && let Some(folder) = rfd::FileDialog::new()
                    .set_title("Folder for the new game (new or empty)")
                    .pick_folder()
            {
                dialog.folder = folder;
                dialog.folder_chosen = true;
            }
        });
        form::kv(ui, "starts as", |ui| {
            let starter = "A small meadow, ready to play";
            let shown = match &dialog.copies {
                Some(folder) => format!("A copy of {}", start::game_name(folder)),
                None => starter.to_owned(),
            };
            controls::combo("starts as")
                .width(360.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut dialog.copies, None, starter);
                    for (folder, name) in &recent {
                        let copied = format!("A copy of {name}");
                        ui.selectable_value(&mut dialog.copies, Some(folder.clone()), copied)
                            .on_hover_text(shell::pretty_path(folder));
                    }
                });
        });
        if let Some(error) = &dialog.error {
            ui.colored_label(theme::DANGER, error);
        }
        ui.add_space(8.0);
        answered = dialog::AnswerRow::new("Create", crate::modal::CANCEL)
            .enabled(!dialog.name.trim().is_empty())
            .show(ui);
    });
    match answered {
        Some(dialog::Answer::Confirm) => {
            create_game(editor, dialog);
            None
        }
        Some(dialog::Answer::Cancel) => None,
        None => Some(ModalDialog::NewGame(dialog)),
    }
}

/// Makes the game `dialog` asks for, the editor waiting for it, then opens it; the box comes back
/// saying why when it can't be made.
pub(crate) fn create_game(editor: &mut Editor, mut dialog: NewGameDialog) {
    let name = dialog.name.trim().to_owned();
    let (copies, folder) = (dialog.copies.clone(), dialog.folder.clone());
    editor.run_busy(
        format!("Making {name}"),
        move |progress| match copies {
            None => templates::new_game(&name, &folder, progress),
            Some(source) => templates::new_game_from(&source, &name, &folder, progress),
        },
        move |editor, result| match result {
            Ok(()) => {
                editor.start.made = Some(dialog.folder.clone());
                shell::request_close(editor, CloseThen::Open(dialog.folder));
            }
            Err(error) => {
                dialog.error = Some(error);
                editor.dialogs.push(ModalDialog::NewGame(dialog));
            }
        },
    );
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
        ModalDialog::Import(dialog) => crate::import::dialog(editor, ctx, dialog),
        ModalDialog::Resize(dialog) => {
            resize::resize_dialog(editor, ctx, dialog).map(ModalDialog::Resize)
        }
        ModalDialog::SaveForReuse(dialog) => {
            reuse::save_for_reuse_dialog(editor, ctx, dialog).map(ModalDialog::SaveForReuse)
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
                let needle = dialog.search.trim().to_lowercase();
                let names_things = matches!(
                    dialog.then,
                    PickRowThen::UseInstead(_) | PickRowThen::PointTo { .. }
                );
                let named: Vec<(String, Option<String>)> = candidates
                    .into_iter()
                    .map(|key| {
                        let name = names_things.then(|| editor.name_of(&key));
                        (key, name)
                    })
                    .collect();
                let mut listed: Vec<(String, String, Option<String>)> = named
                    .into_iter()
                    .filter(|(key, name)| {
                        let found = |text: &str| text.to_lowercase().contains(&needle);
                        found(key) || name.as_deref().is_some_and(found)
                    })
                    .map(|(key, name)| {
                        if let Some(name) = name {
                            return (key, name, None);
                        }
                        let shown = match (key.as_str(), editing) {
                            ("", _) => "the game folder".to_owned(),
                            (key, Some(_)) => crate::forms::seen_from(editing, key).1,
                            (key, None) => key.to_owned(),
                        };
                        let refused = editing
                            .filter(|_| dialog.table == GroupDef::TABLE)
                            .zip(editor.project.as_ref())
                            .and_then(|(into, project)| {
                                placement::holds_itself(project, into, &key)
                            });
                        let shown = shown_path(&shown).to_owned();
                        (key, shown, refused)
                    })
                    .collect();
                if let PickRowThen::MoveInto { above, .. } = &dialog.then {
                    listed.extend(new_group(above, &dialog.search, &listed));
                }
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
                let mut told: Vec<ShownPickerRow> = Vec::new();
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (key, shown, refused) in &listed {
                            let kind = match &dialog.then {
                                PickRowThen::MoveInto { .. } | PickRowThen::MoveNodes { .. } => {
                                    Mark::Folder.into()
                                }
                                PickRowThen::ReplaceGroup { .. } => icons::of_table(&dialog.table),
                                PickRowThen::UseInstead(_) | PickRowThen::PointTo { .. } => {
                                    match rules::table_of_thing(key) {
                                        Some(table) => icons::of_table(table),
                                        None => icons::of_media(key),
                                    }
                                }
                            };
                            let mut tell = |rect: egui::Rect, lit: bool| {
                                told.push(ShownPickerRow {
                                    group: None,
                                    name: shown.clone(),
                                    file: Some(key.clone()),
                                    lit,
                                    refused: refused.clone(),
                                    rect,
                                });
                            };
                            if let Some(reason) = refused {
                                let drawn = ui.add_enabled_ui(false, |ui| {
                                    widgets::kind_option(
                                        ui,
                                        kind,
                                        &format!("{shown} · {reason}"),
                                        false,
                                    )
                                });
                                tell(drawn.response.rect, false);
                                continue;
                            }
                            let picked = dialog.picked.as_deref() == Some(key.as_str());
                            let response = widgets::kind_option(ui, kind, shown, picked)
                                .on_hover_text(shown_path(key));
                            tell(response.rect, picked);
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
                if shown::probed(ui.ctx()) {
                    let in_sight = ui.clip_rect();
                    told.retain(|row| in_sight.intersects(row.rect));
                    shown::picker(
                        ui.ctx(),
                        ShownPicker {
                            pointer: String::new(),
                            rect: ui.min_rect(),
                            search: search.rect,
                            typed: dialog.search.clone(),
                            new: None,
                            groups: Vec::new(),
                            rows: told,
                        },
                    );
                }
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
                        PickRowThen::UseInstead(deletion) => {
                            deletion::use_another(editor, &deletion, &picked);
                        }
                        PickRowThen::PointTo { thing, missing } => {
                            let pointed = findings::point_to(editor, &thing, &missing, &picked);
                            if let Err(error) = pointed {
                                editor.warn(error);
                            }
                        }
                        PickRowThen::MoveInto { paths, .. } => {
                            if let Err(error) = rows::move_into(editor, &paths, &picked) {
                                editor.warn(error);
                            }
                        }
                        PickRowThen::ReplaceGroup { area, node } => {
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

/// The group the name typed makes, in the folder `above`, where no group listed has it.
fn new_group(
    above: &str,
    typed: &str,
    listed: &[(String, String, Option<String>)],
) -> Option<(String, String, Option<String>)> {
    let name = rows::name_from(typed);
    let folder = match above {
        "" => name.clone(),
        above => format!("{above}/{name}"),
    };
    let known = listed.iter().any(|(path, ..)| *path == folder);
    (valid_name(&name) && !known).then(|| (folder, format!("New group: {}", typed.trim()), None))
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
            let mut modules = reader.modules_in(&table, &value);
            let Some(replaced) = modules.get_mut(index) else {
                editor.warn("the module is gone");
                return;
            };
            *replaced = module;
            match reader.with_modules_in(&table, &value, &modules) {
                Ok(value) => {
                    let mut edit = ContentEdit::new(format!(
                        "Replace module {index} of {}",
                        editor.name_of(&key)
                    ));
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
