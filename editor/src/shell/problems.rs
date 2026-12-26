//! The problems page: what stops the game, and what is worth a look, a line a thing.

use ui::controls;
use ui::egui::{self, Align, Layout, Ui};
use ui::glyph::{self, Mark};
use ui::link::{self, LinkPress};
use ui::{ends, face, form, ink, panel, theme, words};

use crate::app::Editor;
use crate::findings::{self, Finding, Mend};
use crate::icons::{self, IconTone};
use crate::shown::{self, ShownProblem};

const WIDTH: f32 = 860.0;
const LINE: f32 = 54.0;
const PICTURE: f32 = 38.0;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui) {
    if editor.project.is_none() {
        return;
    }
    let done = ui
        .vertical(|ui| {
            ui.set_max_width(WIDTH.min(ui.available_width()));
            parts(editor, ui)
        })
        .inner;
    match done {
        Some(ProblemStep::GoTo(finding, press)) => {
            editor.follow(press, |editor| findings::go_to(editor, &finding));
        }
        Some(ProblemStep::Mend(mend)) => findings::mend(editor, &mend),
        None => {}
    }
}

/// The page's parts, giving what was asked of a line of theirs.
fn parts(editor: &mut Editor, ui: &mut Ui) -> Option<ProblemStep> {
    let stopping = findings::stopping(editor);
    let to_look_at = findings::to_look_at(editor);
    if stopping.is_empty() && to_look_at.is_empty() {
        ui.horizontal(|ui| {
            glyph::show(ui, Mark::Fine, 18.0, theme::OK);
            ui.label(face::body("No problems. The game starts."));
        });
        return None;
    }
    let mut done = None;
    if !stopping.is_empty() {
        let part = ProblemPart {
            title: "Stops the game",
            about: "The game starts when these are fixed. Everything opens and edits.",
            color: ink::RUBRIC,
            stops: true,
        };
        part.show(editor, ui, &stopping, &mut done);
    }
    if !to_look_at.is_empty() {
        let refused = editor
            .project
            .as_ref()
            .is_some_and(|project| !project.loads());
        let part = ProblemPart {
            title: "To look at",
            about: if refused {
                "Hints, as the game was when it last loaded. They stop nothing."
            } else {
                "Hints. They stop nothing."
            },
            color: ink::OCHRE,
            stops: false,
        };
        part.show(editor, ui, &to_look_at, &mut done);
    }
    tools(editor, ui);
    done
}

enum ProblemStep {
    GoTo(Box<Finding>, LinkPress),
    Mend(Mend),
}

/// One of the page's two parts.
struct ProblemPart {
    title: &'static str,
    about: &'static str,
    color: egui::Color32,
    stops: bool,
}

impl ProblemPart {
    fn show(
        &self,
        editor: &mut Editor,
        ui: &mut Ui,
        found: &[Finding],
        done: &mut Option<ProblemStep>,
    ) {
        ui.horizontal(|ui| {
            glyph::show(ui, Mark::Warning, 18.0, self.color);
            ui.label(face::bold(self.title).size(17.0));
            ui.label(face::secondary(words::thousands(found.len())));
            ui.label(face::secondary(self.about));
        });
        form::rule(ui);
        ui.add_space(6.0);
        for finding in found {
            if let Some(step) = self.line(editor, ui, finding) {
                *done = Some(step);
            }
        }
        ui.add_space(22.0);
    }

    fn line(&self, editor: &mut Editor, ui: &mut Ui, finding: &Finding) -> Option<ProblemStep> {
        let size = egui::vec2(ui.available_width(), LINE);
        let (rect, line) = ui.allocate_exact_size(size, egui::Sense::click());
        line.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, finding.sentence())
        });
        let marks = controls::row_marks(rect, line.hovered(), false);
        ui.painter().add(marks);
        if line.has_focus() {
            controls::focus_ring(ui.painter(), rect, 4.0);
        }
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(8.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        let ui = &mut inside;
        let words = |editor: &mut Editor, ui: &mut Ui| {
            picture(editor, ui, &finding.thing);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add_space((LINE - 42.0) / 2.0);
                ui.horizontal(|ui| {
                    ui.label(face::bold(&finding.name));
                    let fields = finding.fields.join(" · ");
                    ui.add(egui::Label::new(face::small_faint(fields)).truncate());
                });
                ui.add(egui::Label::new(face::body(finding.under_its_name())).truncate())
                    .on_hover_text(finding.sentence());
            });
        };
        let mend = |_: &mut Editor, ui: &mut Ui| {
            let mend = finding.mend.as_ref()?;
            Some((mend, controls::button(ui, mend.label())))
        };
        let ((), button) = ends::show(ui, editor, words, mend);
        shown::problem(
            ui.ctx(),
            ShownProblem {
                thing: finding.thing.clone(),
                name: finding.name.clone(),
                fields: finding.fields.clone(),
                sentence: finding.sentence(),
                stops: self.stops,
                rect,
                button: button
                    .as_ref()
                    .map(|(mend, pressed)| (mend.label(), pressed.rect)),
            },
        );
        match button {
            Some((mend, pressed)) if pressed.clicked() => Some(ProblemStep::Mend(mend.clone())),
            _ => {
                let press = link::pressed(&line)?;
                Some(ProblemStep::GoTo(Box::new(finding.clone()), press))
            }
        }
    }
}

/// The picture of the thing at `path`, or its kind's icon, in a frame of its own.
fn picture(editor: &mut Editor, ui: &mut Ui, path: &str) {
    let size = egui::Vec2::splat(PICTURE);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect(
        rect,
        3.0,
        ink::ink_wash(0.06),
        egui::Stroke::new(1.0, ink::ink_wash(0.2)),
        egui::StrokeKind::Inside,
    );
    let Editor { project, form, .. } = editor;
    let Some(project) = project.as_ref() else {
        return;
    };
    let mut budget = icons::DECODES_PER_FRAME;
    let thumbnails = &mut form.thumbnails;
    match icons::listed(ui.ctx(), thumbnails, project, path, false, &mut budget) {
        Some(picture) => picture.paint(ui.painter(), rect.shrink(3.0)),
        None => {
            let icon = icons::of_file(&project.files.index(), path);
            icon.paint(ui.painter(), rect.shrink(9.0), IconTone::Normal);
        }
    }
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
