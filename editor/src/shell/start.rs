use std::path::{Path, PathBuf};
use ui::controls;
use ui::egui;
use ui::theme;

use engine::core::content::{ContentScope, SETTINGS_FILE, version, with_content};
use engine::systems::GameSettings;
use ui::egui::{Align, Layout, Ui};
use ui::glyph::Mark;

use super::problems::{self, ReportAction};
use crate::app::{Editor, content_version};
use crate::keymap::EditorKey;
use crate::modal::{CloseThen, ModalDialog, NewGameDialog, NewGameSource};
use crate::shell;
use crate::widgets;

use crate::templates;
use ui::form;
use ui::menu;

pub fn show(editor: &mut Editor, root: &mut Ui) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(60, 40)))
        .show(root, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(560.0);
                    ui.label(theme::strong("Open a game").size(26.0));
                    ui.add_space(24.0);
                    recent_list(editor, ui);
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if controls::marked_primary(ui, Mark::Plus, "New game…").clicked() {
                            new_game_dialog(editor, None);
                        }
                        if controls::button(ui, "Open a game…").clicked() {
                            pick_folder(editor);
                        }
                    });
                    ui.add_space(24.0);
                    ui.label(
                        theme::faint(format!(
                            "build {} · content version {}",
                            version::build(),
                            content_version()
                        ))
                        .size(12.0),
                    );
                });
                ui.add_space(40.0);
                if let Some((folder, text)) = editor.start.report.clone() {
                    ui.vertical(|ui| {
                        ui.label(theme::strong(cannot_open(&folder)).size(18.0));
                        ui.label(theme::muted("It opens by itself once its files are right."));
                        ui.add_space(6.0);
                        match problems::report(ui, &text) {
                            Some(ReportAction::LoadAgain) => editor.open_folder(&folder),
                            Some(ReportAction::Close) => {
                                editor.start.report = None;
                                editor.start.watch = None;
                            }
                            None => {}
                        }
                    });
                } else if let Some((folder, reason)) = editor.start.failed.clone() {
                    ui.vertical(|ui| {
                        ui.label(theme::strong(cannot_open(&folder)).size(18.0));
                        ui.label(theme::muted(reason));
                        if controls::button(ui, "Close").clicked() {
                            editor.start.failed = None;
                        }
                    });
                }
            });
        });
}

fn recent_list(editor: &mut Editor, ui: &mut Ui) {
    let names = recent_games(editor);
    if names.is_empty() {
        ui.label(theme::muted(
            "No game was opened yet. Start a new one, or open the folder of one.",
        ));
        return;
    }
    let mut picks = FolderPicks::default();
    for (folder, name) in &names {
        let path = super::pretty_path(folder);
        let ago = editor.settings.opened_ago(folder);
        let response = ui
            .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .corner_radius(4.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.menu_button(Mark::More.text(16.0).color(theme::FAINT), |ui| {
                                    folder_menu(ui, folder, &mut picks);
                                });
                                ui.label(theme::faint(&ago).monospace().size(12.0));
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.label(theme::strong(name));
                                    ui.add(
                                        egui::Label::new(theme::muted(path).monospace().size(12.5))
                                            .truncate(),
                                    );
                                });
                            });
                        });
                    });
            })
            .response;
        if response.hovered() {
            ui.painter()
                .rect_filled(response.rect, 0.0, ui::ink::gold_wash(0.2));
            ui.input_mut(|i| {
                if EditorKey::Confirm.consume(i) {
                    picks.open = Some(folder.clone());
                }
                if EditorKey::Duplicate.consume(i) {
                    picks.copy = Some(folder.clone());
                }
                if EditorKey::Delete.consume(i) {
                    picks.forget = Some(folder.clone());
                }
            });
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("Open {name}, {ago}"),
            )
        });
        if response.has_focus() {
            controls::focus_ring(ui.painter(), response.rect, 4.0);
        }
        if response.clicked() {
            picks.open = Some(folder.clone());
        }
        response.context_menu(|ui| folder_menu(ui, folder, &mut picks));
        form::rule(ui);
    }
    if let Some(folder) = picks.open {
        editor.open_folder(&folder);
    }
    if let Some(folder) = picks.copy {
        new_game_dialog(editor, Some(folder));
    }
    if let Some(folder) = picks.forget {
        editor.settings.forget(&folder);
        editor.save_settings();
    }
}

pub(super) fn recent_games(editor: &mut Editor) -> Vec<(PathBuf, String)> {
    let recent = editor.settings.recent();
    let known = editor.start.names.iter().map(|(folder, _)| folder);
    if known.ne(recent.iter()) {
        editor.start.names = recent
            .iter()
            .map(|folder| (folder.clone(), game_name(folder)))
            .collect();
    }
    editor.start.names.clone()
}

fn cannot_open(folder: &Path) -> String {
    format!("{} can't be opened", super::pretty_path(folder))
}

pub fn game_name(folder: &Path) -> String {
    std::fs::read_to_string(folder.join(SETTINGS_FILE))
        .ok()
        .and_then(|text| {
            // The folder isn't open, so its settings read without the paths their references
            // name; only the name is wanted.
            let (settings, _) = with_content(ContentScope::new(), || {
                serde_json::from_str::<GameSettings>(&text)
            });
            settings.ok().map(|settings| settings.name)
        })
        .unwrap_or_else(|| {
            folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

pub(crate) fn pick_folder(editor: &mut Editor) {
    let start = editor
        .settings
        .recent()
        .first()
        .and_then(|folder| folder.parent().map(Path::to_path_buf));
    let mut dialog = rfd::FileDialog::new().set_title("Open a game");
    if let Some(start) = start {
        dialog = dialog.set_directory(start);
    }
    if let Some(folder) = dialog.pick_folder() {
        shell::request_close(editor, CloseThen::Open(folder));
    }
}

pub(super) fn new_game_dialog(editor: &mut Editor, copy: Option<PathBuf>) {
    let base = editor
        .settings
        .recent()
        .first()
        .and_then(|folder| folder.parent().map(Path::to_path_buf))
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let (source, name) = match copy {
        Some(folder) => {
            let name = format!("{} copy", game_name(&folder));
            (NewGameSource::copy(&editor.work, folder), name)
        }
        None => {
            let key = templates::list()
                .first()
                .map(|template| template.key.clone())
                .unwrap_or_default();
            (NewGameSource::Template(key), "My game".to_owned())
        }
    };
    let folder = base.join(slug(&name)).display().to_string();
    editor.dialogs.push(ModalDialog::NewGame(NewGameDialog {
        source,
        name,
        folder,
        folder_touched: false,
        error: None,
    }));
}

pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() {
        "game".to_owned()
    } else {
        out
    }
}

#[derive(Default)]
struct FolderPicks {
    open: Option<PathBuf>,
    copy: Option<PathBuf>,
    forget: Option<PathBuf>,
}

fn folder_menu(ui: &mut Ui, folder: &Path, picks: &mut FolderPicks) {
    if ui
        .add(widgets::shortcut_button("Open", EditorKey::Confirm))
        .clicked()
    {
        picks.open = Some(folder.to_path_buf());
        ui.close();
    }
    if ui
        .add(widgets::shortcut_button(
            "Start a new game from this…",
            EditorKey::Duplicate,
        ))
        .clicked()
    {
        picks.copy = Some(folder.to_path_buf());
        ui.close();
    }
    if menu::entry(ui, "Show file").clicked() {
        let _ = opener::open(folder);
        ui.close();
    }
    ui.separator();
    if ui
        .add(widgets::shortcut_button("Forget it", EditorKey::Delete))
        .clicked()
    {
        picks.forget = Some(folder.to_path_buf());
        ui.close();
    }
}
