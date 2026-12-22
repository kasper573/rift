//! The problems page: what the game's rules find wrong with it, by the thing it is wrong with.

use ui::controls;
use ui::egui::{self, Align, Layout, Ui};
use ui::glyph::{self, Mark};
use ui::{face, panel, theme, words};

use crate::app::Editor;
use crate::icons::{self, IconTone};
use crate::moves;
use crate::views::area::problems::{self, Problem};

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    moved_outside(editor, ui);
    let things = problems::by_thing(editor);
    let Some(project) = &editor.project else {
        return;
    };
    if things.is_empty() {
        ui.horizontal(|ui| {
            glyph::show(ui, Mark::Fine, 18.0, theme::OK);
            ui.label(face::body("No problems. The game loads whole."));
        });
        return;
    }
    let stops = project.stopped();
    let broken = project.broken_on_disk();
    let unsaved = project.unsaved().len();
    ui.label(face::body(if stops {
        "The game can't be played until these are put right."
    } else {
        "The game loads and plays; these want looking at."
    }));
    if broken {
        ui.label(face::secondary(format!(
            "Files changed on disk. The game loads again by itself when one changes{}.",
            match unsaved {
                0 => String::new(),
                count => format!(
                    ", and your {} are kept",
                    words::counted(count, "unsaved file")
                ),
            }
        )));
    }
    ui.add_space(6.0);
    tools(editor, ui);
    ui.add_space(8.0);
    let mut done = None;
    for (thing, problems) in &things {
        thing_card(editor, ui, thing, problems, &mut done);
        ui.add_space(6.0);
    }
    match done {
        Some(ProblemStep::GoTo(problem)) => problems::go_to(editor, &problem),
        Some(ProblemStep::MoveThere(problem)) => problems::move_there(editor, &problem),
        None => {}
    }
}

enum ProblemStep {
    GoTo(Problem),
    MoveThere(Problem),
}

fn tools(editor: &mut Editor, ui: &mut Ui) {
    let Some(project) = &mut editor.project else {
        return;
    };
    let text = project.report.as_ref().map(|report| report.to_string());
    let mut again = false;
    ui.horizontal(|ui| {
        again = controls::marked(ui, Mark::Reload, "Load again").clicked();
        if let Some(text) = text {
            report_buttons(ui, &text);
        }
    });
    if again {
        project.reload();
        editor.when_settled("Loading the game", |_| {});
    }
}

fn report_buttons(ui: &mut Ui, text: &str) {
    if controls::button(ui, "Copy the report").clicked() {
        ui.ctx().copy_text(text.to_owned());
    }
    if controls::button(ui, "Save it to a file…").clicked()
        && let Some(path) = rfd::FileDialog::new()
            .set_title("Save the load report")
            .set_file_name("load-report.txt")
            .save_file()
    {
        let _ = std::fs::write(path, text);
    }
}

fn thing_card(
    editor: &mut Editor,
    ui: &mut Ui,
    thing: &str,
    problems: &[Problem],
    done: &mut Option<ProblemStep>,
) {
    let name = editor.name_of(thing);
    let icon = editor.project.as_ref().map_or(icons::FILE, |project| {
        icons::of_file(&project.files.index(), thing)
    });
    panel::tile_across(ui, false, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(20.0), egui::Sense::hover());
            icon.paint(ui.painter(), rect, IconTone::Normal);
            ui.label(theme::strong(name).size(16.0));
            ui.label(face::small_faint(thing));
        });
        for problem in problems {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if problem.movable() && controls::button(ui, "Move there").clicked() {
                        *done = Some(ProblemStep::MoveThere(problem.clone()));
                    }
                    if controls::button(ui, "Go to it").clicked() {
                        *done = Some(ProblemStep::GoTo(problem.clone()));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        glyph::show(ui, Mark::Warning, 14.0, theme::DANGER);
                        let field = problem.field();
                        if !field.is_empty() {
                            ui.label(face::bold(field));
                        }
                        ui.add(egui::Label::new(face::body(&problem.text)).wrap());
                    });
                });
            });
        }
    });
}

/// Files moved on disk away from what names them, each found again by its name, and the one
/// button that points every reference there.
fn moved_outside(editor: &mut Editor, ui: &mut Ui) {
    const SHOWN: usize = 3;
    let Some((moved, summary)) = editor.project.as_ref().and_then(|project| {
        let moved = project.moved_outside.clone();
        let summary = moves::moved_outside_summary(&moved, &project.files.index());
        (!moved.is_empty()).then_some((moved, summary))
    }) else {
        return;
    };
    let mut point = false;
    panel::tile_across(ui, true, |ui| {
        ui.label(theme::warn(summary));
        for step in moved.iter().take(SHOWN) {
            ui.label(face::small(format!("{}  →  {}", step.from, step.to)));
        }
        if moved.len() > SHOWN {
            ui.label(face::small_faint(format!(
                "and {} more",
                moved.len() - SHOWN
            )));
        }
        let label = if moved.len() == 1 {
            "Point it there"
        } else {
            "Point them there"
        };
        point = controls::primary(ui, label).clicked();
    });
    ui.add_space(8.0);
    if point {
        moves::point_there(editor);
    }
}

pub(super) enum ReportAction {
    LoadAgain,
    Close,
}

pub(super) fn report(ui: &mut Ui, text: &str) -> Option<ReportAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        if controls::marked_primary(ui, Mark::Reload, "Try again").clicked() {
            action = Some(ReportAction::LoadAgain);
        }
        report_buttons(ui, text);
        if controls::button(ui, "Close").clicked() {
            action = Some(ReportAction::Close);
        }
    });
    ui.add_space(8.0);
    panel::well().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_width(ui.available_width());
            for line in text.lines() {
                ui.label(face::mono(line));
            }
        });
    });
    action
}
