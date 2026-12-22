//! The top bar: the game's menu, the way back and forward, undo and redo, the search, how the
//! game stands, and playing it.

use engine::systems::probe::{EditorPlay, EditorRegion, EditorSaved, EditorTopBar};
use ui::egui::{self, Align, Layout, Rect, Ui};
use ui::glyph::Mark;
use ui::{controls, face, ink, menu, panel, theme, words};

use super::{history, region, request_close, start};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::lists;
use crate::modal::CloseThen;
use crate::play;
use crate::scenes::WindowMenu;
use crate::search;
use crate::tabs::EditorPage;
use crate::views::area::problems;
use crate::widgets;

const HEIGHT: f32 = 42.0;
const SEARCH_WIDTH: f32 = 420.0;
const GAP: f32 = 12.0;
const RECENT: usize = 5;

pub(super) fn show(editor: &mut Editor, root: &mut Ui) {
    let bar = egui::Panel::top("top bar")
        .exact_size(HEIGHT)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            let room = ui.max_rect().shrink2(egui::vec2(GAP, 0.0));
            region(ui, EditorRegion::TopBar, ui.max_rect());
            let mut left = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("going")
                    .max_rect(room)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            going(editor, &mut left);
            let mut right = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("standing")
                    .max_rect(room)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            standing(editor, &mut right);
            if editor.project.is_none() {
                return;
            }
            let free = left.min_rect().right() + GAP..=right.min_rect().left() - GAP;
            let width = SEARCH_WIDTH.min(free.end() - free.start());
            let middle =
                (room.center().x).clamp(free.start() + width / 2.0, free.end() - width / 2.0);
            search::show(
                editor,
                ui,
                Rect::from_center_size(
                    egui::pos2(middle, room.center().y),
                    egui::vec2(width, controls::CONTROL_HEIGHT),
                ),
            );
        });
    panel::divide(root, bar.response.rect, panel::Edge::Bottom);
}

fn going(editor: &mut Editor, ui: &mut Ui) {
    game_menu(editor, ui);
    if editor.project.is_none() {
        return;
    }
    ui.add_space(6.0);
    let hint = |does: &str, key: EditorKey| format!("{does} ({})", key.name());
    let back = editor.tabs.can_go_back();
    if controls::tool(ui, Mark::Back, &hint("Back", EditorKey::Back), back).clicked() {
        editor.go_back();
    }
    let forward = editor.tabs.can_go_forward();
    if controls::tool(
        ui,
        Mark::Arrow,
        &hint("Forward", EditorKey::Forward),
        forward,
    )
    .clicked()
    {
        editor.go_forward();
    }
    ui.add_space(6.0);
    let (undoable, redoable) = history::steps_either_way(editor);
    if controls::tool(ui, Mark::Undo, &hint("Undo", EditorKey::Undo), undoable > 0).clicked() {
        editor.undo();
    }
    if controls::tool(ui, Mark::Redo, &hint("Redo", EditorKey::Redo), redoable > 0).clicked() {
        editor.redo();
    }
    let steps = controls::tool(ui, Mark::CaretDown, "What was done, step by step", true);
    editor.open_asked(WindowMenu::Steps, &steps);
    egui::Popup::menu(&steps)
        .width(history::WIDTH)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| history::show(editor, ui));
}

fn game_menu(editor: &mut Editor, ui: &mut Ui) {
    let name = match &editor.project {
        Some(project) => project
            .content
            .as_ref()
            .and_then(|content| content.try_built::<engine::systems::GameSettings>())
            .map(|settings| settings.name.clone())
            .unwrap_or_else(|| start::game_name(&project.root)),
        None => "Rift".to_owned(),
    };
    let button = menu::button(ui, face::bold(words::clip(&name, 24)), |ui| {
        ui.set_min_width(230.0);
        if menu::entry(ui, "New game…").clicked() {
            start::new_game_dialog(editor, None);
            ui.close();
        }
        if menu::entry(ui, "Open a game…").clicked() {
            start::pick_folder(editor);
            ui.close();
        }
        let has_game = editor.project.is_some();
        if menu::entry_if(ui, has_game, "Import…").clicked() {
            let folder = lists::current_folder(editor);
            let picked = rfd::FileDialog::new().set_title("Import files");
            if let Some(sources) = crate::rows::picked_files(picked) {
                crate::import::begin(editor, folder, sources);
            }
            ui.close();
        }
        recent_games(editor, ui);
        ui.separator();
        if has_game {
            let save = ui.add_enabled(
                editor.has_unsaved(),
                widgets::shortcut_button("Save", EditorKey::Save),
            );
            if save.clicked() {
                editor.save();
                ui.close();
            }
            if menu::entry(ui, "Close this game").clicked() {
                request_close(editor, CloseThen::Close);
                ui.close();
            }
            ui.separator();
        }
        if menu::entry(ui, "Editor settings…").clicked() {
            editor.open_page(EditorPage::EditorSettings);
            ui.close();
        }
        if ui
            .add(widgets::shortcut_button("Help", EditorKey::KeySheet))
            .clicked()
        {
            editor.open_page(EditorPage::Help);
            ui.close();
        }
    });
    editor.open_asked(WindowMenu::Game, &button.response);
    if let Some(project) = &editor.project {
        button
            .response
            .on_hover_text(super::pretty_path(&project.root));
    }
}

fn recent_games(editor: &mut Editor, ui: &mut Ui) {
    let open = editor.project.as_ref().map(|project| project.root.clone());
    let recent = start::recent_games(editor);
    let mut others = recent
        .into_iter()
        .filter(|(folder, _)| Some(folder) != open.as_ref())
        .take(RECENT)
        .peekable();
    if others.peek().is_none() {
        return;
    }
    ui.separator();
    for (folder, name) in others {
        if menu::entry(ui, name)
            .on_hover_text(super::pretty_path(&folder))
            .clicked()
        {
            request_close(editor, CloseThen::Open(folder));
            ui.close();
        }
    }
}

fn standing(editor: &mut Editor, ui: &mut Ui) {
    let help = format!("Help ({})", EditorKey::KeySheet.name());
    if controls::tool(ui, Mark::Help, &help, true).clicked() {
        editor.open_page(EditorPage::Help);
    }
    let Some(told) = told(editor) else {
        return;
    };
    play::controls(editor, ui);
    let count = told.to_look_at;
    let said = match count {
        0 => "No problems".to_owned(),
        count => format!("{} to look at", words::thousands(count)),
    };
    let (mark, color) = if count == 0 {
        (Mark::Fine, ink::VERDIGRIS)
    } else {
        (Mark::Warning, ink::RUBRIC)
    };
    let problems = ui.add(egui::Button::new((mark.text(14.0).color(color), said)));
    if problems
        .on_hover_text("What the game's rules find wrong with it")
        .clicked()
    {
        editor.open_page(EditorPage::Problems);
    }
    saved(editor, ui, told.saved);
}

/// What the bar says of the open game.
pub(crate) fn told(editor: &Editor) -> Option<EditorTopBar> {
    let project = editor.project.as_ref()?;
    let saved = if project.read_only.is_some() {
        EditorSaved::ReadOnly
    } else if project.unsaved().is_empty() {
        EditorSaved::Saved
    } else {
        EditorSaved::NotSaved
    };
    Some(EditorTopBar {
        saved,
        to_look_at: problems::by_thing(editor).len(),
        stops: project.stopped(),
        play: (editor.play.running.as_ref()).map_or(EditorPlay::Stopped, |running| running.told()),
        edits_not_played: play::edits_not_played(editor),
    })
}

fn saved(editor: &mut Editor, ui: &mut Ui, state: EditorSaved) {
    let (mark, color, said) = match state {
        EditorSaved::Saved => (Mark::Check, ink::VERDIGRIS, "Saved"),
        EditorSaved::NotSaved => (Mark::Edit, ink::OCHRE, "Not saved"),
        EditorSaved::ReadOnly => (Mark::Lock, ink::RUBRIC, "Read-only"),
    };
    let label = (
        mark.text(13.0).color(color),
        egui::RichText::new(said).color(theme::MUTED),
    );
    match state {
        EditorSaved::NotSaved => {
            let count = editor
                .project
                .as_ref()
                .map_or(0, |project| project.unsaved().len());
            let hint = format!(
                "{} to write: {} saves",
                words::counted(count, "file"),
                EditorKey::Save.name()
            );
            if ui
                .add(egui::Button::new(label).frame_when_inactive(false))
                .on_hover_text(hint)
                .clicked()
            {
                editor.save();
            }
        }
        _ => {
            let reason = editor
                .project
                .as_ref()
                .and_then(|project| project.read_only.clone());
            let shown = ui.add(
                egui::Button::new(label)
                    .frame(false)
                    .sense(egui::Sense::hover()),
            );
            if let Some(reason) = reason {
                shown.on_hover_text(reason);
            }
        }
    }
}
