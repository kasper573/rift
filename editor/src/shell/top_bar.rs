//! The top bar: the game's menu, back and forward, undo and redo, the search, how the
//! game stands, and playing it.

use engine::systems::probe::{EditorPlay, EditorRegion, EditorSaved, EditorTopBar};
use ui::egui::{self, Align, Layout, Rect, Ui};
use ui::glyph::Mark;
use ui::menu::SteadyPopup;
use ui::{controls, ends, face, ink, link, menu, panel, theme, words};

use super::{history, region, request_close, start};
use crate::app::Editor;
use crate::findings::CountedFindings;
use crate::keymap::EditorKey;
use crate::modal::CloseThen;
use crate::play;
use crate::scenes::WindowMenu;
use crate::search;
use crate::tabs::EditorPage;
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
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(room)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            ends::show(
                &mut row,
                editor,
                |editor, ui| {
                    going(editor, ui);
                    if editor.project.is_some() {
                        searched(editor, ui, room);
                    }
                },
                standing,
            );
        });
    panel::divide(root, bar.response.rect, panel::Edge::Bottom);
}

/// The search box, in the middle of `bar` as far as what stands beside it lets it.
fn searched(editor: &mut Editor, ui: &mut Ui, bar: Rect) {
    let free = ui.available_rect_before_wrap();
    let free = free.left() + GAP..=(free.right() - GAP).max(free.left() + GAP);
    let width = SEARCH_WIDTH.min(free.end() - free.start());
    let middle = (bar.center().x).clamp(free.start() + width / 2.0, free.end() - width / 2.0);
    let middle = egui::pos2(middle, bar.center().y);
    let size = egui::vec2(width, controls::CONTROL_HEIGHT);
    search::show(editor, ui, Rect::from_center_size(middle, size));
}

fn going(editor: &mut Editor, ui: &mut Ui) {
    game_menu(editor, ui);
    if editor.project.is_none() {
        return;
    }
    ui.add_space(6.0);
    let hint = |does: &str, key: EditorKey| format!("{does} ({})", key.name());
    let back = editor.visited.can_go_back();
    if controls::tool(ui, Mark::Back, &hint("Back", EditorKey::Back), back).clicked() {
        editor.go_back();
    }
    let forward = editor.visited.can_go_forward();
    let said = hint("Forward", EditorKey::Forward);
    if controls::tool(ui, Mark::Arrow, &said, forward).clicked() {
        editor.go_forward();
    }
    ui.add_space(6.0);
    let (steps, redoable) = history::steps_either_way(editor);
    let undoable = steps > 0 || editor.views.area.lays();
    if controls::tool(ui, Mark::Undo, &hint("Undo", EditorKey::Undo), undoable).clicked() {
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
        .show_steady(|ui| history::show(editor, ui));
}

/// What the game open is called.
pub(crate) fn game_name(editor: &Editor) -> Option<String> {
    let project = editor.project.as_ref()?;
    let settings = project
        .content
        .as_ref()
        .and_then(|content| content.try_built::<engine::systems::GameSettings>());
    Some(settings.map_or_else(
        || start::game_name(&project.root),
        |settings| settings.name.to_string(),
    ))
}

fn game_menu(editor: &mut Editor, ui: &mut Ui) {
    let name = game_name(editor).unwrap_or_else(|| "Rift".to_owned());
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
            let picked = rfd::FileDialog::new().set_title("Import files");
            if let Some(sources) = crate::rows::picked_files(picked) {
                crate::drops::bring_in(editor, sources);
            }
            ui.close();
        }
        recent_games(editor, ui);
        ui.separator();
        if has_game {
            if menu::entry(ui, "Close this game").clicked() {
                request_close(editor, CloseThen::Close);
                ui.close();
            }
            ui.separator();
        }
        let settings = menu::entry(ui, "Editor settings…");
        if let Some(press) = link::pressed(&settings) {
            editor.follow(press, |editor| editor.open_page(EditorPage::EditorSettings));
            ui.close();
        }
        let help = ui.add(widgets::shortcut_button("Help", EditorKey::KeySheet));
        if let Some(press) = link::pressed(&help) {
            editor.follow(press, |editor| editor.open_page(EditorPage::Help));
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
    if let Some(told) = told(editor) {
        saved(editor, ui, told.saved);
        problems(editor, ui, &told);
        play::controls(editor, ui);
    }
    let help = format!("Help ({})", EditorKey::KeySheet.name());
    if let Some(press) = link::pressed(&controls::tool(ui, Mark::Help, &help, true)) {
        editor.follow(press, |editor| editor.open_page(EditorPage::Help));
    }
}

fn problems(editor: &mut Editor, ui: &mut Ui, told: &EditorTopBar) {
    let (mark, color, said) = match (told.problems, told.warnings) {
        (0, 0) => (Mark::Fine, ink::VERDIGRIS, "No problems".to_owned()),
        (0, count) => {
            let said = format!("Warnings: {}", words::thousands(count));
            (Mark::Warning, ink::OCHRE, said)
        }
        (count, _) => {
            let said = format!("Problems: {}", words::thousands(count));
            (Mark::Warning, ink::RUBRIC, said)
        }
    };
    let said = match told.problems {
        0 => egui::RichText::new(said),
        _ => egui::RichText::new(said).color(ink::RUBRIC),
    };
    let problems = ui.add(egui::Button::new((mark.text(14.0).color(color), said)));
    if let Some(press) = link::pressed(&problems) {
        editor.follow(press, |editor| editor.open_page(EditorPage::Problems));
    }
}

/// What the bar says of the open game.
pub(crate) fn told(editor: &Editor) -> Option<EditorTopBar> {
    let project = editor.project.as_ref()?;
    let CountedFindings { problems, warnings } = project.overview().findings;
    Some(EditorTopBar {
        saved: project.saved(),
        problems,
        warnings,
        play_refused: play::refused(editor).map(str::to_owned),
        play: (editor.play.running.as_ref()).map_or(EditorPlay::Stopped, |running| running.told()),
        edits_not_played: play::edits_not_played(editor),
    })
}

/// How wide the word of [`saved`] stands whichever it is, so nothing beside it moves as it changes.
const SAVED_WIDTH: f32 = 92.0;

fn saved(editor: &Editor, ui: &mut Ui, state: EditorSaved) {
    let Some(project) = &editor.project else {
        return;
    };
    let (mark, color, said) = match state {
        EditorSaved::Saved => (Mark::Check, ink::VERDIGRIS, "Saved"),
        EditorSaved::Saving => (Mark::Edit, theme::MUTED, "Saving"),
        EditorSaved::NotSaved => (Mark::Warning, ink::RUBRIC, "Not saved"),
        EditorSaved::ReadOnly => (Mark::Lock, ink::RUBRIC, "Read-only"),
    };
    let label = (
        mark.text(13.0).color(color),
        egui::RichText::new(said).color(theme::MUTED),
    );
    let shown = ui.add(
        egui::Button::new(label)
            .frame(false)
            .min_size(egui::vec2(SAVED_WIDTH, 0.0))
            .sense(egui::Sense::hover()),
    );
    let reason = match state {
        EditorSaved::ReadOnly => project.read_only.clone(),
        EditorSaved::NotSaved => project
            .not_written()
            .map(|refusal| format!("{}: {}", refusal.file, refusal.reason)),
        EditorSaved::Saved | EditorSaved::Saving => None,
    };
    if let Some(reason) = reason {
        shown.on_hover_text(reason);
    }
}
