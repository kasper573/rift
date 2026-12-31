use std::path::PathBuf;
use ui::controls;
use ui::dialog;
use ui::egui;
use ui::form;
use ui::input;
use ui::menu;
use ui::theme;

use engine::core::content::{table_of, valid_name};
use ui::egui::Context;
use ui::glyph::Mark;

use crate::app::Editor;
use crate::deletion;
use crate::findings;
use crate::icons;
use crate::keymap::EditorKey;
use crate::lists;
use crate::modal::{CloseThen, ModalDialog, NewGameDialog, PickRowThen};
use crate::names;
use crate::rows;
use crate::rules::{self, ListHome};
use crate::shell::{self, start};
use crate::shown::{self, ShownPicker, ShownPickerRow};
use crate::widgets;

use crate::templates;
use crate::views::area::reuse;
use ui::find::Sought;
use ui::input::InputField;
use ui::space;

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
        space::group(ui);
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
        move |progress, _| match copies {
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
        ModalDialog::NewGame(dialog) => new_game(editor, ctx, dialog),
        ModalDialog::Import(dialog) => crate::import::dialog(editor, ctx, dialog),
        ModalDialog::SaveForReuse(dialog) => {
            reuse::save_for_reuse_dialog(editor, ctx, dialog).map(ModalDialog::SaveForReuse)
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
                candidates.sort();
                let search = input::search(ui, &mut dialog.search, "search", None);
                input::default_focus(ui, &search);
                let listed: Vec<(String, String)> = match &dialog.then {
                    PickRowThen::MoveNodes { .. } => candidates
                        .into_iter()
                        .map(|key| (key.clone(), key))
                        .collect(),
                    PickRowThen::MoveInto { .. } => (candidates.into_iter())
                        .map(|group| {
                            let called = lists::group_in_open_list(editor, &group);
                            (group, called)
                        })
                        .collect(),
                    PickRowThen::UseInstead(_)
                    | PickRowThen::PointTo { .. }
                    | PickRowThen::MoveToList(_) => things_called(editor, candidates),
                };
                let found =
                    Sought::of(&dialog.search).best_first(listed.iter().map(|(_, name)| name));
                let mut listed: Vec<(String, String)> = found
                    .into_iter()
                    .map(|place| listed[place].clone())
                    .collect();
                if let PickRowThen::MoveInto { above, .. } = &dialog.then {
                    listed.extend(new_group(above, &dialog.search, &listed));
                }
                if let PickRowThen::MoveToList(_) = &dialog.then {
                    listed.extend(new_list(&dialog.search, &listed));
                }
                let pickable: Vec<&str> = listed.iter().map(|(key, _)| key.as_str()).collect();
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
                menu::list(320.0).across().show(ui, |ui| {
                    for (key, shown) in &listed {
                        let kind = match &dialog.then {
                            PickRowThen::MoveInto { .. } | PickRowThen::MoveNodes { .. } => {
                                Mark::Folder.into()
                            }
                            PickRowThen::MoveToList(_) => icons::of_table(&dialog.table),
                            PickRowThen::UseInstead(_) | PickRowThen::PointTo { .. } => {
                                match rules::table_of_thing(key) {
                                    Some(table) => icons::of_table(table),
                                    None => icons::of_media(key),
                                }
                            }
                        };
                        let picked = dialog.picked.as_deref() == Some(key.as_str());
                        let response = widgets::kind_option(ui, kind, shown, picked);
                        told.push(ShownPickerRow {
                            group: None,
                            name: shown.clone(),
                            apart: None,
                            file: Some(key.clone()),
                            lit: picked,
                            rect: response.rect,
                        });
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
                        PickRowThen::MoveToList(rows) => {
                            let home = match table_of(&picked) {
                                Some(_) => ListHome::Known(picked),
                                None => ListHome::New(picked),
                            };
                            if let Err(error) = rules::move_to(editor, &rows, &home) {
                                editor.warn(error);
                            }
                        }
                        PickRowThen::MoveInto { paths, .. } => {
                            if let Err(error) = rows::move_into(editor, &paths, &picked) {
                                editor.warn(error);
                            }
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

/// Each of the things at `paths` with what it is called, told apart where several share a name.
fn things_called(editor: &mut Editor, paths: Vec<String>) -> Vec<(String, String)> {
    let named: Vec<(String, String)> = (paths.into_iter())
        .map(|path| {
            let name = editor.name_of(&path);
            (path, name)
        })
        .collect();
    let index = editor.project.as_ref().map(|project| project.files.index());
    let things: Vec<(&str, &str)> = (named.iter())
        .map(|(path, name)| (path.as_str(), name.as_str()))
        .collect();
    let told = index.map(|index| names::told_apart(&index, &things));
    let told = told.unwrap_or_default();
    let apart = |((path, name), told): (&(String, String), Option<String>)| match told {
        Some(told) => (path.clone(), format!("{name} · {told}")),
        None => (path.clone(), name.clone()),
    };
    named.iter().zip(told).map(apart).collect()
}

/// The list the name typed makes, where none listed has it.
fn new_list(typed: &str, listed: &[(String, String)]) -> Option<(String, String)> {
    let name = typed.trim();
    let known = (listed.iter()).any(|(_, title)| title.to_lowercase() == name.to_lowercase());
    (!name.is_empty() && !known).then(|| (name.to_owned(), format!("New list: {name}")))
}

/// The group the name typed makes, in the folder `above`, where no group listed has it.
fn new_group(above: &str, typed: &str, listed: &[(String, String)]) -> Option<(String, String)> {
    let name = rows::name_from(typed);
    let folder = match above {
        "" => name.clone(),
        above => format!("{above}/{name}"),
    };
    let known = listed.iter().any(|(path, _)| *path == folder);
    (valid_name(&name) && !known).then(|| (folder, format!("New group: {}", typed.trim())))
}
